//! Someone else changes a block right where a player walks, over a line with a delay.
//!
//! Nothing here waits: each turn of the loop is a millisecond for the player, the line and the
//! server, which is only what the real one does with inputs and changed blocks.

use std::collections::HashMap;

use game_core::building::{self, BlockRules};
use game_core::catalog::{AIR, Catalog, ItemNumbers};

use super::*;
use crate::world::World;
use crate::world::tests::{BUILDING, ITEMS, RECIPES};

/// Milliseconds between two steps of the server. Positions go out in every other one.
const STEP: u64 = TICK.as_millis() as u64;
/// How long each play goes on after the change, in milliseconds.
const AFTER: u64 = 1000;
const GROUND: u32 = 10;

const WALK: Input = Input {
    jump: false,
    yaw: 0.0,
    ..FORWARD
};
const STAND: Input = Input {
    forward: 0.0,
    ..WALK
};
const HOP: Input = Input {
    jump: true,
    ..STAND
};

/// The blocks that differ from flat land.
type Blocks = HashMap<BlockPos, u16>;

struct Case {
    name: &'static str,
    input: Input,
    /// Where the block is, from the feet that the player has on the server at the change.
    at: [i32; 3],
    /// What is there before and after it, or nothing.
    before: Option<&'static str>,
    after: Option<&'static str>,
}

const CASES: [Case; 7] = [
    Case {
        name: "a hole under someone who stands",
        input: STAND,
        at: [0, -1, 0],
        before: Some("rock"),
        after: None,
    },
    Case {
        name: "a hole under someone who walks",
        input: WALK,
        at: [0, -1, 0],
        before: Some("rock"),
        after: None,
    },
    Case {
        name: "a wall at the feet",
        input: WALK,
        at: [0, 0, -1],
        before: None,
        after: Some("rock"),
    },
    Case {
        name: "a wall that goes away",
        input: WALK,
        at: [0, 0, -1],
        before: Some("rock"),
        after: None,
    },
    Case {
        name: "a slope",
        input: WALK,
        at: [0, 0, -1],
        before: None,
        after: Some("roof_tile"),
    },
    Case {
        name: "a ceiling that goes away",
        input: HOP,
        at: [0, 2, 0],
        before: Some("rock"),
        after: None,
    },
    Case {
        name: "a wall beside the way",
        input: WALK,
        at: [2, 0, -1],
        before: None,
        after: Some("rock"),
    },
];

/// Passes things on in order, each after a delay in milliseconds.
struct Line<T> {
    delay: u64,
    waiting: VecDeque<(u64, T)>,
}

impl<T> Line<T> {
    fn new(delay: u64) -> Self {
        Self {
            delay,
            waiting: VecDeque::new(),
        }
    }

    fn send(&mut self, now: u64, what: T) {
        self.waiting.push_back((now + self.delay, what));
    }

    fn receive(&mut self, now: u64) -> Option<T> {
        let next = self.waiting.pop_front_if(|(due, _)| *due <= now);
        next.map(|(_, what)| what)
    }
}

enum Told {
    Changed(BlockPos, u16),
    Position(u64, Player),
}

struct Play {
    start: Player,
    input: Input,
    /// From the player to the server, and the same back, in milliseconds.
    delay: u64,
    /// How much later than the server the player starts, in milliseconds.
    phase: u64,
    /// When the block changes, in milliseconds.
    change_at: u64,
}

/// What the player notices.
#[derive(Debug)]
struct Seen {
    /// Where they are on the server at the change.
    at_change: Player,
    /// The size of each correction in blocks, and how many milliseconds after the change it came.
    corrections: Vec<(f64, u64)>,
    /// The furthest that the view went at the moment of a correction, in blocks.
    jump: f64,
    /// The furthest that it went in 16 milliseconds, about a frame.
    frame: f64,
}

struct Rules {
    world: World,
    building: BlockRules,
}

impl Rules {
    fn new() -> Self {
        let catalog = Catalog::parse(ITEMS, RECIPES).unwrap();
        let mut numbers = ItemNumbers::default();
        numbers.extend(&catalog).unwrap();
        let entries = (numbers.entries()).map(|(number, id)| (number, id.to_owned()));
        let world = World::parse(ITEMS, RECIPES, MOVEMENT, entries).unwrap();
        let building = building::Settings::parse(BUILDING).unwrap();
        let building = BlockRules::new(building, &world.catalog, &world.numbers);
        Self { world, building }
    }

    fn number(&self, item: Option<&str>) -> u16 {
        item.map_or(AIR, |item| self.world.numbers.number(item).unwrap())
    }

    fn block(&self, blocks: &Blocks, pos: BlockPos) -> u16 {
        let flat = (pos.y() < GROUND).then_some("rock");
        (blocks.get(&pos).copied()).unwrap_or_else(|| self.number(flat))
    }

    fn step(&self, player: Player, input: Input, blocks: &Blocks) -> Player {
        let space = |pos| self.space(blocks, pos);
        movement::step(&self.world.movement, player, input, space)
    }

    fn space(&self, blocks: &Blocks, pos: BlockPos) -> Space {
        (self.world.spaces).space(pos, |pos| Some(self.block(blocks, pos)))
    }

    /// Whether the server lets someone change the block while a player is there.
    fn allow(&self, player: Player, blocks: &Blocks, (pos, block): (BlockPos, u16)) -> bool {
        let block_at = |pos| Some(self.block(blocks, pos));
        let at = player.position;
        block == AIR
            || (self.building).can_place(&self.world.movement, block, pos, at, &[at], block_at)
    }

    fn play(&self, play: &Play, blocks: &Blocks, change: Option<(BlockPos, u16)>) -> Seen {
        let zero = Instant::now();
        let at = |now| zero + Duration::from_millis(now);
        let settings = &self.world.movement;
        let mut prediction = Prediction::new(play.start, at(play.phase));
        let mut clock = Clock::new(at(play.phase));
        let mut known = blocks.clone();
        let mut view = play.start.position.into();

        let (mut body, mut last_input) = (play.start, 0);
        let mut real = blocks.clone();
        let (mut up, mut down) = (Line::new(play.delay), Line::new(play.delay));
        let mut seen = Seen {
            at_change: body,
            corrections: Vec::new(),
            jump: 0.0,
            frame: 0.0,
        };
        for now in play.phase..play.change_at + AFTER {
            if now == play.change_at {
                seen.at_change = body;
                if let Some((pos, block)) = change {
                    real.insert(pos, block);
                    down.send(now, Told::Changed(pos, block));
                }
            }
            if now.is_multiple_of(STEP) {
                while let Some((number, input)) = up.receive(now) {
                    (body, last_input) = (self.step(body, input, &real), number);
                }
            }
            if now.is_multiple_of(2 * STEP) {
                down.send(now, Told::Position(last_input, body));
            }

            while let Some(told) = down.receive(now) {
                match told {
                    Told::Changed(pos, block) => {
                        known.insert(pos, block);
                    }
                    Told::Position(last_input, body) => {
                        let before = prediction.view(&clock, at(now));
                        let space = |pos| self.space(&known, pos);
                        let size = prediction.correct(settings, last_input, body, space, at(now));
                        if size > 0.0 {
                            let late = now.saturating_sub(play.change_at);
                            seen.corrections.push((size, late));
                        }
                        let after = prediction.view(&clock, at(now));
                        seen.jump = seen.jump.max(after.distance(before));
                    }
                }
            }
            for _ in 0..clock.take_due(at(now)) {
                let number = prediction.tick(settings, play.input, |pos| self.space(&known, pos));
                up.send(now, (number, play.input));
            }
            if now.is_multiple_of(16) {
                let next = prediction.view(&clock, at(now));
                seen.frame = seen.frame.max(next.distance(view));
                view = next;
            }
        }
        seen
    }
}

#[test]
fn a_block_that_changes_right_there_moves_the_player_once_and_smoothly() {
    let rules = Rules::new();
    // The added round trip, and the most that anyone may be moved, in blocks.
    for (delay, limit) in [(50, 1.4), (150, 2.2)] {
        for case in &CASES {
            let mut sizes = Vec::new();
            let mut frame = 0.0_f64;
            // The change comes with the next positions or a step before them, and the player is
            // anywhere in a block and in a step.
            for index in 0..100_u64 {
                let start = Player {
                    position: [100.5, GROUND.into(), 100.0 + (index % 10) as f64 / 10.0],
                    ..START
                };
                let play = Play {
                    start,
                    input: case.input,
                    delay,
                    phase: index * 7 % STEP,
                    change_at: 1000 + index / 10 % 2 * STEP,
                };
                let name = case.name;

                // Without the change, both sides always agree.
                let quiet = rules.play(&play, &Blocks::new(), None);
                assert_eq!(quiet.corrections, [], "{name}");

                let [x, _, z] = quiet.at_change.position.map(|value| value.floor() as i32);
                let [right, up, back] = case.at;
                let pos = BlockPos::new(x + right, GROUND as i32 + up, z + back).unwrap();
                let blocks = Blocks::from([(pos, rules.number(case.before))]);
                let before = rules.play(&play, &blocks, None);
                assert_eq!(before.corrections, [], "{name}");

                let change = (pos, rules.number(case.after));
                if !rules.allow(before.at_change, &blocks, change) {
                    continue;
                }
                let seen = rules.play(&play, &blocks, Some(change));
                // Never a jump, and only once: from then on both sides agree again.
                assert!(seen.jump < 1e-9, "{name}: {}", seen.jump);
                assert!(seen.corrections.len() <= 1, "{name}: {seen:?}");
                for &(_, late) in &seen.corrections {
                    assert!(late <= delay + STEP, "{name}: {seen:?}");
                }
                sizes.extend(seen.corrections.iter().map(|(size, _)| *size));
                frame = frame.max(seen.frame);
            }

            let largest = sizes.iter().copied().fold(0.0, f64::max);
            println!(
                "{} ms, {}: {} of 100 moved, by up to {largest:.2}, {frame:.2} in a frame",
                2 * delay,
                case.name,
                sizes.len(),
            );
            assert!(largest < limit, "{}: {largest}", case.name);
            // Far less than the whole way at once.
            assert!(frame < 0.45, "{}: {frame}", case.name);
            assert_eq!(largest > 0.1, case.at[0] == 0, "{}: {largest}", case.name);
        }
    }
}
