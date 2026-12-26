//! Relay messages to Miniserver

use crate::outbox::Outbox;
use crate::relay_tracker::RelayTracker;
use crate::stats::MqttGatewayStats;
use miniserver_client::{MiniserverClient, MonitorCallback, MonitorEvent, SendOutcome};
use rustylox_config::{GeneralConfig, MiniserverConfig};
use rustylox_core::{Error, Result};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, RwLock};
use tracing::{debug, error, info, warn};

/// Minimum time between two HTTP requests (at most 2 per second)
const REQUEST_SPACING: Duration = Duration::from_millis(500);
/// Pause after a failed connection, or while no Miniserver can be addressed
const UNREACHABLE_PAUSE: Duration = Duration::from_secs(10);
/// Added to Retry-After so the next request is not a moment too early
const THROTTLE_MARGIN: Duration = Duration::from_secs(1);

/// The Miniserver the HTTP worker currently talks to
struct Target {
    ms_id: String,
    client: MiniserverClient,
}

/// Message relay to Miniserver
pub struct Relay {
    config: Arc<RwLock<GeneralConfig>>,
    stats: Arc<MqttGatewayStats>,
    relay_tracker: Arc<RelayTracker>,
    /// Values waiting for the HTTP worker
    outbox: Outbox,
    /// Miniserver the last value was offered for, to notice a changed configuration
    offered_for: Mutex<Option<(String, MiniserverConfig)>>,
    /// Optional monitor callback to attach to newly created clients
    monitor_callback: RwLock<Option<MonitorCallback>>,
}

impl Relay {
    /// Create a new relay
    pub fn new(
        config: Arc<RwLock<GeneralConfig>>,
        stats: Arc<MqttGatewayStats>,
        relay_tracker: Arc<RelayTracker>,
    ) -> Self {
        Self {
            config,
            stats,
            relay_tracker,
            outbox: Outbox::default(),
            offered_for: Mutex::new(None),
            monitor_callback: RwLock::new(None),
        }
    }

    /// Set monitor callback so outbound Miniserver calls appear in the monitor UI
    pub async fn set_monitor_callback(&self, callback: MonitorCallback) {
        *self.monitor_callback.write().await = Some(callback);
    }

    /// Check if a topic should be filtered based on global regex filter.
    /// Returns the 1-based line number of the matching filter, or 0 if not filtered.
    fn check_filter(&self, topic: &str, filter_pattern: &str) -> u32 {
        if filter_pattern.is_empty() {
            return 0;
        }

        // Replace slashes with underscores for filtering
        let normalized_topic = topic.replace('/', "_");

        // Each line is a separate filter pattern
        for (idx, line) in filter_pattern.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            match regex::Regex::new(line) {
                Ok(re) => {
                    if re.is_match(&normalized_topic) {
                        debug!(
                            "Message filtered: topic '{}' matches filter line {} '{}'",
                            topic,
                            idx + 1,
                            line
                        );
                        return (idx + 1) as u32;
                    }
                }
                Err(e) => {
                    warn!("Invalid regex filter line {} '{}': {}", idx + 1, line, e);
                }
            }
        }

        0
    }

    /// Send message to Miniserver: via UDP right away, via HTTP through the outbox
    pub async fn send_to_miniserver(&self, topic: &str, value: &str) {
        // Check global filter from config
        let filter_pattern = {
            let config = self.config.read().await;
            config.mqtt.topicfilter.clone()
        };

        let filter_line = self.check_filter(topic, &filter_pattern);
        if filter_line > 0 {
            debug!(
                "Message FILTERED (not sent to Miniserver): {} = {}",
                topic, value
            );
            self.relay_tracker
                .record_filtered(topic, value, filter_line);
            return;
        }

        info!("Relay to Miniserver: {} = {}", topic, value);
        self.relay_tracker.record_http_cached(topic, value);

        let Some(miniserver) = self.current_miniserver().await else {
            warn!("No Miniserver configured, cannot relay message");
            return;
        };

        // UDP goes first and never waits for HTTP
        self.send_udp(topic, value, &miniserver.1).await;

        // Values remembered for the old Miniserver say nothing about the new one
        {
            let mut offered_for = self.offered_for.lock().await;
            if offered_for.as_ref() != Some(&miniserver) {
                if offered_for.is_some() {
                    info!("Miniserver configuration changed, sending all values again");
                    self.outbox.forget_miniserver();
                }
                *offered_for = Some(miniserver);
            }
        }

        let force = self.relay_tracker.is_cache_disabled(topic);
        if !self.outbox.offer(topic, value, force, Instant::now()) {
            debug!("Not queued (unchanged or unknown input): {}", topic);
        }
    }

    /// Get the first configured Miniserver
    // In the future, this should support multiple Miniservers and topic routing
    async fn current_miniserver(&self) -> Option<(String, MiniserverConfig)> {
        let config = self.config.read().await;
        let (id, ms) = config.miniserver.iter().next()?;
        Some((id.clone(), ms.clone()))
    }

    /// Try inputs again that the Miniserver did not know
    pub fn clear_missing_inputs(&self) {
        self.outbox.clear_missing();
    }

    /// Send queued values to the Miniserver, one request at a time. Runs forever.
    pub async fn run_http_worker(&self) {
        let mut target: Option<Target> = None;

        loop {
            self.outbox.wait_pending().await;

            if let Err(e) = self.refresh_target(&mut target).await {
                error!("Cannot send to Miniserver: {}", e);
                target = None;
            }
            let Some(current) = &target else {
                tokio::time::sleep(UNREACHABLE_PAUSE).await;
                continue;
            };

            let started = Instant::now();
            let pause = self.send_next(current).await;
            tokio::time::sleep(pause.max(REQUEST_SPACING.saturating_sub(started.elapsed()))).await;
        }
    }

    /// Make sure the client matches the current Miniserver configuration
    async fn refresh_target(&self, target: &mut Option<Target>) -> Result<()> {
        let (ms_id, config) = self
            .current_miniserver()
            .await
            .ok_or_else(|| Error::miniserver("No Miniserver configured"))?;

        if let Some(current) = target {
            if current.ms_id == ms_id && *current.client.config() == config {
                return Ok(());
            }
            // A request to the old Miniserver may have finished after the change
            self.outbox.forget_miniserver();
        }

        let mut client = MiniserverClient::new(config)?;
        // Attach monitor callback so sends appear in the monitor UI
        if let Some(callback) = self.monitor_callback.read().await.as_ref() {
            client.http_mut().set_monitor_callback(callback.clone());
        }
        *target = Some(Target { ms_id, client });
        Ok(())
    }

    /// Send the next queued value and return how long the Miniserver must be left alone
    async fn send_next(&self, target: &Target) -> Duration {
        let Some(item) = self.outbox.take() else {
            return Duration::ZERO;
        };

        let outcome = target
            .client
            .http()
            .send_one(&item.param, &item.value)
            .await;
        self.relay_tracker.record_http_relay(
            &item.topic,
            &item.value,
            &target.ms_id,
            outcome.code(),
        );

        match outcome {
            SendOutcome::Sent => {
                self.stats.record_accepted();
                debug!("Sent {} = {}", item.param, item.value);
                self.outbox.mark_sent(item, Instant::now());
                Duration::ZERO
            }
            SendOutcome::Missing => {
                debug!("Miniserver has no virtual input {}", item.param);
                self.outbox.mark_missing(&item, Instant::now());
                self.stats.record_rejected(item.param, item.value);
                Duration::ZERO
            }
            SendOutcome::Throttled(retry_after) => {
                let pause = retry_after + THROTTLE_MARGIN;
                warn!("Miniserver throttles (429), pausing HTTP for {:?}", pause);
                self.outbox.requeue_front(item);
                pause
            }
            SendOutcome::Unreachable(code) => {
                warn!(
                    "Miniserver unreachable (HTTP {:?}), retrying in {:?}",
                    code, UNREACHABLE_PAUSE
                );
                self.outbox.requeue_back_and_forget(item);
                UNREACHABLE_PAUSE
            }
            SendOutcome::Rejected(code) => {
                warn!("Miniserver rejected {} (HTTP {})", item.param, code);
                self.stats.record_rejected(item.param, item.value);
                Duration::ZERO
            }
        }
    }

    /// Send via UDP if udpport is configured (old LoxBerry MQTT Gateway format)
    async fn send_udp(&self, topic: &str, value: &str, ms: &MiniserverConfig) {
        let udp_target = ms
            .udpport
            .as_ref()
            .and_then(|p| p.parse::<u16>().ok())
            .map(|port| (&ms.ipaddress, port));

        if let Some((ip, port)) = udp_target {
            // Format: "MQTT: topic=value" — matches old LoxBerry MQTT Gateway UDP format
            let msg = format!("MQTT: {}={}", topic, value);
            let target = format!("{}:{}", ip, port);
            self.relay_tracker.record_udp_relay(topic, topic, value);
            match tokio::net::UdpSocket::bind("0.0.0.0:0").await {
                Ok(socket) => {
                    if let Err(e) = socket.send_to(msg.as_bytes(), &target).await {
                        warn!("UDP send to {} failed: {}", target, e);
                        if let Some(cb) = self.monitor_callback.read().await.as_ref() {
                            cb(MonitorEvent {
                                direction: "sent".to_string(),
                                protocol: "udp".to_string(),
                                url: Some(target.clone()),
                                params: Some(msg.clone()),
                                response: None,
                                code: None,
                                error: Some(e.to_string()),
                            });
                        }
                    } else {
                        debug!("UDP sent to {}: {}", target, msg);
                        if let Some(cb) = self.monitor_callback.read().await.as_ref() {
                            cb(MonitorEvent {
                                direction: "sent".to_string(),
                                protocol: "udp".to_string(),
                                url: Some(target.clone()),
                                params: Some(msg.clone()),
                                response: None,
                                code: Some("OK".to_string()),
                                error: None,
                            });
                        }
                    }
                }
                Err(e) => warn!("Failed to bind UDP socket: {}", e),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, UdpSocket};
    use tokio::time::timeout;

    /// Request paths seen by the fake Miniserver, with their arrival time
    type Requests = Arc<Mutex<Vec<(Instant, String)>>>;

    const THROTTLED: &str = "429 Too Many Requests\r\nRetry-After: 1";

    /// Fake Miniserver: answers with the given status lines, then with 200
    async fn fake_miniserver(answers: Vec<&'static str>) -> (u16, Requests) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Requests::default();
        let seen = Arc::clone(&requests);
        tokio::spawn(async move {
            let mut answers = answers.into_iter();
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 2048];
                let len = stream.read(&mut buf).await.unwrap();
                let head = String::from_utf8_lossy(&buf[..len]).to_string();
                let path = head.split(' ').nth(1).unwrap_or_default().to_string();
                seen.lock().unwrap().push((Instant::now(), path));
                let status = answers.next().unwrap_or("200 OK");
                let answer = format!("HTTP/1.1 {status}\r\nConnection: close\r\n\r\n");
                stream.write_all(answer.as_bytes()).await.unwrap();
            }
        });
        (port, requests)
    }

    fn miniserver(port: u16, udpport: Option<u16>) -> MiniserverConfig {
        MiniserverConfig {
            transport: "http".to_string(),
            ipaddress: "127.0.0.1".to_string(),
            port: port.to_string(),
            udpport: udpport.map(|p| p.to_string()),
            ..Default::default()
        }
    }

    /// Relay with a running worker
    fn start_relay(ms: MiniserverConfig) -> Arc<Relay> {
        let mut config = GeneralConfig::default();
        config.miniserver.clear();
        config.miniserver.insert("1".to_string(), ms);
        let relay = Arc::new(Relay::new(
            Arc::new(RwLock::new(config)),
            Arc::new(MqttGatewayStats::new()),
            Arc::new(RelayTracker::new()),
        ));
        let worker = Arc::clone(&relay);
        tokio::spawn(async move { worker.run_http_worker().await });
        relay
    }

    fn paths(requests: &Requests) -> Vec<String> {
        let requests = requests.lock().unwrap();
        requests.iter().map(|(_, path)| path.clone()).collect()
    }

    async fn wait_for_requests(requests: &Requests, count: usize) {
        timeout(Duration::from_secs(8), async {
            while requests.lock().unwrap().len() < count {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("fake Miniserver got too few requests");
    }

    fn tracked_code(relay: &Relay) -> u16 {
        relay.relay_tracker.get_relayed_topics().http[0].relay_results[0].code
    }

    #[tokio::test]
    async fn throttling_pauses_http_but_not_udp_and_delivers_the_newest_value() {
        let (port, requests) = fake_miniserver(vec![THROTTLED]).await;
        let udp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let udp_port = udp.local_addr().unwrap().port();
        let relay = start_relay(miniserver(port, Some(udp_port)));

        relay.send_to_miniserver("a/b", "1").await;
        wait_for_requests(&requests, 1).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(tracked_code(&relay), 429);

        relay.send_to_miniserver("a/b", "2").await;
        relay.send_to_miniserver("a/b", "3").await;
        for expected in ["MQTT: a/b=1", "MQTT: a/b=2", "MQTT: a/b=3"] {
            let mut buf = [0u8; 64];
            let len = timeout(Duration::from_millis(500), udp.recv(&mut buf))
                .await
                .expect("UDP waits for HTTP")
                .unwrap();
            assert_eq!(&buf[..len], expected.as_bytes());
        }
        assert_eq!(paths(&requests).len(), 1);

        wait_for_requests(&requests, 2).await;
        tokio::time::sleep(Duration::from_millis(700)).await;
        assert_eq!(paths(&requests), ["/dev/sps/io/a_b/1", "/dev/sps/io/a_b/3"]);
        let (first, second) = {
            let seen = requests.lock().unwrap();
            (seen[0].0, seen[1].0)
        };
        assert!(second - first >= Duration::from_secs(2));
        assert_eq!(tracked_code(&relay), 200);
        let stats = relay.stats.snapshot();
        assert_eq!(
            (stats.miniserver_accepted, stats.miniserver_rejected),
            (1, 0)
        );
    }

    #[tokio::test]
    async fn unchanged_values_are_not_repeated_and_requests_are_paced() {
        let (port, requests) = fake_miniserver(vec![]).await;
        let relay = start_relay(miniserver(port, None));

        for topic in ["a", "b", "c"] {
            relay.send_to_miniserver(topic, "1").await;
        }
        wait_for_requests(&requests, 3).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        relay.send_to_miniserver("a", "1").await;
        tokio::time::sleep(Duration::from_millis(700)).await;

        let seen = requests.lock().unwrap();
        assert_eq!(seen.len(), 3);
        for pair in seen.windows(2) {
            // Some slack: arrival times jitter, the send times do not
            assert!(pair[1].0 - pair[0].0 >= Duration::from_millis(400));
        }
    }

    #[tokio::test]
    async fn a_changed_miniserver_gets_the_values_again() {
        let (old_port, old_requests) = fake_miniserver(vec![]).await;
        let (new_port, new_requests) = fake_miniserver(vec![]).await;
        let relay = start_relay(miniserver(old_port, None));
        relay.send_to_miniserver("a", "1").await;
        wait_for_requests(&old_requests, 1).await;
        tokio::time::sleep(Duration::from_millis(100)).await;

        let new_ms = miniserver(new_port, None);
        relay
            .config
            .write()
            .await
            .miniserver
            .insert("1".to_string(), new_ms);
        relay.send_to_miniserver("a", "1").await;
        wait_for_requests(&new_requests, 1).await;
        assert_eq!(paths(&old_requests).len(), 1);
    }

    #[tokio::test]
    async fn filtered_topics_are_not_sent() {
        let (port, requests) = fake_miniserver(vec![]).await;
        let relay = start_relay(miniserver(port, None));
        relay.config.write().await.mqtt.topicfilter = "^secret_".to_string();
        relay.send_to_miniserver("secret/a", "1").await;
        relay.send_to_miniserver("open", "1").await;
        wait_for_requests(&requests, 1).await;
        tokio::time::sleep(Duration::from_millis(700)).await;
        assert_eq!(paths(&requests), ["/dev/sps/io/open/1"]);
    }
}
