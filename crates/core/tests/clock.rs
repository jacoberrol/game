//! Expected numbers are those of a sunrise calculator for 54 degrees north.

use std::time::Duration;

use game_core::clock::{Clock, Date, Moment, REAL_YEAR, Settings, parse_length};

const SETTINGS: &str = include_str!("../../../data/clock.toml");
const DAY: f64 = 86_400.0;
/// 2026-01-01 at 00:00 UTC.
const YEAR_2026: f64 = 1_767_225_600.0;
const MIDSUMMER_2026: f64 = YEAR_2026 + 171.0 * DAY;
const MIDWINTER_2026: f64 = YEAR_2026 + 354.0 * DAY;

fn settings() -> Settings {
    Settings::parse(SETTINGS).unwrap()
}

/// On the date of a real time, at another time of the day.
fn clock(unix_time: f64, hour: f64) -> Clock {
    Clock {
        time: hour / 24.0,
        ..settings().real_clock(unix_time)
    }
}

fn height(clock: Clock) -> f64 {
    clock.sun()[1].asin().to_degrees()
}

/// Where the sun is along the horizon in degrees: 0 is north and 90 is east.
fn compass(clock: Clock) -> f64 {
    let [x, _, z] = clock.sun();
    x.atan2(-z).to_degrees().rem_euclid(360.0)
}

fn assert_near(value: f64, expected: f64, tolerance: f64) {
    assert!(
        (value - expected).abs() <= tolerance,
        "{value}, not {expected}"
    );
}

#[test]
fn the_sun_is_as_high_as_in_northern_europe() {
    assert_near(height(clock(MIDSUMMER_2026, 12.0)), 59.4, 0.5);
    assert_near(height(clock(MIDWINTER_2026, 12.0)), 12.6, 0.5);
    assert_near(height(clock(MIDSUMMER_2026, 0.0)), -12.6, 0.5);
    assert_near(height(clock(MIDWINTER_2026, 0.0)), -59.4, 0.5);
}

#[test]
fn days_are_as_long_as_in_northern_europe() {
    let spring = YEAR_2026 + 78.6 * DAY;
    for (date, hours) in [
        (MIDSUMMER_2026, 17.1),
        (MIDWINTER_2026, 7.4),
        (spring, 12.2),
    ] {
        let daylight = clock(date, 12.0).hours_of_daylight();
        assert_near(daylight, hours, 0.2);
        // The sun is up for just as long.
        let minutes = (0..24 * 60).map(|minute| height(clock(date, f64::from(minute) / 60.0)));
        let up = minutes.filter(|height| *height > -0.833).count();
        assert_near(up as f64 / 60.0, daylight, 0.05);
    }
}

#[test]
fn the_sun_goes_from_east_over_south_to_west() {
    for (date, sunrise) in [(MIDSUMMER_2026, 45.0), (MIDWINTER_2026, 130.0)] {
        let half = clock(date, 12.0).hours_of_daylight() / 2.0;
        assert_near(compass(clock(date, 12.0 - half)), sunrise, 3.0);
        assert_near(compass(clock(date, 12.0)), 180.0, 0.01);
        assert_near(compass(clock(date, 12.0 + half)), 360.0 - sunrise, 3.0);
        for hour in 0..24 {
            let [x, y, z] = clock(date, f64::from(hour)).sun();
            assert_near(x * x + y * y + z * z, 1.0, 1e-9);
        }
    }
}

#[test]
fn seasons_repeat_each_year() {
    // Leap years are 2028 and 2032.
    let mut start = YEAR_2026;
    for year in 2026..2036 {
        for day in [5.0, 80.0, 172.0, 300.0] {
            let days = |start| height(clock(start + day * DAY, 12.0));
            assert_near(days(start), days(YEAR_2026), 0.5);
        }
        start += if year % 4 == 0 { 366.0 } else { 365.0 } * DAY;
    }
}

#[test]
fn neither_midnight_nor_new_year_makes_the_sun_jump() {
    let far = |a: Clock, b: Clock| {
        let (a, b) = (a.sun(), b.sun());
        (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt()
    };
    let settings = settings();
    // The sun turns by 3 degrees a minute, so by 0.05 a second.
    let most = 0.051_f64.to_radians();
    let equinox = YEAR_2026 + 78.615 * DAY;
    for start in [YEAR_2026, YEAR_2026 + 365.0 * DAY, MIDSUMMER_2026, equinox] {
        for second in -4000..4000 {
            let at = |second: i32| settings.real_clock(start + f64::from(second));
            assert!(far(at(second), at(second + 1)) < most);
        }
    }

    // Also through many days and years of a test clock.
    let clock = settings.test_clock("12-30".parse().unwrap(), Some(10.0), Some(600.0));
    for step in 0..100_000_u64 {
        let at = |step: u64| clock.after(Duration::from_millis(10 * step));
        assert!(far(at(step), at(step + 1)) < 0.007);
    }
}

#[test]
fn midnight_is_at_every_even_hour() {
    let settings = settings();
    for hours in [0.0, 2.0, 24.0] {
        let clock = settings.real_clock(YEAR_2026 + hours * 3600.0);
        assert_near(clock.time, 0.0, 1e-6);
    }
    let clock = settings.real_clock(YEAR_2026 + 3.0 * 3600.0);
    assert_near(clock.time, 0.5, 1e-6);
}

#[test]
fn a_clock_goes_on_as_the_real_time_does() {
    let settings = settings();
    let start = YEAR_2026 - 1234.0;
    let later = (settings.real_clock(start)).after(Duration::from_secs(100_000));
    let expected = settings.real_clock(start + 100_000.0);
    assert_near(later.time, expected.time, 1e-6);
    assert_near(later.season, expected.season, 1e-9);
    assert!(!later.is_test());
}

#[test]
fn clocks_can_be_compared() {
    let settings = settings();
    let date = "12-31".parse().unwrap();
    for start in [
        settings.real_clock(MIDWINTER_2026),
        settings.test_clock(date, Some(10.0), Some(600.0)),
        // Here a year is shorter than a day.
        settings.test_clock(date, None, Some(600.0)),
    ] {
        for seconds in [0.0, 0.1, 7.0, 250.0] {
            let later = start.after(Duration::from_secs_f64(seconds));
            assert_near(later.seconds_ahead_of(&start), seconds, 1e-6);
            assert_near(start.seconds_ahead_of(&later), -seconds, 1e-6);
        }
    }
}

#[test]
fn test_clocks_start_at_a_date_and_use_real_lengths_for_the_rest() {
    let settings = settings();
    let date: Date = "02-28".parse().unwrap();

    let clock = settings.test_clock(date, None, None);
    assert_eq!((clock.date(), clock.to_string()), (date, "12:00".into()));
    assert_eq!((clock.day_length, clock.year_length), (7200.0, 365.0 * DAY));
    assert!(clock.is_test() && clock.check().is_ok());

    let clock = settings.test_clock(date, Some(20.0), Some(365.0));
    assert_eq!((clock.day_length, clock.year_length), (20.0, 365.0));
    let day = |days: f64| {
        clock
            .after(Duration::from_secs_f64(days))
            .date()
            .to_string()
    };
    assert_eq!(day(0.9), "28 February");
    assert_eq!(day(1.1), "1 March");
    assert_eq!(day(365.5), "28 February");
}

#[test]
fn every_date_can_be_read_and_shown() {
    let settings = settings();
    let mut start = 1_830_297_600.0; // 2028-01-01, in a leap year.
    for (month, days) in [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
        .into_iter()
        .enumerate()
    {
        for day in 1..=days {
            let date: Date = format!("{:02}-{day:02}", month + 1).parse().unwrap();
            assert_eq!(Date::at(start + 0.6 * DAY), date);
            assert_eq!(settings.test_clock(date, None, None).date(), date);
            assert!(date.to_string().starts_with(&format!("{day} ")));
            start += DAY;
        }
        if month == 1 {
            assert_eq!(Date::at(start).to_string(), "28 February");
            start += DAY;
        }
    }
    for wrong in [
        "",
        "6",
        "02-29",
        "13-01",
        "00-01",
        "06-00",
        "06-31",
        "2026-06-21",
        "a-b",
    ] {
        assert!(wrong.parse::<Date>().is_err(), "{wrong}");
    }
}

#[test]
fn lengths_need_a_unit_and_must_make_sense() {
    assert_eq!(parse_length("20s"), Ok(20.0));
    assert_eq!(parse_length("10m"), Ok(600.0));
    assert_eq!(parse_length("2h"), Ok(7200.0));
    assert_eq!(parse_length("365d"), Ok(365.0 * DAY));
    for wrong in [
        "", "20", "s", "-5s", "1.5h", "0s", "4s", "400d", "20 s", "nans",
    ] {
        assert!(parse_length(wrong).is_err(), "{wrong}");
    }
}

#[test]
fn clocks_and_settings_with_bad_numbers_are_refused() {
    let good = settings().real_clock(MIDSUMMER_2026);
    assert!(good.check().is_ok());
    let invalid = |change: fn(&mut Clock)| {
        let mut clock = good;
        change(&mut clock);
        assert!(clock.check().is_err(), "{clock:?}");
    };
    invalid(|clock| clock.season = 1.0);
    invalid(|clock| clock.season = f64::NAN);
    invalid(|clock| clock.time = -0.1);
    invalid(|clock| clock.day_length = 0.0);
    invalid(|clock| clock.day_length = f64::NAN);
    invalid(|clock| clock.year_length = 2.0 * REAL_YEAR);
    invalid(|clock| clock.latitude = 90.0);

    for wrong in [
        "",
        "latitude = 91\nday_length = 7200",
        "latitude = 54\nday_length = 0",
    ] {
        assert!(Settings::parse(wrong).is_err(), "{wrong}");
    }
}

/// Goes on to the next moment, and also returns how many hours that took.
fn go_on(clock: Clock) -> (Moment, f64, Clock) {
    let (moment, part) = clock.next_moment();
    (moment, part * 24.0, clock.later_in_day(part))
}

#[test]
fn the_moments_of_a_day_follow_the_sun_of_the_date() {
    use Moment::*;
    for (date, sunrise, sunset) in [(MIDSUMMER_2026, 3.45, 20.55), (MIDWINTER_2026, 8.3, 15.7)] {
        let mut now = clock(date, 1.0);
        let expected = [
            (Sunrise, sunrise),
            (Midday, 12.0),
            (Sunset, sunset),
            (Midnight, 0.0),
        ];
        for (moment, hour) in expected {
            let (reached, _, clock) = go_on(now);
            assert_eq!(reached, moment);
            assert_near(clock.time * 24.0, hour, 0.1);
            now = clock;
        }
        assert_eq!(go_on(now).0, Sunrise);
    }
}

#[test]
fn every_date_has_four_moments_in_order() {
    use Moment::*;
    for day in 0..365 {
        let start = clock(YEAR_2026 + f64::from(day) * DAY, 0.0);
        let mut now = start;
        let mut hours = 0.0;
        for expected in [Sunrise, Midday, Sunset, Midnight] {
            let (moment, passed, clock) = go_on(now);
            assert_eq!(moment, expected, "on day {day}");
            // Never back, and never a step too small to see.
            assert!(passed > 3.0, "{passed} h to {moment} on day {day}");
            assert!(clock.check().is_ok());
            assert_eq!(clock.season, start.season);
            hours += passed;
            now = clock;
        }
        assert_near(hours, 24.0, 1e-6);
    }
}

#[test]
fn a_moment_that_is_almost_there_counts_as_reached() {
    let minutes = |minutes: f64| clock(MIDSUMMER_2026, 12.0 + minutes / 60.0).next_moment().0;
    assert_eq!(minutes(-2.0), Moment::Midday);
    for reached in [-0.5, -1e-9, 0.0, 1e-9, 2.0] {
        assert_eq!(
            minutes(reached),
            Moment::Sunset,
            "{reached} minutes from midday"
        );
    }
}
