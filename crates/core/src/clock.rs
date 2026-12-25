//! The date and time of the world, and where the sun is.
//!
//! This never asks what time it is: the caller does. Directions are `[x, y, z]` as in
//! [`position`](crate::position): x goes east, y up and z south, so north is towards negative z.

use std::f64::consts::{PI, TAU};
use std::fmt;
use std::ops::RangeInclusive;
use std::str::FromStr;
use std::time::Duration;

use serde::Deserialize;

/// Real seconds in a year, on average over the leap years.
pub const REAL_YEAR: f64 = 365.2425 * REAL_DAY;
const REAL_DAY: f64 = 86_400.0;
/// The start of spring in 2026, on March 20 at 14:46 UTC, in seconds since 1970.
const EQUINOX: f64 = 1_774_017_960.0;
/// The start of spring in a year of 365 days, counted from the start of January 1.
const EQUINOX_DAY: f64 = 78.6;
const DAYS: f64 = 365.0;
/// How far the axis of the earth is tilted, in degrees.
const TILT: f64 = 23.44;
/// The height of the sun's middle at sunrise and sunset, in degrees. The air bends its light,
/// and its upper edge comes first.
const SUNRISE_HEIGHT: f64 = -0.833;

/// How long days and years can be, in seconds. Shorter days would flash.
const LENGTHS: RangeInclusive<f64> = 5.0..=REAL_YEAR;
/// The part of a day that is a minute, where a day has 24 hours.
const MINUTE: f64 = 1.0 / (24.0 * 60.0);
const LATITUDES: RangeInclusive<f64> = -89.0..=89.0;

const MONTHS: [(&str, u16); 12] = [
    ("January", 31),
    ("February", 28),
    ("March", 31),
    ("April", 30),
    ("May", 31),
    ("June", 30),
    ("July", 31),
    ("August", 31),
    ("September", 30),
    ("October", 31),
    ("November", 30),
    ("December", 31),
];

/// The numbers in `data/clock.toml`.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    latitude: f64,
    day_length: f64,
}

impl Settings {
    /// Parses and checks the text of `clock.toml`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let settings: Self =
            toml::from_str(text).map_err(|error| format!("invalid clock settings: {error}"))?;
        (settings.real_clock(0.0).check())
            .map_err(|rule| format!("invalid clock settings: {rule}"))?;
        Ok(settings)
    }

    /// The clock at a real time, in seconds since 1970 in UTC. The season is that of the real
    /// date, and midnight is at each multiple of the length of a day.
    pub fn real_clock(&self, unix_time: f64) -> Clock {
        Clock {
            season: ((unix_time - EQUINOX) / REAL_YEAR).rem_euclid(1.0),
            time: (unix_time / self.day_length).rem_euclid(1.0),
            year_length: REAL_YEAR,
            day_length: self.day_length,
            latitude: self.latitude,
        }
    }

    /// A clock for testing, which starts at noon. Its years have exactly 365 days.
    pub fn test_clock(
        &self,
        date: Date,
        day_length: Option<f64>,
        year_length: Option<f64>,
    ) -> Clock {
        Clock {
            season: date.season(),
            time: 0.5,
            year_length: year_length.unwrap_or(DAYS * REAL_DAY),
            day_length: day_length.unwrap_or(self.day_length),
            latitude: self.latitude,
        }
    }
}

/// A moment in the world, and how fast time moves on from there.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Clock {
    /// The part of the year since the start of spring, from 0 to 1.
    pub season: f64,
    /// The part of the day since midnight, from 0 to 1.
    pub time: f64,
    /// Real seconds in a year and in a day.
    pub year_length: f64,
    pub day_length: f64,
    /// Degrees north.
    pub latitude: f64,
}

/// A moment that every day has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moment {
    Sunrise,
    Midday,
    Sunset,
    Midnight,
}

impl fmt::Display for Moment {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

impl Clock {
    /// Returns the clock if all its numbers make sense, and otherwise the rule they break.
    pub fn check(self) -> Result<Self, &'static str> {
        // Not true for NaN.
        if !(0.0..1.0).contains(&self.season) || !(0.0..1.0).contains(&self.time) {
            Err("season and time must be from 0 to below 1")
        } else if !LENGTHS.contains(&self.day_length) || !LENGTHS.contains(&self.year_length) {
            Err("the length of a day and a year must be from 5 seconds to a real year")
        } else if !LATITUDES.contains(&self.latitude) {
            Err("latitude must be from -89 to 89")
        } else {
            Ok(self)
        }
    }

    /// The same clock some real time later.
    pub fn after(self, elapsed: Duration) -> Self {
        let elapsed = elapsed.as_secs_f64();
        Self {
            season: (self.season + elapsed / self.year_length).fract(),
            time: (self.time + elapsed / self.day_length).fract(),
            ..self
        }
    }

    /// How much real time this clock is ahead of another one that is as fast. Negative if it is
    /// behind. Up to half a year, because the season tells days apart.
    pub fn seconds_ahead_of(&self, other: &Self) -> f64 {
        let apart = |part: f64, other: f64| part - other - (part - other).round();
        let by_season = apart(self.season, other.season) * self.year_length;
        let by_time = apart(self.time, other.time) * self.day_length;
        // The longer of a day and a year tells more.
        if self.year_length > self.day_length {
            by_season
        } else {
            by_time
        }
    }

    /// Whether this is a [test clock](Settings::test_clock).
    pub fn is_test(&self) -> bool {
        self.year_length != REAL_YEAR
    }

    /// The date, in a year of 365 days.
    pub fn date(&self) -> Date {
        let day = (self.season * DAYS + EQUINOX_DAY).rem_euclid(DAYS);
        // Rounding can leave a date a tiny bit before its start.
        Date((day + 1e-6) as u16 % 365)
    }

    /// The direction to the sun, with a length of 1. Its height is negative at night.
    pub fn sun(&self) -> [f64; 3] {
        let (sin_latitude, cos_latitude) = self.latitude.to_radians().sin_cos();
        let (sin_tilt, cos_tilt) = self.declination().sin_cos();
        let (sin_turn, cos_turn) = (TAU * (self.time - 0.5)).sin_cos();
        let north = cos_latitude * sin_tilt - sin_latitude * cos_tilt * cos_turn;
        let up = sin_latitude * sin_tilt + cos_latitude * cos_tilt * cos_turn;
        [-cos_tilt * sin_turn, up, -north]
    }

    /// From sunrise to sunset on this date, where a day has 24 hours.
    pub fn hours_of_daylight(&self) -> f64 {
        let latitude = self.latitude.to_radians();
        let tilt = self.declination();
        let turn = (SUNRISE_HEIGHT.to_radians().sin() - latitude.sin() * tilt.sin())
            / (latitude.cos() * tilt.cos());
        24.0 * turn.clamp(-1.0, 1.0).acos() / PI
    }

    /// The next moment on this date, and which part of a day is left until then. One that is
    /// less than a minute of the world away counts as reached, because the light is the same.
    pub fn next_moment(&self) -> (Moment, f64) {
        let half = self.hours_of_daylight() / 48.0;
        let moments = [
            (Moment::Sunrise, 0.5 - half),
            (Moment::Midday, 0.5),
            (Moment::Sunset, 0.5 + half),
            (Moment::Midnight, 1.0),
        ];
        (moments.into_iter())
            .map(|(moment, time)| (moment, (time - self.time).rem_euclid(1.0)))
            .filter(|(_, left)| *left >= MINUTE)
            .min_by(|(_, left), (_, other)| left.total_cmp(other))
            .expect("midday and midnight are never both this close")
    }

    /// The same date at a later time of day, by some part of a day.
    pub fn later_in_day(self, part: f64) -> Self {
        Self {
            time: (self.time + part).fract(),
            ..self
        }
    }

    /// How far north of the equator the sun is, in radians.
    fn declination(&self) -> f64 {
        (TILT.to_radians().sin() * (TAU * self.season).sin()).asin()
    }
}

/// The time of day, such as `14:05`.
impl fmt::Display for Clock {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let minutes = (self.time * 24.0 * 60.0) as u32;
        write!(f, "{:02}:{:02}", minutes / 60, minutes % 60)
    }
}

/// A day of a year with 365 days, counted from 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Date(u16);

impl Date {
    /// The real date in UTC, where February 29 counts as the 28th.
    pub fn at(unix_time: f64) -> Self {
        let mut day = (unix_time / REAL_DAY).max(0.0) as u64;
        let mut year = 1970;
        loop {
            let is_leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
            let days = if is_leap { 366 } else { 365 };
            if day < days {
                let skipped = is_leap && day >= 59;
                return Self((day - u64::from(skipped)) as u16);
            }
            day -= days;
            year += 1;
        }
    }

    /// The season at the start of this date.
    fn season(self) -> f64 {
        ((f64::from(self.0) - EQUINOX_DAY) / DAYS).rem_euclid(1.0)
    }
}

/// Reads a month and a day, such as `06-21`.
impl FromStr for Date {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let read = || {
            let (month, day) = text.split_once('-')?;
            let (month, day): (usize, u16) = (month.parse().ok()?, day.parse().ok()?);
            let (_, days) = MONTHS.get(month.checked_sub(1)?)?;
            let before: u16 = MONTHS[..month - 1].iter().map(|(_, days)| days).sum();
            (1..=*days).contains(&day).then(|| Self(before + day - 1))
        };
        read().ok_or("must be a month and a day of a year with 365 days, such as 06-21")
    }
}

/// Such as `21 June`.
impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let mut day = self.0;
        for (month, days) in MONTHS {
            if day < days {
                return write!(f, "{} {month}", day + 1);
            }
            day -= days;
        }
        unreachable!("a year has 365 days")
    }
}

/// Reads the length of a day or a year in seconds, such as `20s`, `10m`, `2h` or `365d`.
pub fn parse_length(text: &str) -> Result<f64, &'static str> {
    let units = [("s", 1.0), ("m", 60.0), ("h", 3600.0), ("d", REAL_DAY)];
    let read =
        |(unit, seconds)| Some(text.strip_suffix(unit)?.parse::<u32>().ok()? as f64 * seconds);
    let length = (units.into_iter().find_map(read)).ok_or("must look like 20s, 10m, 2h or 365d")?;
    if LENGTHS.contains(&length) {
        Ok(length)
    } else {
        Err("must be from 5s to 365d")
    }
}
