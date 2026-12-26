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

#[cfg(test)]
mod tests {
    use game_core::clock::Settings;

    use super::*;
    use crate::game::server_clock::ServerClock;

    /// At midday on a date, with days of 2 hours.
    fn server(date: &str) -> Clock {
        let settings = Settings::parse(include_str!("../../../../data/clock.toml")).unwrap();
        settings.test_clock(date.parse().unwrap(), None, None)
    }

    #[test]
    fn each_press_goes_on_to_the_next_moment_and_says_which() {
        for date in ["06-21", "12-21"] {
            let (server, now) = (server(date), Instant::now());
            let mut skip = TimeSkip::new(true);
            assert_eq!(skip.notice(now), None);
            for expected in ["Sunset", "Midnight", "Sunrise", "Midday", "Sunset"] {
                skip.go_on(server, now);
                assert_eq!(skip.notice(now).as_deref(), Some(expected));
            }
            let sunset = 0.5 + server.hours_of_daylight() / 48.0;
            assert!((skip.apply(server).time - sunset).abs() < 1e-9);

            let after = |millis| skip.notice(now + Duration::from_millis(millis));
            assert!(after(1900).is_some());
            assert_eq!(after(2100), None);
        }
    }

    #[test]
    fn time_goes_on_afterwards_also_with_a_newer_clock_from_the_server() {
        let start = Instant::now();
        let mut clock = ServerClock {
            clock: server("06-21"),
            received: start,
        };
        let mut skip = TimeSkip::new(true);
        skip.go_on(clock.at(start), start);
        skip.go_on(clock.at(start), start);
        let is_midnight_and = |clock: &ServerClock, seconds: u64| {
            let shown = skip.apply(clock.at(start + Duration::from_secs(seconds)));
            let expected = seconds as f64 / shown.day_length;
            assert!((shown.time - expected).abs() < 1e-6, "{shown:?}");
        };
        is_midnight_and(&clock, 0);
        is_midnight_and(&clock, 60);

        // This computer slept, so the server is 10 minutes ahead.
        clock.update(ServerClock {
            clock: clock.clock.after(Duration::from_secs(660)),
            received: start + Duration::from_secs(60),
        });
        let shown = skip.apply(clock.at(start + Duration::from_secs(60)));
        assert!((shown.time - 660.0 / shown.day_length).abs() < 1e-6);
    }

    #[test]
    fn a_shared_world_keeps_its_time() {
        let (server, now) = (server("06-21"), Instant::now());
        let mut skip = TimeSkip::new(false);
        skip.go_on(server, now);
        assert_eq!(skip.apply(server), server);
        assert_eq!(skip.notice(now), None);
    }
}
