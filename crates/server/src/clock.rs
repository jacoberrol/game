//! What time it is in the world.

use std::time::{Instant, SystemTime, UNIX_EPOCH};

use game_core::clock::{Clock, Date, Settings, parse_length};

const CLOCK: &str = include_str!("../../../data/clock.toml");

/// Changes to the clock for testing. Without any, the date is the real one, and every server
/// shows the same sun at the same time, also after a restart.
#[derive(clap::Args, Clone, Copy, Debug, Default, PartialEq)]
pub struct ClockOptions {
    /// For testing: how long a day lasts, such as 20s or 10m
    #[arg(long, value_name = "TIME", value_parser = parse_length)]
    pub day_length: Option<f64>,
    /// For testing: how long a year lasts, such as 10m or 2h
    #[arg(long, value_name = "TIME", value_parser = parse_length)]
    pub year_length: Option<f64>,
    /// For testing: the month and day to start at, such as 06-21
    #[arg(long, value_name = "DATE")]
    pub start_date: Option<Date>,
}

impl ClockOptions {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// The clock that all players share.
pub enum WorldClock {
    Real(Settings),
    /// As it was when the server started, and when that was.
    Test(Clock, Instant),
}

impl WorldClock {
    /// # Panics
    ///
    /// If `data/clock.toml`, which is built in, is invalid.
    pub fn new(options: ClockOptions) -> Self {
        let settings = Settings::parse(CLOCK).expect("the clock settings are valid");
        if options.is_empty() {
            return Self::Real(settings);
        }
        let date = (options.start_date).unwrap_or_else(|| Date::at(unix_time()));
        let clock = settings.test_clock(date, options.day_length, options.year_length);
        Self::Test(clock, Instant::now())
    }

    fn now(&self) -> Clock {
        match self {
            Self::Real(settings) => settings.real_clock(unix_time()),
            Self::Test(clock, start) => clock.after(start.elapsed()),
        }
    }

    /// The time now, to send to a player.
    pub fn message(&self) -> game_proto::Clock {
        let clock = self.now();
        game_proto::Clock {
            season: clock.season,
            time: clock.time,
            year_length: clock.year_length,
            day_length: clock.day_length,
            latitude: clock.latitude,
        }
    }
}

/// Seconds since 1970 in UTC.
fn unix_time() -> f64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.unwrap_or_default().as_secs_f64()
}
