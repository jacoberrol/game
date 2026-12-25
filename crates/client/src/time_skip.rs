//! Going on to another time of day in a solo game, for looking at the light. Only the light follows
//! the time of day, so the server does not need to know.

use std::time::{Duration, Instant};

use game_core::clock::{Clock, Moment};

/// How long to show which moment it is.
const NOTICE_TIME: Duration = Duration::from_secs(2);

pub struct TimeSkip {
    /// Only in a solo game, because everyone in a shared world has the same time.
    allowed: bool,
    /// The part of a day that was skipped so far.
    skipped: f64,
    /// The moment that was chosen last, and when.
    chosen: Option<(Moment, Instant)>,
}

impl TimeSkip {
    pub fn new(allowed: bool) -> Self {
        Self {
            allowed,
            skipped: 0.0,
            chosen: None,
        }
    }

    /// The clock to show for the one of the server.
    pub fn apply(&self, server: Clock) -> Clock {
        server.later_in_day(self.skipped)
    }

    /// Goes on to the next sunrise, midday, sunset or midnight.
    pub fn go_on(&mut self, server: Clock, now: Instant) {
        if !self.allowed {
            return;
        }
        let (moment, left) = self.apply(server).next_moment();
        self.skipped = (self.skipped + left).fract();
        self.chosen = Some((moment, now));
    }

    /// Which moment was chosen, for a short time.
    pub fn notice(&self, now: Instant) -> Option<String> {
        let (moment, since) = self.chosen?;
        let is_new = now.saturating_duration_since(since) < NOTICE_TIME;
        is_new.then(|| moment.to_string())
    }
}
