//! A bounded replay buffer for the SSE event stream: every broadcast event gets a monotonically increasing id,
//! and the last `capacity` events are kept so a reconnecting client that sends `Last-Event-ID` can be caught up
//! instead of silently missing what happened while it was away. When the client's id has already been evicted
//! (or comes from an earlier server run), `since` reports a gap and the client should do a full refresh.
//! Memory is bounded by `capacity` events; nothing else grows.
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

/// What a reconnecting client gets.
#[derive(Debug, PartialEq, Eq)]
pub enum Replay {
    /// Every event after the client's id, oldest first (empty when it's already up to date).
    Events(Vec<(u64, String)>),
    /// Some events after the client's id were evicted (or the id is unknown): refetch everything.
    Gap,
}

#[derive(Debug)]
pub struct SseRing {
    buf: VecDeque<(u64, String)>,
    capacity: usize,
    next_id: u64,
}

impl SseRing {
    /// A ring keeping the last `capacity` events (at least 1).
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.max(1);
        Self { buf: VecDeque::with_capacity(capacity), capacity, next_id: 1 }
    }

    /// Stores an event, evicting the oldest when full, and returns its id (ids start at 1 and never repeat).
    pub fn push(&mut self, data: impl Into<String>) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        if self.buf.len() == self.capacity {
            self.buf.pop_front();
        }
        self.buf.push_back((id, data.into()));
        id
    }

    /// The id of the newest event (0 before any).
    pub fn last_id(&self) -> u64 {
        self.next_id - 1
    }

    pub fn len(&self) -> usize {
        self.buf.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    /// Events after `last` (a client's `Last-Event-ID`).
    pub fn since(&self, last: u64) -> Replay {
        if last > self.last_id() {
            // An id from the future: the server restarted and ids began again.
            return Replay::Gap;
        }
        let oldest = self.buf.front().map_or(self.next_id, |(id, _)| *id);
        if last + 1 < oldest {
            return Replay::Gap;
        }
        Replay::Events(self.buf.iter().filter(|(id, _)| *id > last).cloned().collect())
    }
}

/// Parses a `Last-Event-ID` header value; anything that isn't a plain id counts as absent.
pub fn parse_last_event_id(v: &str) -> Option<u64> {
    v.trim().parse().ok()
}

/// Thread-safe SSE replay ring paired with a live broadcast channel.
#[derive(Clone)]
pub struct SseBus {
    ring: Arc<Mutex<SseRing>>,
    tx: broadcast::Sender<(u64, String)>,
}

impl Default for SseBus {
    fn default() -> Self {
        Self::new(512)
    }
}

impl SseBus {
    pub fn new(capacity: usize) -> Self {
        Self {
            ring: Arc::new(Mutex::new(SseRing::new(capacity))),
            tx: broadcast::channel(1024).0,
        }
    }

    /// Stores an event in the replay ring and broadcasts `(id, data)` to live subscribers.
    pub fn publish(&self, data: String) -> u64 {
        let mut ring = self.ring.lock().unwrap();
        let id = ring.push(data.clone());
        let _ = self.tx.send((id, data));
        id
    }

    /// Atomically subscribes to live events and returns any missed events since `last_id`.
    pub fn subscribe(&self, last_id: Option<u64>) -> (Replay, u64, broadcast::Receiver<(u64, String)>) {
        let ring = self.ring.lock().unwrap();
        let rx = self.tx.subscribe();
        let newest = ring.last_id();
        let replay = match last_id {
            Some(id) => ring.since(id),
            None => Replay::Events(Vec::new()),
        };
        (replay, newest, rx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(r: Replay) -> Vec<u64> {
        match r {
            Replay::Events(e) => e.into_iter().map(|(id, _)| id).collect(),
            Replay::Gap => panic!("unexpected gap"),
        }
    }

    #[test]
    fn replays_events_after_the_clients_id() {
        let mut r = SseRing::new(8);
        for i in 0..5 {
            r.push(format!("e{i}"));
        }
        assert_eq!(r.last_id(), 5);
        assert_eq!(ids(r.since(2)), [3, 4, 5]);
        assert_eq!(ids(r.since(5)), Vec::<u64>::new(), "up to date");
        assert_eq!(r.since(0), Replay::Events((1..=5).map(|i| (i, format!("e{}", i - 1))).collect()));
    }

    #[test]
    fn stays_bounded_and_reports_evicted_gaps() {
        let mut r = SseRing::new(3);
        for i in 0..10 {
            r.push(format!("e{i}"));
        }
        assert_eq!(r.len(), 3);
        assert_eq!(ids(r.since(7)), [8, 9, 10]);
        assert_eq!(r.since(6), Replay::Gap, "event 7 was evicted");
        assert_eq!(r.since(11), Replay::Gap, "an id from before a restart");
    }

    #[test]
    fn empty_ring_and_header_parsing() {
        let r = SseRing::new(0);
        assert!(r.is_empty());
        assert_eq!(r.last_id(), 0);
        assert_eq!(ids(r.since(0)), Vec::<u64>::new());
        assert_eq!(r.since(3), Replay::Gap);
        assert_eq!(parse_last_event_id(" 42 "), Some(42));
        assert_eq!(parse_last_event_id("abc"), None);
    }

    #[test]
    fn bus_replays_and_streams_without_gaps_or_duplicates() {
        let bus = SseBus::new(2);
        let id1 = bus.publish("a".into());
        let id2 = bus.publish("b".into());
        assert_eq!((id1, id2), (1, 2));

        let (replay, newest, mut rx) = bus.subscribe(Some(1));
        assert_eq!(newest, 2);
        assert_eq!(replay, Replay::Events(vec![(2, "b".into())]));

        let id3 = bus.publish("c".into());
        assert_eq!(rx.try_recv().unwrap(), (id3, "c".into()));

        let (gap, _, _) = bus.subscribe(Some(0));
        assert_eq!(gap, Replay::Gap);
    }
}
