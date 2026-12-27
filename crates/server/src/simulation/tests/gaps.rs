//! Players in the air whose inputs come late or not at all.

use game_core::movement::{self, Input as Move};
use game_core::position::BlockPos;
use game_proto::Input;

use super::game::*;
use crate::simulation::{MAX_ALLOWANCE, MAX_BEHIND};

/// Above all hills.
const FLOOR: u32 = 110;
const START: movement::Player = movement::Player {
    position: [0.0; 3],
    velocity: [0.0; 3],
    on_ground: true,
};
const HOP: Input = Input {
    right: 0.0,
    forward: 0.0,
    ..NORTH_EAST
};

const WALK: Input = Input {
    jump: false,
    ..NORTH_EAST
};

const STAND: Input = Input { jump: false, ..HOP };
/// More steps than any fall here takes.
const LONG: usize = 60;

/// How far the ground is below the start, by how far north it is.
type Profile = fn(i32) -> i32;
const FLAT: Profile = |_| 0;
const PROFILES: [(&str, Profile); 3] = [
    ("flat", FLAT),
    ("an edge", |north| if north < 2 { 0 } else { 5 }),
    ("stairs", |north| (north / 2).clamp(0, 5)),
];

struct Field {
    game: Game,
    client: Client,
    start: movement::Player,
}

impl Field {
    /// Wide ground, with the player in its corner.
    fn new(depth: Profile) -> Self {
        let mut game = Game::start();
        let mut client = game.join("Ann");
        game.load(&mut client);
        let corner = ground(&game);
        let stone = game.number("stone");
        for (east, north) in (-2..45).flat_map(|east| (-2..45).map(move |north| (east, north))) {
            let [x, z] = [corner.x() as i32 + east, corner.z() as i32 - north];
            let pos = BlockPos::new(x, FLOOR as i32 - 1 - depth(north), z).unwrap();
            assert!(game.simulation.world.set_block(pos, stone));
        }
        let [x, z] = [corner.x(), corner.z()].map(|value| f64::from(value) + 0.5);
        let position = [x, f64::from(FLOOR), z];
        let start = movement::Player { position, ..START };
        Self {
            game,
            client,
            start,
        }
    }

    /// Puts the player back to the start, with this many steps saved up.
    fn restart(&mut self, allowance: u32) {
        let start = self.start;
        let player = self.game.player(&self.client);
        player.waiting.clear();
        (player.body, player.allowance, player.behind) = (start, allowance, 0);
    }

    /// Runs a step in which this many inputs arrive.
    fn step(&mut self, input: Input, count: u32) -> movement::Player {
        (0..count).for_each(|_| self.client.send(input));
        self.game.simulation.step();
        self.client.read();
        let player = self.game.player(&self.client);
        assert!(player.allowance <= MAX_ALLOWANCE);
        player.body
    }

    /// Jumps, and returns how many steps it takes to land. `count` says how many inputs arrive in
    /// each step after the first.
    fn jump(&mut self, count: impl Fn(usize) -> u32) -> usize {
        self.step(HOP, 1);
        let landed = (1..LONG).find(|&step| self.step(HOP, count(step)).on_ground);
        1 + landed.expect("the player lands")
    }

    /// Runs steps until the player has landed. Returns how many it took, and where that is.
    fn come_to_rest(&mut self, input: Input, count: u32) -> (usize, [f64; 3]) {
        let mut position = self.game.player(&self.client).body.position;
        let mut last_move = 0;
        for step in 1..=LONG {
            let next = self.step(input, count).position;
            if next != position {
                (position, last_move) = (next, step);
            }
        }
        (last_move, position)
    }

    /// Starts again, and sends some inputs in time.
    fn go(&mut self, input: Input, steps: usize) {
        self.restart(MAX_ALLOWANCE);
        (0..steps).for_each(|_| _ = self.step(input, 1));
    }

    /// Where the player is before and after each step if every input comes in time.
    fn in_time(&mut self, input: Input, steps: usize) -> Vec<movement::Player> {
        self.restart(MAX_ALLOWANCE);
        let mut bodies = vec![self.start];
        bodies.extend((0..steps).map(|_| self.step(input, 1)));
        bodies
    }

    fn way(&self, body: movement::Player) -> f64 {
        let [x, _, z] = self.start.position;
        (body.position[0] - x).hypot(body.position[2] - z)
    }
}

/// How many steps a jump of someone who sends in time lasts, until they stand again.
fn jump_time(in_time: &[movement::Player]) -> usize {
    1 + (in_time[1..].iter().position(|body| body.on_ground)).unwrap()
}

#[test]
fn a_gap_of_a_quarter_second_changes_nothing() {
    for (name, depth) in PROFILES {
        let mut field = Field::new(depth);
        for input in [WALK, NORTH_EAST] {
            let in_time = field.in_time(input, 50);
            for allowance in [0, 1, MAX_BEHIND, MAX_ALLOWANCE] {
                for (gap, before) in
                    (1..=MAX_BEHIND).flat_map(|gap| (0..35).map(move |before| (gap, before)))
                {
                    field.restart(allowance);
                    (0..before).for_each(|_| _ = field.step(input, 1));
                    // Twice, because the first one uses up what was saved.
                    for round in 1..=2 {
                        (0..gap).for_each(|_| _ = field.step(input, 0));
                        let body = field.step(input, gap + 1);
                        let sent = before + round * (gap as usize + 1);
                        assert_eq!(body, in_time[sent], "{name}: {allowance} {gap} {before}");
                    }
                }
            }
        }
    }
}

#[test]
fn someone_silent_falls_a_quarter_second_later_from_everywhere() {
    for (name, depth) in PROFILES {
        let mut field = Field::new(depth);
        let mut longest = 0;
        for input in [WALK, NORTH_EAST] {
            for before in 1..35 {
                field.go(input, before);
                let (in_time, place) = field.come_to_rest(STAND, 1);
                for allowance in 0..=MAX_ALLOWANCE {
                    field.go(input, before);
                    field.game.player(&field.client).allowance = allowance;
                    let (silent, silent_place) = field.come_to_rest(STAND, 0);
                    assert_eq!(silent_place, place, "{name}: {before} {allowance}");
                    longest = longest.max(silent - in_time);
                }
            }
        }
        assert_eq!(longest, MAX_BEHIND as usize, "{name}");
    }
}

#[test]
fn someone_who_joins_in_the_air_waits_no_longer() {
    let mut field = Field::new(FLAT);
    let join = |field: &mut Field| {
        field.start.position[1] = f64::from(FLOOR) + 5.0;
        field.restart(MAX_ALLOWANCE);
        // This runs the first step.
        field.client = field.game.join("Ann");
        let body = field.game.player(&field.client).body;
        assert_eq!(body.position, field.start.position);
    };
    join(&mut field);
    let falling: Vec<_> = (0..=MAX_BEHIND).map(|_| field.step(STAND, 1)).collect();
    join(&mut field);
    (1..MAX_BEHIND).for_each(|_| _ = field.step(STAND, 0));
    assert_eq!(
        Some(&field.step(STAND, MAX_BEHIND)),
        falling.get(MAX_BEHIND as usize - 1)
    );

    join(&mut field);
    for _ in 1..MAX_BEHIND {
        assert_eq!(field.step(STAND, 0).position, field.start.position);
    }
    assert!(field.step(STAND, 0).position[1] < field.start.position[1]);
}

#[test]
fn sending_nothing_again_and_again_gives_no_new_time_in_the_air() {
    let mut field = Field::new(FLAT);
    let jump = jump_time(&field.in_time(HOP, LONG));
    let wait = MAX_BEHIND as usize;
    for allowance in 0..=MAX_ALLOWANCE {
        // Nothing at all after the jump, and then a gap after each input in the air.
        for every in [LONG, wait + 1, 2, 3] {
            field.restart(allowance);
            let steps = field.jump(|step| u32::from(step % every == 0));
            assert!(steps <= jump + wait, "{allowance} {every}: {steps}");
        }

        // The same in many jumps, each as soon as they land. Only that step makes up for one.
        field.restart(allowance);
        let jumps = 10;
        let steps: usize = (0..jumps)
            .map(|_| field.jump(|step| u32::from(step > wait)))
            .sum();
        let most = jumps * (jump + 1) + wait;
        assert!(steps <= most, "{allowance}: {steps} of {most}");
    }
}

#[test]
fn a_long_silent_fall_takes_no_wait_from_the_next_jump() {
    let mut field = Field::new(FLAT);
    field.start.position[1] += 5.0;
    field.start.on_ground = false;
    field.restart(MAX_ALLOWANCE);
    field.come_to_rest(STAND, 0);
    // Each step on the ground makes up for one of the wait.
    (0..MAX_BEHIND).for_each(|_| _ = field.step(STAND, 1));

    let jumping = field.step(HOP, 1);
    assert!(!jumping.on_ground);
    for _ in 0..MAX_BEHIND {
        assert_eq!(field.step(STAND, 0), jumping);
    }
    assert_ne!(field.step(STAND, 0), jumping);
}

/// There, the body still counts as on the ground, where a step makes up for a wait.
#[test]
fn an_input_at_an_edge_gives_no_new_time() {
    let mut field = Field::new(PROFILES[1].1);
    for before in 1..35 {
        field.go(WALK, before);
        let (in_time, _) = field.come_to_rest(STAND, 1);
        for first in 1..=MAX_BEHIND {
            field.go(WALK, before);
            (0..first).for_each(|_| _ = field.step(STAND, 0));
            field.step(STAND, 1);
            let (rest, _) = field.come_to_rest(STAND, 0);
            let steps = if rest == 0 {
                0
            } else {
                first as usize + 1 + rest
            };
            assert!(steps <= in_time + MAX_BEHIND as usize, "{before} {first}");
        }
    }
}

#[test]
fn random_gaps_and_bursts_gain_no_height_distance_or_speed() {
    const STEPS: usize = 100;
    let mut field = Field::new(FLAT);
    let mut random = 1_u32;
    let mut below = |limit: u32| {
        random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (random >> 16) % limit
    };
    let saved = MAX_ALLOWANCE as usize;
    let in_time = field.in_time(NORTH_EAST, STEPS + saved);
    let jump = jump_time(&in_time);
    let top = (in_time.iter().map(|body| body.position[1])).fold(0.0, f64::max);
    for run in 0..300 {
        field.restart(below(MAX_ALLOWANCE + 1));
        // How often something is sent, and how much at once.
        let (rarity, burst) = (1 + below(9), 1 + below(12));
        let (mut body, mut in_air) = (field.start, 0);
        for step in 1..=STEPS {
            let mut count = if below(rarity) == 0 {
                1 + below(burst)
            } else {
                0
            };
            // Only one jump at a time, so that no landing is missed within a burst.
            if body.on_ground && count > 0 {
                field.client.send(NORTH_EAST);
                count -= 1;
            }
            body = field.step(WALK, count);
            assert!(body.position[1] <= top, "{run}: {body:?}");
            // Saved steps let everyone be this much further on, and no more.
            let furthest = field.way(in_time[step + saved]);
            assert!(field.way(body) <= furthest + 1e-9, "{run}: {body:?}");
            in_air = if body.on_ground { 0 } else { in_air + 1 };
            assert!(in_air < jump + MAX_BEHIND as usize, "{run}: {in_air}");
        }
    }
}

#[test]
fn a_player_on_a_ladder_sinks_as_soon_as_no_step_can_be_saved() {
    let mut field = Field::new(FLAT);
    let ladder = field.game.number("ladder");
    let [x, y, z] = field.start.position.map(|value| value as i32);
    for up in 0..4 {
        let pos = BlockPos::new(x, y + up, z).unwrap();
        assert!(field.game.simulation.world.set_block(pos, ladder));
    }
    field.start.position[1] += 2.0;
    field.start.on_ground = false;
    field.restart(MAX_ALLOWANCE);
    let start = field.start;
    let sunk = field.step(HOP, 0);
    let game = &field.game.simulation;
    let space = |pos| game.spaces.space(pos, |pos| game.world.block(pos));
    let look = Move {
        yaw: 0.0,
        ..Move::default()
    };
    assert!(sunk.position[1] < start.position[1]);
    assert_eq!(sunk, movement::step(&game.movement, start, look, space));
}
