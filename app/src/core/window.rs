//! Message buffering and flush policy for the agent.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::core::domain::{Author, ChannelName, ChatMessage};

/// When to flush the buffered messages for analysis.
#[derive(Debug, Clone)]
pub struct FlushPolicy {
    /// Flush once the oldest buffered message is at least this old.
    pub interval: Duration,
    /// Flush as soon as this many messages are buffered.
    pub max_messages: usize,
    /// Hard cap on buffered messages; oldest are dropped beyond it.
    pub max_buffer: usize,
}

impl Default for FlushPolicy {
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(30),
            max_messages: 20,
            max_buffer: 500,
        }
    }
}

/// A buffer of incoming chat messages awaiting analysis.
#[derive(Debug)]
pub struct Window {
    policy: FlushPolicy,
    ignore_channel: ChannelName,
    ignore_author: Author,
    buf: VecDeque<ChatMessage>,
    oldest_at: Option<Instant>,
    dropped: usize,
}

/// A drained batch ready for analysis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Batch {
    pub messages: Vec<ChatMessage>,
    /// Messages discarded due to overflow since the previous batch.
    pub dropped: usize,
}

impl Window {
    #[must_use]
    pub fn new(policy: FlushPolicy, ignore_channel: ChannelName, ignore_author: Author) -> Self {
        Self {
            policy,
            ignore_channel,
            ignore_author,
            buf: VecDeque::new(),
            oldest_at: None,
            dropped: 0,
        }
    }

    /// Adds a message. Returns `false` when the message is ignored
    /// (it came from the summary channel or from Cateye itself — prevents feedback loops).
    pub fn push(&mut self, msg: ChatMessage, now: Instant) -> bool {
        if msg.channel == self.ignore_channel || msg.author == self.ignore_author {
            return false;
        }
        if self.buf.is_empty() {
            self.oldest_at = Some(now);
        }
        self.buf.push_back(msg);
        while self.buf.len() > self.policy.max_buffer {
            self.buf.pop_front();
            self.dropped += 1;
        }
        true
    }

    /// Re-queues messages at the front (e.g. after a failed analysis), respecting the cap.
    pub fn requeue(&mut self, batch: Batch, now: Instant) {
        self.dropped += batch.dropped;
        for m in batch.messages.into_iter().rev() {
            self.buf.push_front(m);
        }
        if self.oldest_at.is_none() && !self.buf.is_empty() {
            self.oldest_at = Some(now);
        }
        while self.buf.len() > self.policy.max_buffer {
            self.buf.pop_front();
            self.dropped += 1;
        }
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.buf.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    /// Whether a flush is due at `now`.
    #[must_use]
    pub fn should_flush(&self, now: Instant) -> bool {
        if self.buf.is_empty() {
            return false;
        }
        if self.buf.len() >= self.policy.max_messages {
            return true;
        }
        self.oldest_at
            .is_some_and(|t| now.saturating_duration_since(t) >= self.policy.interval)
    }

    /// Drains everything currently buffered.
    pub fn drain(&mut self) -> Batch {
        self.oldest_at = None;
        let dropped = std::mem::take(&mut self.dropped);
        Batch {
            messages: self.buf.drain(..).collect(),
            dropped,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::domain::{MessageId, MessageText};
    use jiff::Timestamp;

    fn msg(id: u64, ch: &str, author: &str) -> ChatMessage {
        ChatMessage {
            id: MessageId(id),
            channel: ChannelName::parse(ch).unwrap(),
            author: Author::parse(author).unwrap(),
            text: MessageText::parse("x").unwrap(),
            ts: Timestamp::now(),
        }
    }

    fn window(max_messages: usize, max_buffer: usize) -> Window {
        Window::new(
            FlushPolicy {
                interval: Duration::from_secs(10),
                max_messages,
                max_buffer,
            },
            ChannelName::parse("cateye-summary").unwrap(),
            Author::parse("cateye").unwrap(),
        )
    }

    #[test]
    fn default_policy() {
        let p = FlushPolicy::default();
        assert_eq!(p.interval, Duration::from_secs(30));
        assert_eq!(p.max_messages, 20);
        assert_eq!(p.max_buffer, 500);
    }

    #[test]
    fn ignores_summary_channel_and_self() {
        let mut w = window(5, 10);
        let now = Instant::now();
        assert!(!w.push(msg(1, "cateye-summary", "bob"), now));
        assert!(!w.push(msg(2, "sre", "cateye"), now));
        assert!(w.push(msg(3, "sre", "bob"), now));
        assert_eq!(w.len(), 1);
    }

    #[test]
    fn flushes_on_count() {
        let mut w = window(2, 10);
        let now = Instant::now();
        assert!(!w.should_flush(now));
        w.push(msg(1, "sre", "a"), now);
        assert!(!w.should_flush(now));
        w.push(msg(2, "sre", "a"), now);
        assert!(w.should_flush(now));
    }

    #[test]
    fn flushes_on_interval() {
        let mut w = window(100, 1000);
        let t0 = Instant::now();
        w.push(msg(1, "sre", "a"), t0);
        assert!(!w.should_flush(t0 + Duration::from_secs(9)));
        assert!(w.should_flush(t0 + Duration::from_secs(10)));
        let b = w.drain();
        assert_eq!(b.messages.len(), 1);
        assert!(w.is_empty());
        assert!(!w.should_flush(t0 + Duration::from_secs(100)));
    }

    #[test]
    fn overflow_drops_oldest_and_reports() {
        let mut w = window(100, 3);
        let now = Instant::now();
        for i in 1..=5 {
            w.push(msg(i, "sre", "a"), now);
        }
        let b = w.drain();
        assert_eq!(b.dropped, 2);
        assert_eq!(
            b.messages.iter().map(|m| m.id.0).collect::<Vec<_>>(),
            vec![3, 4, 5]
        );
        assert_eq!(w.drain().dropped, 0);
    }

    #[test]
    fn requeue_preserves_order_and_cap() {
        let mut w = window(100, 4);
        let now = Instant::now();
        w.push(msg(1, "sre", "a"), now);
        w.push(msg(2, "sre", "a"), now);
        let b = w.drain();
        w.push(msg(3, "sre", "a"), now);
        w.requeue(b, now);
        assert_eq!(w.len(), 3);
        w.push(msg(4, "sre", "a"), now);
        w.push(msg(5, "sre", "a"), now);
        let b = w.drain();
        assert_eq!(
            b.messages.iter().map(|m| m.id.0).collect::<Vec<_>>(),
            vec![2, 3, 4, 5]
        );
        assert_eq!(b.dropped, 1);
        // requeue into empty window sets the timer
        let mut w2 = window(100, 10);
        w2.requeue(b.clone(), now);
        assert!(w2.should_flush(now + Duration::from_secs(10)));
        // requeue overflow
        let mut w3 = window(100, 2);
        w3.requeue(b, now);
        assert_eq!(w3.len(), 2);
        assert_eq!(w3.drain().dropped, 3);
    }
}
