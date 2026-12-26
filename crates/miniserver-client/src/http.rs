//! HTTP/HTTPS client for Miniserver communication

use reqwest::{Client, ClientBuilder, StatusCode};
use rustylox_config::MiniserverConfig;
use rustylox_core::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tracing::{debug, trace};
use urlencoding::encode;

use crate::delta_cache::DeltaCache;
use crate::reboot_detector::RebootDetector;

/// Event callback for monitoring Miniserver communication
pub type MonitorCallback = Arc<dyn Fn(MonitorEvent) + Send + Sync>;

/// Miniserver communication event for monitoring
#[derive(Debug, Clone)]
pub struct MonitorEvent {
    pub direction: String, // "sent", "received", "error"
    pub protocol: String,  // "http", "udp"
    pub url: Option<String>,
    pub params: Option<String>,
    pub response: Option<String>,
    pub code: Option<String>,
    pub error: Option<String>,
}

/// Pause after a 429 without a usable Retry-After header
const DEFAULT_RETRY_AFTER: Duration = Duration::from_secs(60);
/// Longest Retry-After that is honoured, so a bogus header cannot stop sending for days
const MAX_RETRY_AFTER: Duration = Duration::from_secs(3600);

/// What the Miniserver did with a single value
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendOutcome {
    /// Value accepted
    Sent,
    /// No virtual input with this name (404)
    Missing,
    /// Too many requests (429); nothing may be sent for this long
    Throttled(Duration),
    /// No connection (`None`), or the Miniserver answered 401, 403 or 503
    Unreachable(Option<u16>),
    /// Any other answer; repeating the request will not help
    Rejected(u16),
}

impl SendOutcome {
    /// Classify an HTTP status or the `Code` attribute of the XML response
    fn from_code(code: u16, retry_after: Option<Duration>) -> Self {
        match code {
            200..=299 => Self::Sent,
            404 => Self::Missing,
            429 => Self::Throttled(retry_after.unwrap_or(DEFAULT_RETRY_AFTER)),
            401 | 403 | 503 => Self::Unreachable(Some(code)),
            _ => Self::Rejected(code),
        }
    }

    /// The status code behind this outcome, 0 if there was no answer
    pub fn code(&self) -> u16 {
        match self {
            Self::Sent => 200,
            Self::Missing => 404,
            Self::Throttled(_) => 429,
            Self::Unreachable(code) => code.unwrap_or(0),
            Self::Rejected(code) => *code,
        }
    }
}

/// HTTP/HTTPS client for Miniserver
pub struct MiniserverHttpClient {
    config: MiniserverConfig,
    client: Client,
    delta_cache: DeltaCache,
    reboot_detector: RebootDetector,
    monitor_callback: Option<MonitorCallback>,
}

impl std::fmt::Debug for MiniserverHttpClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MiniserverHttpClient")
            .field("config", &self.config)
            .field("client", &self.client)
            .field("delta_cache", &self.delta_cache)
            .field("reboot_detector", &self.reboot_detector)
            .field("has_monitor", &self.monitor_callback.is_some())
            .finish()
    }
}

/// Raw answer of the Miniserver
struct HttpAnswer {
    status: StatusCode,
    retry_after: Option<Duration>,
    body: String,
}

/// Miniserver XML response structure
#[derive(Debug, Deserialize, Serialize)]
#[allow(dead_code)]
struct MiniserverResponse {
    #[serde(rename = "@value")]
    value: Option<String>,

    #[serde(rename = "@Code")]
    code: Option<String>,
}

impl MiniserverHttpClient {
    /// Create a new HTTP client for a Miniserver
    pub fn new(config: MiniserverConfig) -> Result<Self> {
        // Build HTTP client with SSL verification disabled (for self-signed certs)
        let client = ClientBuilder::new()
            .timeout(Duration::from_secs(5))
            .danger_accept_invalid_certs(true) // Accept self-signed certificates
            .danger_accept_invalid_hostnames(true)
            .build()
            .map_err(|e| Error::network(format!("Failed to create HTTP client: {}", e)))?;

        let delta_cache = DeltaCache::new();
        let reboot_detector = RebootDetector::new(config.clone());

        Ok(Self {
            config,
            client,
            delta_cache,
            reboot_detector,
            monitor_callback: None,
        })
    }

    /// Set monitor callback for tracking communication
    pub fn set_monitor_callback(&mut self, callback: MonitorCallback) {
        self.monitor_callback = Some(callback);
    }

    /// Emit a monitoring event
    fn emit_event(&self, event: MonitorEvent) {
        if let Some(callback) = &self.monitor_callback {
            callback(event);
        }
    }

    /// Send HTTP command to Miniserver (mshttp_send equivalent)
    ///
    /// # Arguments
    /// * `params` - Vector of (parameter, value) tuples
    ///
    /// # Returns
    /// HashMap with parameter names as keys and success status as values
    pub async fn send(&self, params: Vec<(String, String)>) -> Result<HashMap<String, bool>> {
        let mut results = HashMap::new();

        for (param, value) in params {
            let success = self.send_single(&param, &value).await.is_ok();
            results.insert(param, success);
        }

        Ok(results)
    }

    /// Send one value and report what the Miniserver did with it
    pub async fn send_one(&self, param: &str, value: &str) -> SendOutcome {
        let command = format!("/dev/sps/io/{}/{}", encode(param), encode(value));
        let url = self.build_url(&command);
        let params = format!("{}={}", param, value);

        self.emit_event(MonitorEvent {
            direction: "sent".to_string(),
            protocol: "http".to_string(),
            url: Some(url.clone()),
            params: Some(params.clone()),
            response: None,
            code: None,
            error: None,
        });

        let answer = match self.request(&command).await {
            Ok(answer) => answer,
            Err(e) => {
                debug!("No answer from Miniserver for {}: {}", param, e);
                self.emit_event(MonitorEvent {
                    direction: "error".to_string(),
                    protocol: "http".to_string(),
                    url: Some(url),
                    params: Some(params),
                    response: None,
                    code: None,
                    error: Some(e.to_string()),
                });
                return SendOutcome::Unreachable(None);
            }
        };

        // The Miniserver may answer HTTP 200 and put the real result into the XML
        let code = if answer.status.is_success() {
            match extract_xml_attr(&answer.body, "Code") {
                Some(code) => code.parse().unwrap_or(500),
                None => 200,
            }
        } else {
            answer.status.as_u16()
        };

        self.emit_event(MonitorEvent {
            direction: "received".to_string(),
            protocol: "http".to_string(),
            url: Some(url),
            params: None,
            response: extract_xml_attr(&answer.body, "value"),
            code: Some(code.to_string()),
            error: None,
        });

        SendOutcome::from_code(code, answer.retry_after)
    }

    /// Send single parameter/value pair
    async fn send_single(&self, param: &str, value: &str) -> Result<String> {
        let command = format!("/dev/sps/io/{}/{}", encode(param), encode(value));
        let url = self.build_url(&command);

        // Emit sent event
        self.emit_event(MonitorEvent {
            direction: "sent".to_string(),
            protocol: "http".to_string(),
            url: Some(url.clone()),
            params: Some(format!("{}={}", param, value)),
            response: None,
            code: None,
            error: None,
        });

        let result = self.call(&command).await;

        match result {
            Ok((response_value, code, _raw)) => {
                // Emit received event
                self.emit_event(MonitorEvent {
                    direction: "received".to_string(),
                    protocol: "http".to_string(),
                    url: Some(url),
                    params: None,
                    response: response_value.clone(),
                    code: code.clone(),
                    error: None,
                });

                // Check response code
                if let Some(code_str) = &code {
                    if code_str == "200" {
                        Ok(response_value.unwrap_or_default())
                    } else {
                        Err(Error::miniserver(format!(
                            "Miniserver returned error code: {}",
                            code_str
                        )))
                    }
                } else {
                    Ok(response_value.unwrap_or_default())
                }
            }
            Err(e) => {
                // Emit error event
                self.emit_event(MonitorEvent {
                    direction: "error".to_string(),
                    protocol: "http".to_string(),
                    url: Some(url),
                    params: Some(format!("{}={}", param, value)),
                    response: None,
                    code: None,
                    error: Some(e.to_string()),
                });
                Err(e)
            }
        }
    }

    /// Send HTTP command with delta optimization (mshttp_send_mem equivalent)
    ///
    /// Only sends if values have changed from cached version
    pub async fn send_with_memory(&mut self, params: Vec<(String, String)>) -> Result<bool> {
        // Check for Miniserver reboot
        if self.reboot_detector.check_reboot().await? {
            debug!("Miniserver rebooted, clearing delta cache");
            self.delta_cache.clear();
        }

        // Filter params that have changed
        let changed_params: Vec<_> = params
            .into_iter()
            .filter(|(k, v)| self.delta_cache.has_changed(k, v))
            .collect();

        if changed_params.is_empty() {
            trace!("No parameters changed, skipping send");
            return Ok(false);
        }

        // Send changed parameters
        let results = self.send(changed_params.clone()).await?;

        // Update cache for successful sends
        for (param, value) in changed_params {
            if results.get(&param).copied().unwrap_or(false) {
                self.delta_cache.update(&param, value);
            }
        }

        Ok(true)
    }

    /// Get values from Miniserver (mshttp_get equivalent)
    ///
    /// # Arguments
    /// * `params` - Vector of parameter names to retrieve
    ///
    /// # Returns
    /// HashMap with parameter names as keys and values (or None if not found)
    pub async fn get(&self, params: Vec<String>) -> Result<HashMap<String, Option<String>>> {
        let mut results = HashMap::new();

        for param in params {
            let value = self.get_single(&param).await.ok();
            results.insert(param, value);
        }

        Ok(results)
    }

    /// Get single parameter value
    async fn get_single(&self, param: &str) -> Result<String> {
        // Try with /all suffix first
        let command = format!("/dev/sps/io/{}/all", encode(param));
        let result = self.call(&command).await;

        match result {
            Ok((Some(value), _, _)) => {
                // Workaround for analog outputs that always return 0 with /all
                if value == "0" {
                    // Try without /all suffix
                    let command_plain = format!("/dev/sps/io/{}", encode(param));
                    if let Ok((Some(val), _, _)) = self.call(&command_plain).await {
                        if val != "0" {
                            return Ok(val);
                        }
                    }
                }
                Ok(value)
            }
            Ok((None, _, _)) => Err(Error::miniserver("No value in response")),
            Err(_e) => {
                // Fallback to plain endpoint
                let command_plain = format!("/dev/sps/io/{}", encode(param));
                let (value, _, _) = self.call(&command_plain).await?;
                value.ok_or_else(|| Error::miniserver("No value in response"))
            }
        }
    }

    /// Raw HTTP call to Miniserver (mshttp_call equivalent)
    /// Redact credentials from URL for secure logging
    fn redact_url_credentials(url: &str) -> String {
        // Replace user:pass@ with ***:***@
        if let Some(at_pos) = url.find('@') {
            if let Some(proto_end) = url.find("://") {
                let proto_part = &url[..proto_end + 3]; // "http://"
                let after_at = &url[at_pos..]; // "@host:port/path"
                return format!("{}***:***{}", proto_part, after_at);
            }
        }
        url.to_string()
    }

    ///
    /// # Arguments
    /// * `command` - Command path (e.g., "/dev/sps/io/V1/100")
    ///
    /// # Returns
    /// Tuple of (value, code, raw_response)
    pub async fn call(&self, command: &str) -> Result<(Option<String>, Option<String>, String)> {
        let answer = self.request(command).await?;

        if !answer.status.is_success() {
            return Err(Error::network(format!("HTTP error: {}", answer.status)));
        }

        // Parse XML response
        let (value, code) = self.parse_response(&answer.body)?;

        Ok((value, code, answer.body))
    }

    /// GET a command path and return the answer, whatever its status
    async fn request(&self, command: &str) -> Result<HttpAnswer> {
        let url = self.build_url(command);

        debug!(
            "Miniserver HTTP call: {}",
            Self::redact_url_credentials(&url)
        );

        let response = self
            .client
            .get(&url)
            .basic_auth(&self.config.admin_raw, Some(&self.config.pass_raw))
            .send()
            .await
            .map_err(|e| Error::network(format!("HTTP request failed: {}", e)))?;

        let status = response.status();
        let retry_after = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse().ok())
            .map(|secs| Duration::from_secs(secs).min(MAX_RETRY_AFTER));
        let body = response
            .text()
            .await
            .map_err(|e| Error::network(format!("Failed to read response: {}", e)))?;

        trace!("Response ({}): {}", status, body);

        Ok(HttpAnswer {
            status,
            retry_after,
            body,
        })
    }

    /// Build URL without credentials (credentials are sent via basic_auth)
    fn build_url(&self, command: &str) -> String {
        format!("{}{}", self.config.build_base_url(), command)
    }

    /// Parse XML response from Miniserver
    fn parse_response(&self, xml: &str) -> Result<(Option<String>, Option<String>)> {
        // Simple XML parsing - look for value and Code attributes
        let value = extract_xml_attr(xml, "value");
        let code = extract_xml_attr(xml, "Code");

        Ok((value, code))
    }

    /// Download binary data from Miniserver (for /dev/cfg/backup etc.)
    ///
    /// Returns `(bytes, suggested_filename)`. The filename is taken from the
    /// Content-Disposition header when present, otherwise derived from the path.
    pub async fn download_bytes(&self, command: &str) -> Result<(Vec<u8>, String)> {
        let url = self.build_url(command);

        debug!(
            "Miniserver download: {}",
            Self::redact_url_credentials(&url)
        );

        let response = self
            .client
            .get(&url)
            .basic_auth(&self.config.admin_raw, Some(&self.config.pass_raw))
            .send()
            .await
            .map_err(|e| Error::network(format!("HTTP request failed: {}", e)))?;

        let status = response.status();
        if !status.is_success() {
            return Err(Error::network(format!("HTTP error: {}", status)));
        }

        // Try to extract filename from Content-Disposition header
        let suggested_filename = response
            .headers()
            .get("content-disposition")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| {
                v.split(';').find_map(|part| {
                    let part = part.trim();
                    part.strip_prefix("filename=")
                        .map(|f| f.trim_matches('"').to_string())
                })
            })
            .unwrap_or_else(|| {
                // Fall back to last path segment
                command.rsplit('/').next().unwrap_or("backup").to_string()
            });

        let bytes = response
            .bytes()
            .await
            .map_err(|e| Error::network(format!("Failed to read response body: {}", e)))?
            .to_vec();

        Ok((bytes, suggested_filename))
    }

    /// Clear the delta cache
    pub fn clear_cache(&mut self) {
        self.delta_cache.clear();
    }
}

/// Extract XML attribute value (simple implementation)
fn extract_xml_attr(xml: &str, attr: &str) -> Option<String> {
    let pattern = format!("{}=\"", attr);
    if let Some(start) = xml.find(&pattern) {
        let start_pos = start + pattern.len();
        if let Some(end) = xml[start_pos..].find('"') {
            return Some(xml[start_pos..start_pos + end].to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_xml_attr() {
        let xml = r#"<LL value="123" Code="200"/>"#;
        assert_eq!(extract_xml_attr(xml, "value"), Some("123".to_string()));
        assert_eq!(extract_xml_attr(xml, "Code"), Some("200".to_string()));
        assert_eq!(extract_xml_attr(xml, "missing"), None);
    }

    #[test]
    fn test_build_url() {
        let config = MiniserverConfig {
            transport: "http".to_string(),
            ipaddress: "192.168.1.100".to_string(),
            port: "80".to_string(),
            credentials_raw: "admin:password".to_string(),
            ..Default::default()
        };

        let client = MiniserverHttpClient::new(config).unwrap();
        let url = client.build_url("/dev/sps/io/V1/100");

        assert!(url.contains("192.168.1.100"));
        assert!(url.contains("/dev/sps/io/V1/100"));
    }

    /// Serve one canned HTTP response and return a client pointing at it
    async fn client_for(response: &'static str) -> MiniserverHttpClient {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf).await;
            stream.write_all(response.as_bytes()).await.unwrap();
        });
        client_on_port(port)
    }

    fn client_on_port(port: u16) -> MiniserverHttpClient {
        MiniserverHttpClient::new(MiniserverConfig {
            transport: "http".to_string(),
            ipaddress: "127.0.0.1".to_string(),
            port: port.to_string(),
            ..Default::default()
        })
        .unwrap()
    }

    async fn outcome_of(response: &'static str) -> SendOutcome {
        client_for(response).await.send_one("in", "1").await
    }

    #[tokio::test]
    async fn send_one_reports_sent() {
        let outcome = outcome_of(
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n<LL value=\"1\" Code=\"200\"/>",
        )
        .await;
        assert_eq!(outcome, SendOutcome::Sent);
        assert_eq!(outcome.code(), 200);
    }

    #[tokio::test]
    async fn send_one_reports_missing_from_status_and_from_xml() {
        let by_status = outcome_of("HTTP/1.1 404 Not Found\r\nConnection: close\r\n\r\n").await;
        let by_xml = outcome_of(
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n<LL value=\"0\" Code=\"404\"/>",
        )
        .await;
        assert_eq!(by_status, SendOutcome::Missing);
        assert_eq!(by_xml, SendOutcome::Missing);
    }

    #[tokio::test]
    async fn send_one_reads_retry_after() {
        let with_header = outcome_of(
            "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 52\r\nConnection: close\r\n\r\n",
        )
        .await;
        let without_header =
            outcome_of("HTTP/1.1 429 Too Many Requests\r\nConnection: close\r\n\r\n").await;
        let absurd = outcome_of(
            "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 18446744073709551615\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(with_header, SendOutcome::Throttled(Duration::from_secs(52)));
        assert_eq!(with_header.code(), 429);
        assert_eq!(
            without_header,
            SendOutcome::Throttled(Duration::from_secs(60))
        );
        assert_eq!(absurd, SendOutcome::Throttled(MAX_RETRY_AFTER));
    }

    #[tokio::test]
    async fn send_one_reports_unreachable_and_rejected() {
        let busy =
            outcome_of("HTTP/1.1 503 Service Unavailable\r\nConnection: close\r\n\r\n").await;
        let denied = outcome_of("HTTP/1.1 401 Unauthorized\r\nConnection: close\r\n\r\n").await;
        let other = outcome_of("HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n").await;
        assert_eq!(busy, SendOutcome::Unreachable(Some(503)));
        assert_eq!(denied, SendOutcome::Unreachable(Some(401)));
        assert_eq!(other, SendOutcome::Rejected(400));

        // A port that was just released refuses the connection
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let refused = client_on_port(port).send_one("in", "1").await;
        assert_eq!(refused, SendOutcome::Unreachable(None));
        assert_eq!(refused.code(), 0);
    }
}
