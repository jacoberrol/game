//! The date and time in the world, kept the same as on the server.

use std::time::Instant;

use game_core::clock::Clock;

/// How late a clock from the server can arrive, in seconds. The connection counts as lost after
/// about as long without news.
const LATEST: f64 = 5.0;

/// A clock from the server, and when it arrived.
///
/// It goes on by itself between the clocks that the server sends. It needs those, because the
/// timer of a computer stops while the computer sleeps, and is never quite exact.
#[derive(Clone, Copy, Debug)]
pub struct ServerClock {
    pub clock: Clock,
    pub received: Instant,
}

impl ServerClock {
    pub fn at(&self, now: Instant) -> Clock {
        (self.clock).after(now.saturating_duration_since(self.received))
    }

    /// Takes in a newer clock from the server.
    ///
    /// Every clock is a little old when it arrives, and some more than others. So one that is
    /// ahead is always better than this one. One that is behind was most likely just slow, and
    /// using it would move the sun back and forth, unless it is too far behind for that.
    pub fn update(&mut self, newer: Self) {
        let ahead = newer.clock.seconds_ahead_of(&self.at(newer.received));
        if ahead > 0.0 || ahead < -LATEST {
            *self = newer;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use game_core::clock::Settings;

    use super::*;

    const SETTINGS: &str = include_str!("../../../../data/clock.toml");
    const START: f64 = 1_800_000_000.0;

    /// The clock of a server `seconds` after the start.
    fn server(seconds: f64) -> Clock {
        Settings::parse(SETTINGS)
            .unwrap()
            .real_clock(START + seconds)
    }

    fn assert_shows(clock: &ServerClock, now: Instant, seconds: f64, tolerance: f64) {
        let off = clock.at(now).seconds_ahead_of(&server(seconds));
        assert!(off.abs() <= tolerance, "{off} s off");
    }

    #[test]
    fn a_clock_that_stood_still_is_corrected() {
        let start = Instant::now();
        // Also for a whole day of the world and more, and when the server's clock was set back.
        for asleep in [60.0, 3600.0, 7200.0, 30_000.0, -600.0] {
            let mut clock = ServerClock {
                clock: server(0.0),
                received: start,
            };
            let now = start + Duration::from_secs(10);
            clock.update(ServerClock {
                clock: server(10.0 + asleep),
                received: now,
            });
            assert_shows(&clock, now, 10.0 + asleep, 0.001);
        }
    }

    #[test]
    fn delays_that_vary_never_move_the_sun_back() {
        let start = Instant::now();
        let delays = [0.3, 0.05, 1.5, 0.04, 0.2, 4.0, 0.9, 0.06, 0.05, 2.5];
        let mut clock = ServerClock {
            clock: server(0.0),
            received: start + Duration::from_secs_f64(0.4),
        };
        for (number, delay) in (1..).zip(delays.into_iter().cycle().take(200)) {
            let sent = 5.0 * f64::from(number);
            let received = start + Duration::from_secs_f64(sent + delay);
            let before = clock.at(received);
            clock.update(ServerClock {
                clock: server(sent),
                received,
            });
            let moved = clock.at(received).seconds_ahead_of(&before);
            assert!((0.0..0.4).contains(&moved), "{moved}");
            // From the fastest one so far on, nothing changes.
            if number > 4 {
                assert!(moved < 0.001, "{moved}");
                assert_shows(&clock, received, sent + delay, 0.05);
            }
        }
    }

    #[test]
    fn a_timer_that_is_not_exact_stays_close() {
        let start = Instant::now();
        for speed in [0.9999, 1.0001] {
            let mut clock = ServerClock {
                clock: server(0.0),
                received: start,
            };
            // A day and a half.
            for number in 1..65_000 {
                let sent = 2.0 * f64::from(number);
                let received = start + Duration::from_secs_f64(sent * speed);
                clock.update(ServerClock {
                    clock: server(sent),
                    received,
                });
                assert_shows(&clock, received, sent, LATEST + 0.001);
            }
        }
    }
}
