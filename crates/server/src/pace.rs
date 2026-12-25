//! Decides how much land may be on its way to a player, so that positions do not wait behind it.
//!
//! Between the server and a slow player, the network can hold land for many seconds. The only way
//! to know is to ask: a ping follows the land, and the pong says that everything before it has
//! arrived. Pongs come from the player, so a missing or false one must not matter to anyone else.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use prost::bytes::Bytes;

/// Bytes on their way at the start, before anything is known about the connection. Few, because
/// the time that a pong takes without land in the way has to be found out first.
const FIRST_LIMIT: u64 = 1;
/// Enough for the most that is sent in the time a pong takes from the other side of the world.
const MAX_LIMIT: u64 = 256 * 1024;
/// How long land may take in addition to the fastest pong, in steps. What waits in the network
/// delays positions by about as much.
const MAX_WAIT: u64 = 4;

pub struct Pace {
    /// Counts all bytes of land sent so far.
    sent: u64,
    /// The same, for what has certainly arrived.
    arrived: u64,
    /// The most that may be on its way. One column always may.
    limit: u64,
    /// Pings without a pong, oldest first.
    pings: VecDeque<Ping>,
    /// Steps that the fastest pong took.
    fastest: u64,
}

struct Ping {
    /// The land sent before this ping, as in [`Pace::sent`].
    sent: u64,
    /// How much of it was on its way.
    on_its_way: u64,
    step: u64,
    at: Instant,
}

impl Pace {
    pub fn new() -> Self {
        Self {
            sent: 0,
            arrived: 0,
            limit: FIRST_LIMIT,
            pings: VecDeque::new(),
            fastest: u64::MAX - MAX_WAIT,
        }
    }

    pub fn has_room(&self) -> bool {
        self.sent - self.arrived < self.limit
    }

    pub fn land_sent(&mut self, bytes: usize) {
        self.sent += bytes as u64;
    }

    /// What the next ping holds, or `None` if there was no land since the last one.
    pub fn next_ping(&self) -> Option<Bytes> {
        let last = (self.pings.back()).map_or(self.arrived, |ping| ping.sent);
        (self.sent > last).then(|| Bytes::copy_from_slice(&self.sent.to_be_bytes()))
    }

    pub fn ping_sent(&mut self, step: u64) {
        self.pings.push_back(Ping {
            sent: self.sent,
            on_its_way: self.sent - self.arrived,
            step,
            at: Instant::now(),
        });
    }

    /// Whether land has been on its way for longer than this. Then the player has most likely
    /// stopped reading, which too little is sent to notice in another way.
    pub fn is_stuck(&self, limit: Duration) -> bool {
        (self.pings.front()).is_some_and(|ping| ping.at.elapsed() > limit)
    }

    /// Takes in a pong. One pong can answer several pings: clients may leave out all but the
    /// newest.
    pub fn pong(&mut self, content: &[u8], step: u64) {
        let is_answered = |ping: &Ping| ping.sent.to_be_bytes() == content;
        let Some(index) = self.pings.iter().position(is_answered) else {
            return;
        };
        let Some(ping) = self.pings.drain(..=index).next_back() else {
            return;
        };
        self.arrived = ping.sent;
        let took = (step - ping.step).max(1);
        self.fastest = self.fastest.min(took);
        // As much as arrives in the time it may take.
        self.limit = (ping.on_its_way * (self.fastest + MAX_WAIT) / took).min(MAX_LIMIT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sends as much land as there is room for, and a ping. Returns how much that was.
    fn fill(pace: &mut Pace, step: u64) -> (u64, Bytes) {
        let before = pace.sent;
        for _ in 0..=MAX_LIMIT / 1000 {
            if pace.has_room() {
                pace.land_sent(1000);
            }
        }
        let ping = pace.next_ping().unwrap();
        pace.ping_sent(step);
        assert_eq!(pace.next_ping(), None);
        (pace.sent - before, ping)
    }

    #[test]
    fn more_land_follows_when_pongs_are_fast_and_less_when_they_are_slow() {
        let mut pace = Pace::new();
        let mut step = 0;
        let mut send = |took| {
            let (sent, ping) = fill(&mut pace, step);
            step += took;
            pace.pong(&ping, step);
            sent
        };
        assert_eq!(send(2), 1000);
        let most = (0..10).map(|_| send(2)).max().unwrap();
        assert!((MAX_LIMIT..MAX_LIMIT + 1000).contains(&most), "{most}");

        // Slower than ever before, until it takes as long as it may.
        let slow = [send(60), send(60), send(60), send(60)];
        assert!(slow.is_sorted_by(|a, b| a > b), "{slow:?}");
        // One column always follows.
        assert_eq!([send(60), send(60)], [1000, 1000]);
        assert!(send(2) < send(2));
    }

    #[test]
    fn one_pong_answers_all_pings_before_it() {
        let mut pace = Pace::new();
        let (_, first) = fill(&mut pace, 1);
        pace.pong(&first, 2);
        pace.land_sent(1000);
        pace.ping_sent(3);
        pace.land_sent(1000);
        let newest = pace.next_ping().unwrap();
        pace.ping_sent(4);

        pace.pong(&newest, 6);

        assert_eq!(pace.arrived, pace.sent);
        assert!(pace.pings.is_empty());
    }

    #[test]
    fn false_pongs_change_nothing() {
        let mut pace = Pace::new();
        let (_, ping) = fill(&mut pace, 1);
        for content in [&b""[..], b"hello", &[0; 8], &[0xff; 8], &[1; 125]] {
            pace.pong(content, 2);
        }
        assert!(!pace.has_room());
        pace.pong(&ping, 3);
        assert!(pace.has_room());
        // The same one again.
        fill(&mut pace, 4);
        pace.pong(&ping, 5);
        assert!(!pace.has_room());
    }
}
