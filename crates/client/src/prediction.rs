//! The player's own movement. It runs ahead of the server with the same rules, and is
//! corrected when the server's result differs.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use game_core::TICKS_PER_SECOND;
use game_core::movement::{self, Input, Player, Settings, Space};
use game_core::position::BlockPos;
use glam::DVec3;

/// Time between inputs.
pub const TICK: Duration = Duration::from_millis(1000 / TICKS_PER_SECOND as u64);
/// Most ticks to run at once after a pause. The server allows no more either.
const MAX_CATCH_UP: u32 = 10;

/// How long the view takes to move to a corrected position.
const BLEND_TIME: Duration = Duration::from_millis(100);
/// The view jumps when a correction is larger than this, in blocks.
const MAX_BLEND_DISTANCE: f64 = 4.0;
/// Most inputs to keep, so that a server that never handles any does not slow down the
/// game. Far more than a connection that works needs.
const MAX_PENDING: usize = 10 * TICKS_PER_SECOND as usize;

/// Says when ticks are due.
pub struct Clock {
    next: Instant,
}

impl Clock {
    pub fn new(now: Instant) -> Self {
        Self { next: now + TICK }
    }

    /// When the next tick is due.
    pub fn next(&self) -> Instant {
        self.next
    }

    /// How many ticks to run now. After a long pause, some are skipped.
    pub fn take_due(&mut self, now: Instant) -> u32 {
        let Some(late) = now.checked_duration_since(self.next) else {
            return 0;
        };
        let due = (late.as_nanos() / TICK.as_nanos()) as u32 + 1;
        self.next += TICK * due;
        due.min(MAX_CATCH_UP)
    }

    /// How much of the time from the last tick to the next has passed, from 0 to 1.
    pub fn progress(&self, now: Instant) -> f64 {
        let left = self.next.saturating_duration_since(now);
        1.0 - left.div_duration_f64(TICK).min(1.0)
    }
}

/// The player's own state, ahead of the server.
pub struct Prediction {
    /// After the last tick.
    body: Player,
    /// Where the last tick started. The view moves from here to `body`.
    previous: DVec3,
    /// Inputs that the server has not handled yet, with their numbers, oldest first.
    pending: VecDeque<(u64, Input)>,
    last_number: u64,
    /// How far the view was from the right place at the last correction, and when that was.
    offset: (DVec3, Instant),
}

impl Prediction {
    pub fn new(spawn: Player, now: Instant) -> Self {
        Self {
            body: spawn,
            previous: spawn.position.into(),
            pending: VecDeque::new(),
            last_number: 0,
            offset: (DVec3::ZERO, now),
        }
    }

    pub fn body(&self) -> &Player {
        &self.body
    }

    /// The number of the last input, or 0 before the first.
    pub fn last_number(&self) -> u64 {
        self.last_number
    }

    /// Moves by one tick. Returns the number of the input, to send it to the server.
    pub fn tick(
        &mut self,
        settings: &Settings,
        input: Input,
        space: impl Fn(BlockPos) -> Space,
    ) -> u64 {
        self.last_number += 1;
        self.pending.push_back((self.last_number, input));
        if self.pending.len() > MAX_PENDING {
            self.pending.pop_front();
        }
        self.previous = self.body.position.into();
        self.body = run(settings, self.body, input, space);
        self.last_number
    }

    /// Lets a tick pass without moving.
    pub fn rest(&mut self) {
        self.previous = self.body.position.into();
    }

    /// Puts the player where the server did, without moving the view there slowly. The
    /// server is done with all inputs so far, so the next correction drops them.
    pub fn place(&mut self, body: Player, now: Instant) {
        self.body = body;
        self.previous = body.position.into();
        self.offset = (DVec3::ZERO, now);
    }

    /// Continues from the server's state after input number `last_input`. Returns how far
    /// off the prediction was, in blocks.
    pub fn correct(
        &mut self,
        settings: &Settings,
        last_input: u64,
        body: Player,
        space: impl Fn(BlockPos) -> Space,
        now: Instant,
    ) -> f64 {
        while (self.pending.front()).is_some_and(|(number, _)| *number <= last_input) {
            self.pending.pop_front();
        }
        let corrected = (self.pending.iter())
            .fold(body, |body, (_, input)| run(settings, body, *input, &space));

        let change = DVec3::from(corrected.position) - DVec3::from(self.body.position);
        self.body = corrected;
        if change != DVec3::ZERO {
            // Move the whole path, and let the view start from where it is.
            self.previous += change;
            let offset = self.offset_at(now) - change;
            let blend = offset.length() <= MAX_BLEND_DISTANCE;
            self.offset = (if blend { offset } else { DVec3::ZERO }, now);
        }
        change.length()
    }

    /// Where to draw the player's feet.
    pub fn view(&self, clock: &Clock, now: Instant) -> DVec3 {
        let path = (self.previous).lerp(self.body.position.into(), clock.progress(now));
        path + self.offset_at(now)
    }

    fn offset_at(&self, now: Instant) -> DVec3 {
        let (offset, since) = self.offset;
        let age = now.saturating_duration_since(since);
        offset * (1.0 - age.div_duration_f64(BLEND_TIME)).max(0.0)
    }
}

/// Exactly what the server does with an input.
fn run(
    settings: &Settings,
    body: Player,
    input: Input,
    space: impl Fn(BlockPos) -> Space,
) -> Player {
    movement::step(settings, body, input.limited(), space)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::tests::MOVEMENT;

    impl Prediction {
        /// How many inputs the server has not handled yet, as far as is known here.
        pub fn waiting(&self) -> usize {
            self.pending.len()
        }

        /// Makes the prediction wrong.
        pub fn misplace(&mut self, change: DVec3) {
            self.body.position = (DVec3::from(self.body.position) + change).into();
        }
    }

    const START: Player = Player {
        position: [100.5, 10.0, 100.5],
        velocity: [0.0; 3],
        on_ground: true,
    };
    const FORWARD: Input = Input {
        right: 0.0,
        forward: 1.0,
        jump: true,
        yaw: 0.3,
        pitch: 0.0,
    };

    /// Flat ground with a wall.
    fn space(pos: BlockPos) -> Space {
        if pos.y() < 10 || pos.z() == 97 {
            Space::Solid
        } else {
            Space::Free
        }
    }

    struct Test {
        settings: Settings,
        prediction: Prediction,
        clock: Clock,
        now: Instant,
    }

    impl Test {
        fn new() -> Self {
            let now = Instant::now();
            Self {
                settings: Settings::parse(MOVEMENT).unwrap(),
                prediction: Prediction::new(START, now),
                clock: Clock::new(now),
                now,
            }
        }

        fn tick(&mut self, input: Input) {
            self.now += TICK;
            assert_eq!(self.clock.take_due(self.now), 1);
            self.prediction.tick(&self.settings, input, space);
        }

        fn correct(&mut self, last_input: u64, body: Player) -> f64 {
            (self.prediction).correct(&self.settings, last_input, body, space, self.now)
        }

        fn view(&self) -> DVec3 {
            self.prediction.view(&self.clock, self.now)
        }

        /// The server's state after `count` times the same input.
        fn server(&self, start: Player, count: usize) -> Player {
            (0..count).fold(start, |body, _| {
                movement::step(&self.settings, body, FORWARD.limited(), space)
            })
        }
    }

    #[test]
    fn the_server_agreeing_changes_nothing() {
        let mut test = Test::new();
        for number in 1..=40_u64 {
            test.tick(FORWARD);
            // The server is always four inputs behind.
            let handled = number.saturating_sub(4);
            let body = test.server(START, handled as usize);
            assert_eq!(test.correct(handled, body), 0.0);
        }
        assert_eq!(*test.prediction.body(), test.server(START, 40));
        assert_ne!(test.prediction.body().position, START.position);
    }

    #[test]
    fn a_wrong_prediction_is_blended_away_in_a_tenth_of_a_second() {
        let mut test = Test::new();
        (0..6).for_each(|_| test.tick(FORWARD));
        test.now += TICK / 2;
        let before = test.view();

        // The server says that the player was elsewhere after the second input.
        let mut body = test.server(START, 2);
        body.position[0] += 1.0;
        let distance = test.correct(2, body);

        let expected = test.server(body, 4);
        assert_eq!(*test.prediction.body(), expected);
        assert!((distance - 1.0).abs() < 0.01, "{distance}");
        assert!(test.view().distance(before) < 1e-9, "the view jumped");
        test.now += BLEND_TIME / 2;
        let halfway = test.view().x - before.x;
        assert!((0.4..0.6).contains(&halfway), "{halfway}");
        test.now += BLEND_TIME / 2;
        assert_eq!(test.view(), expected.position.into());
        // From here on both agree again.
        assert_eq!(test.correct(6, expected), 0.0);
    }

    #[test]
    fn a_large_correction_jumps() {
        let mut test = Test::new();
        test.tick(FORWARD);
        let mut body = START;
        body.position[0] += 5.0;

        test.correct(1, body);

        test.now += TICK;
        assert_eq!(test.view(), body.position.into());
    }

    #[test]
    fn a_placed_player_is_there_at_once_and_old_inputs_do_not_count() {
        let mut test = Test::new();
        (0..6).for_each(|_| test.tick(FORWARD));
        // Leaves the view on its way to the right place.
        let mut body = test.server(START, 2);
        body.position[0] += 1.0;
        test.correct(2, body);

        // Near enough that a correction would be blended.
        let there = Player {
            position: [102.0, 11.0, 101.0],
            velocity: [0.0; 3],
            on_ground: false,
        };
        test.prediction.place(there, test.now);

        assert_eq!(test.view(), there.position.into());
        test.now += TICK / 2;
        assert_eq!(test.view(), there.position.into());
        assert_eq!(test.correct(6, there), 0.0);
        test.tick(FORWARD);
        assert_eq!(*test.prediction.body(), test.server(there, 1));
        assert_eq!(test.correct(6, there), 0.0);
    }

    #[test]
    fn the_view_moves_evenly_between_ticks() {
        let mut test = Test::new();
        let walk = Input {
            jump: false,
            ..FORWARD
        };
        test.tick(walk);
        test.tick(walk);

        let from = test.view();
        test.now += TICK / 4;
        let quarter = test.view().distance(from);
        test.now += TICK / 4;
        let half = test.view().distance(from);

        assert!(quarter > 0.05, "{quarter}");
        assert!((half - 2.0 * quarter).abs() < 1e-9);
    }

    #[test]
    fn a_pause_is_caught_up_with_a_limit() {
        let start = Instant::now();
        let mut clock = Clock::new(start);
        assert_eq!(clock.take_due(start), 0);
        assert_eq!(clock.take_due(start + TICK * 3), 3);
        assert_eq!(clock.take_due(start + TICK * 3), 0);
        assert_eq!(clock.take_due(start + TICK * 1000), MAX_CATCH_UP);
        assert_eq!(clock.take_due(start + TICK * 1001), 1);
    }
}
