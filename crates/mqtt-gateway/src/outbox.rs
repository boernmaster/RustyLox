//! Outbox for values on their way to the Miniserver over HTTP
//!
//! The message loop offers every value; a single worker takes them out one at a
//! time. There is one slot per virtual input that holds only the latest value,
//! so a slow or throttling Miniserver never builds up a backlog.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

/// An unchanged value is sent again once the last successful send is this old
const REFRESH_AFTER: Duration = Duration::from_secs(600);
/// An input the Miniserver does not know is not tried again for this long
const MISSING_FOR: Duration = Duration::from_secs(600);

/// A value waiting for, or handed to, the HTTP worker
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboxItem {
    /// Virtual input name (topic with slashes replaced by underscores)
    pub param: String,
    /// Original MQTT topic
    pub topic: String,
    pub value: String,
}

#[derive(Default)]
struct State {
    /// Virtual input names in sending order; each name has an entry in `pending`
    queue: VecDeque<String>,
    pending: HashMap<String, OutboxItem>,
    /// Last value the Miniserver accepted, and when
    sent: HashMap<String, (String, Instant)>,
    /// Inputs that accepted a value at least once
    known: HashSet<String>,
    /// Inputs that answered 404 and never accepted a value
    missing: HashMap<String, Instant>,
}

impl State {
    fn drop_pending(&mut self, param: &str) {
        if self.pending.remove(param).is_some() {
            self.queue.retain(|p| p != param);
        }
    }
}

/// Latest-value outbox between the message loop and the HTTP worker
#[derive(Default)]
pub struct Outbox {
    state: Mutex<State>,
    changed: Notify,
}

impl Outbox {
    /// Offer a value. Returns true if it is now waiting to be sent.
    pub fn offer(&self, topic: &str, value: &str, force: bool, now: Instant) -> bool {
        let param = topic.replace('/', "_");
        let mut state = self.lock();

        if let Some(since) = state.missing.get(&param) {
            if now.duration_since(*since) < MISSING_FOR {
                return false;
            }
        }

        let unchanged = state.sent.get(&param).is_some_and(|(sent, at)| {
            sent.as_str() == value && now.duration_since(*at) < REFRESH_AFTER
        });
        if unchanged && !force {
            // A different value may still be waiting; it is outdated now
            state.drop_pending(&param);
            return false;
        }

        let item = OutboxItem {
            param: param.clone(),
            topic: topic.to_string(),
            value: value.to_string(),
        };
        if state.pending.insert(param.clone(), item).is_none() {
            state.queue.push_back(param);
        }
        drop(state);
        self.changed.notify_one();
        true
    }

    /// Wait until at least one value is pending (single consumer)
    pub async fn wait_pending(&self) {
        while self.lock().queue.is_empty() {
            self.changed.notified().await;
        }
    }

    /// Take the next value to send. Report the result with one of the
    /// `mark_*` or `requeue_*` methods; a rejected value needs no report.
    pub fn take(&self) -> Option<OutboxItem> {
        let mut state = self.lock();
        let param = state.queue.pop_front()?;
        // While the request runs nobody knows which value the Miniserver holds,
        // so a change back to the old value must not count as unchanged
        state.sent.remove(&param);
        state.pending.remove(&param)
    }

    /// The Miniserver accepted the value
    pub fn mark_sent(&self, item: OutboxItem, now: Instant) {
        let mut state = self.lock();
        state.missing.remove(&item.param);
        state.known.insert(item.param.clone());
        state.sent.insert(item.param, (item.value, now));
    }

    /// The Miniserver does not know the input
    pub fn mark_missing(&self, item: &OutboxItem, now: Instant) {
        let mut state = self.lock();
        if !state.known.contains(&item.param) {
            state.drop_pending(&item.param);
            state.missing.insert(item.param.clone(), now);
        }
    }

    /// Throttled: this input goes first again, with the newest value
    pub fn requeue_front(&self, item: OutboxItem) {
        let mut state = self.lock();
        let param = item.param.clone();
        if state.pending.contains_key(&param) {
            state.queue.retain(|p| *p != param);
        } else {
            state.pending.insert(param.clone(), item);
        }
        state.queue.push_front(param);
    }

    /// Unreachable: this input goes last, and the Miniserver may have lost
    /// everything it was told, so no remembered value counts any more
    pub fn requeue_back_and_forget(&self, item: OutboxItem) {
        let mut state = self.lock();
        state.sent.clear();
        let param = item.param.clone();
        if !state.pending.contains_key(&param) {
            state.pending.insert(param.clone(), item);
            state.queue.push_back(param);
        }
    }

    /// Try inputs that answered 404 again
    pub fn clear_missing(&self) {
        self.lock().missing.clear();
    }

    /// Drop everything learned about the Miniserver; pending values stay
    pub fn forget_miniserver(&self) {
        let mut state = self.lock();
        state.sent.clear();
        state.known.clear();
        state.missing.clear();
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    /// Take the next item as "param=value"
    fn next(outbox: &Outbox) -> Option<String> {
        outbox.take().map(|i| format!("{}={}", i.param, i.value))
    }

    /// Offer a value, take it and book it as accepted
    fn deliver(outbox: &Outbox, topic: &str, value: &str, now: Instant) {
        assert!(outbox.offer(topic, value, false, now));
        let item = outbox.take().unwrap();
        outbox.mark_sent(item, now);
    }

    #[test]
    fn coalesces_to_the_latest_value_and_keeps_the_position() {
        let (outbox, now) = (Outbox::default(), Instant::now());
        outbox.offer("a/x", "1", false, now);
        outbox.offer("b", "1", false, now);
        outbox.offer("a/x", "2", false, now);
        assert_eq!(next(&outbox).as_deref(), Some("a_x=2"));
        assert_eq!(next(&outbox).as_deref(), Some("b=1"));
        assert_eq!(next(&outbox), None);
    }

    #[test]
    fn unchanged_value_is_sent_again_only_after_ten_minutes() {
        let (outbox, now) = (Outbox::default(), Instant::now());
        deliver(&outbox, "a", "1", now);
        assert!(!outbox.offer("a", "1", false, now + 9 * MINUTE));
        assert_eq!(next(&outbox), None);
        assert!(outbox.offer("a", "1", false, now + 10 * MINUTE));
        assert_eq!(next(&outbox).as_deref(), Some("a=1"));
    }

    #[test]
    fn force_sends_an_unchanged_value() {
        let (outbox, now) = (Outbox::default(), Instant::now());
        deliver(&outbox, "a", "1", now);
        assert!(outbox.offer("a", "1", true, now));
    }

    #[test]
    fn change_back_while_waiting_needs_no_request() {
        let (outbox, now) = (Outbox::default(), Instant::now());
        deliver(&outbox, "a", "1", now);
        assert!(outbox.offer("a", "2", false, now));
        assert!(!outbox.offer("a", "1", false, now));
        assert_eq!(next(&outbox), None);
    }

    #[test]
    fn change_back_during_the_request_still_delivers_the_final_value() {
        let (outbox, now) = (Outbox::default(), Instant::now());
        deliver(&outbox, "a", "1", now);
        outbox.offer("a", "2", false, now);
        let in_flight = outbox.take().unwrap();
        assert!(outbox.offer("a", "1", false, now));
        outbox.mark_sent(in_flight, now);
        assert_eq!(next(&outbox).as_deref(), Some("a=1"));
    }

    #[test]
    fn missing_input_is_skipped_for_ten_minutes() {
        let (outbox, now) = (Outbox::default(), Instant::now());
        outbox.offer("a", "1", false, now);
        let item = outbox.take().unwrap();
        outbox.offer("a", "2", false, now);
        outbox.mark_missing(&item, now);
        assert_eq!(next(&outbox), None, "waiting value is dropped as well");
        assert!(!outbox.offer("a", "3", true, now + 9 * MINUTE));
        assert!(outbox.offer("a", "3", false, now + 10 * MINUTE));
    }

    #[test]
    fn input_that_worked_before_is_not_muted() {
        let (outbox, now) = (Outbox::default(), Instant::now());
        deliver(&outbox, "a", "1", now);
        outbox.offer("a", "2", false, now);
        let item = outbox.take().unwrap();
        outbox.mark_missing(&item, now);
        assert!(outbox.offer("a", "2", false, now));
    }

    #[test]
    fn clearing_the_missing_memory_allows_the_next_try() {
        let (outbox, now) = (Outbox::default(), Instant::now());
        outbox.offer("a", "1", false, now);
        let item = outbox.take().unwrap();
        outbox.mark_missing(&item, now);
        outbox.clear_missing();
        assert!(outbox.offer("a", "1", false, now));
    }

    #[test]
    fn throttled_input_goes_first_with_the_newest_value() {
        let (outbox, now) = (Outbox::default(), Instant::now());
        outbox.offer("a", "1", false, now);
        outbox.offer("b", "1", false, now);
        let item = outbox.take().unwrap();
        outbox.requeue_front(item);
        outbox.offer("a", "2", false, now);
        assert_eq!(next(&outbox).as_deref(), Some("a=2"));

        // The newer value arrived while the request was still running
        let item = outbox.take().unwrap();
        outbox.offer("c", "1", false, now);
        outbox.offer("b", "2", false, now);
        outbox.requeue_front(item);
        assert_eq!(next(&outbox).as_deref(), Some("b=2"));
        assert_eq!(next(&outbox).as_deref(), Some("c=1"));
        assert_eq!(next(&outbox), None);
    }

    #[test]
    fn unreachable_requeues_last_and_forgets_all_values() {
        let (outbox, now) = (Outbox::default(), Instant::now());
        deliver(&outbox, "known", "1", now);
        outbox.offer("a", "1", false, now);
        outbox.offer("b", "1", false, now);
        let item = outbox.take().unwrap();
        outbox.requeue_back_and_forget(item);
        assert!(outbox.offer("known", "1", false, now));
        assert_eq!(next(&outbox).as_deref(), Some("b=1"));
        assert_eq!(next(&outbox).as_deref(), Some("a=1"));
        assert_eq!(next(&outbox).as_deref(), Some("known=1"));
    }

    #[test]
    fn unreachable_keeps_a_newer_value() {
        let (outbox, now) = (Outbox::default(), Instant::now());
        outbox.offer("a", "1", false, now);
        let item = outbox.take().unwrap();
        outbox.offer("a", "2", false, now);
        outbox.requeue_back_and_forget(item);
        assert_eq!(next(&outbox).as_deref(), Some("a=2"));
        assert_eq!(next(&outbox), None);
    }

    #[test]
    fn another_miniserver_gets_every_value_again() {
        let (outbox, now) = (Outbox::default(), Instant::now());
        deliver(&outbox, "a", "1", now);
        outbox.forget_miniserver();
        assert!(outbox.offer("a", "1", false, now));
    }
}
