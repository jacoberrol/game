//! What there is to hear in the game: turns changed blocks and movement into sounds. It plays
//! nothing itself.

use game_core::TICKS_PER_SECOND;
use game_core::block::BlockState;
use game_core::catalog::{AIR, Catalog, ItemNumbers, Material};
use game_core::inventory::Inventory;
use game_core::movement::Player;
use game_core::position::BlockPos;
use game_draw::step_length;
use glam::{DVec3, Vec3};

use crate::sound::Sound;

/// Inputs from one hit to the next while digging, a quarter of a second.
const HIT_EVERY: u64 = TICKS_PER_SECOND as u64 / 4;

/// Falling slower than this makes no sound, in blocks per second.
const SILENT_LANDING: f64 = 3.0;
/// Up to here, someone who lands only makes a step. A jump on level ground ends slower than this,
/// and so does a drop of one block.
const SOFT_LANDING: f64 = 9.0;
/// From here on, a landing is as loud as it gets. After a fall of about 12 blocks.
const HARD_LANDING: f64 = 26.0;
/// How loud the softest landing is compared with the loudest.
const SOFTEST: f32 = 0.15;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Noise {
    pub sound: Sound,
    /// Where it is, or `None` for what the player's own body does.
    pub at: Option<Vec3>,
    /// Compared with the sound as it is made. Above 0 and at most 1.
    pub volume: f32,
}

impl Noise {
    pub fn own(sound: Sound) -> Self {
        Self {
            sound,
            at: None,
            volume: 1.0,
        }
    }

    /// Someone comes down after a fall, with this speed.
    fn landing(speed: f64) -> Self {
        let part = (speed - SOFT_LANDING) / (HARD_LANDING - SOFT_LANDING);
        Self {
            volume: SOFTEST.powf(1.0 - part.clamp(0.0, 1.0) as f32),
            ..Self::own(Sound::Land)
        }
    }

    fn at(sound: Sound, place: Vec3) -> Self {
        Self {
            at: Some(place),
            ..Self::own(sound)
        }
    }
}

/// Collects what there is to hear until it is taken.
pub struct Noises {
    waiting: Vec<Noise>,
    /// How much of the next step the player has made, from 0 to 1.
    step: f32,
}

/// Someone who starts to walk is soon heard.
const FIRST_STEP: f32 = 0.5;

impl Default for Noises {
    fn default() -> Self {
        Self {
            waiting: Vec::new(),
            step: FIRST_STEP,
        }
    }
}

impl Noises {
    pub fn take(&mut self) -> Vec<Noise> {
        std::mem::take(&mut self.waiting)
    }

    /// The server changed a block, whoever did it. `before` is `None` if it was not loaded.
    pub fn block_changed(
        &mut self,
        pos: BlockPos,
        before: Option<u16>,
        after: u16,
        material: impl Fn(Option<u16>) -> Material,
    ) {
        let sound = match before {
            None => return,
            Some(before) if before == after => return,
            Some(_) if after != AIR => Sound::Place(material(Some(after))),
            Some(_) => Sound::Break(material(before)),
        };
        let noise = Noise::at(sound, middle(pos));
        // A door of several blocks opens with one sound.
        let is_turned = before.is_some_and(|it| BlockState::of(it).matches(BlockState::of(after)));
        let is_same_door = |other: &Noise| {
            let beside = |noise: &Noise| noise.at.map(|at| (at.x, at.z));
            other.sound == sound && beside(other) == beside(&noise)
        };
        if !(is_turned && self.waiting.iter().any(is_same_door)) {
            self.waiting.push(noise);
        }
    }

    /// The player carries something else now.
    pub fn carries(&mut self, before: &Inventory, after: &Inventory) {
        if (after.counts()).any(|(item, count)| count > before.count(item)) {
            self.picked_up();
        }
    }

    pub fn picked_up(&mut self) {
        self.waiting.push(Noise::own(Sound::PickUp));
    }

    /// Someone has shorn an animal here.
    pub fn sheared(&mut self, at: Option<Vec3>) {
        let noise = at.map(|at| Noise::at(Sound::Break(WOOL), at));
        self.waiting.extend(noise);
    }

    /// The player digs or shears something here, after `done` inputs in a row that did so too.
    pub fn dug(&mut self, at: Vec3, done: u64, material: Material) {
        if done.is_multiple_of(HIT_EVERY) {
            let sound = Sound::Hit(material);
            self.waiting.push(Noise::at(sound, at));
        }
    }

    /// The player moved for one tick. `material` is that of the ground under someone's feet.
    pub fn moved(
        &mut self,
        before: &Player,
        after: &Player,
        material: impl FnOnce(Vec3) -> Material,
    ) {
        let feet = DVec3::from(after.position);
        if !(before.on_ground && after.on_ground) {
            self.step = FIRST_STEP;
            let speed = -before.velocity[1];
            if after.on_ground && speed > SILENT_LANDING {
                // This was a step, so the next one is a whole step away.
                self.step = 0.0;
                self.waiting.push(if speed > SOFT_LANDING {
                    Noise::landing(speed)
                } else {
                    Noise::own(Sound::Step(material(feet.as_vec3())))
                });
            }
            return;
        }
        let way = (feet - DVec3::from(before.position)).length() as f32;
        if way < 0.001 {
            self.step = FIRST_STEP;
            return;
        }
        self.step += way / step_length(way * TICKS_PER_SECOND as f32);
        if self.step >= 1.0 {
            self.step = self.step.fract();
            let sound = Sound::Step(material(feet.as_vec3()));
            self.waiting.push(Noise::own(sound));
        }
    }

    /// The server put the player somewhere else. A hole is known here later than there, so by then
    /// the player can have landed in it already.
    pub fn corrected(&mut self, before: &Player, after: &Player, gravity: f64, ground: Material) {
        let depth = before.position[1] - after.position[1];
        if after.on_ground && depth > 0.0 {
            let speed = (before.velocity[1].powi(2) + 2.0 * gravity * depth).sqrt();
            let falling = Player {
                velocity: [0.0, -speed, 0.0],
                on_ground: false,
                ..*before
            };
            self.moved(&falling, after, |_| ground);
        }
    }
}

/// What shearing sounds like.
pub const WOOL: Material = Material::Cloth;

/// The middle of a block.
pub fn middle(block: BlockPos) -> Vec3 {
    Vec3::new(block.x() as f32, block.y() as f32, block.z() as f32) + 0.5
}

/// What a block sounds like.
pub fn material(catalog: &Catalog, numbers: &ItemNumbers, block: Option<u16>) -> Material {
    let id = block.and_then(|block| numbers.id(BlockState::of(block).number));
    let item = id.and_then(|id| catalog.item(id));
    item.and_then(|item| item.material).unwrap_or_default()
}

/// The block that someone stands on: the one under the middle of the feet, or at an edge, one
/// under a side.
pub fn ground(feet: Vec3, is_solid: impl Fn(BlockPos) -> bool) -> Option<BlockPos> {
    /// Half of the width of a player, or a little less.
    const SIDE: f32 = 0.29;
    let places = [
        (0.0, 0.0),
        (-SIDE, -SIDE),
        (-SIDE, SIDE),
        (SIDE, -SIDE),
        (SIDE, SIDE),
    ];
    let mut below = places.into_iter().map(|(x, z)| {
        let pos = (feet + Vec3::new(x, -0.05, z)).floor().as_ivec3();
        BlockPos::new(pos.x, pos.y, pos.z)
    });
    below.find_map(|pos| pos.filter(|pos| is_solid(*pos)))
}

#[cfg(test)]
pub mod tests {
    use std::cell::RefCell;
    use std::collections::HashMap;

    use game_core::block::Facing;
    use game_core::catalog::ITEMS;
    use game_core::movement::{self, Input, Settings, Space, Spaces};
    use game_core::worldgen::{self, WorldGenerator};

    use super::*;
    use crate::game::world::tests::MOVEMENT;

    const STONE: Material = Material::Stone;

    fn pos(x: i32, y: i32, z: i32) -> BlockPos {
        BlockPos::new(x, y, z).unwrap()
    }

    #[test]
    fn changed_blocks_break_or_are_placed() {
        // Block 1 is glass, and block 2 is metal.
        let material = |block| match block {
            Some(1) => Material::Glass,
            Some(2) => Material::Metal,
            _ => Material::Earth,
        };
        let heard = |before, after| {
            let mut noises = Noises::default();
            noises.block_changed(pos(3, 4, 5), before, after, material);
            let taken = noises.take();
            assert_eq!(noises.take(), []);
            taken
        };
        let at = Some(Vec3::new(3.5, 4.5, 5.5));
        let sound = Sound::Break(Material::Glass);
        assert_eq!(
            heard(Some(1), AIR),
            [Noise {
                at,
                ..Noise::own(sound)
            }]
        );
        let sound = Sound::Place(Material::Metal);
        assert_eq!(
            heard(Some(AIR), 2),
            [Noise {
                at,
                ..Noise::own(sound)
            }]
        );
        assert_eq!(
            heard(Some(1), 2),
            [Noise {
                at,
                ..Noise::own(sound)
            }]
        );
        // Nothing changed, and land that was not there.
        assert_eq!(heard(Some(2), 2), []);
        assert_eq!(heard(None, 2), []);
        assert_eq!(heard(None, AIR), []);
    }

    #[test]
    fn a_tall_door_turns_with_one_sound() {
        let block = |number, open| {
            let facing = Facing::East;
            BlockState {
                number,
                facing,
                open,
            }
            .value()
        };
        let mut noises = Noises::default();
        for y in 0..3 {
            noises.block_changed(pos(3, y, 5), Some(block(7, false)), block(7, true), |_| {
                STONE
            });
        }
        assert_eq!(noises.take().len(), 1);
        // Two doors, and blocks above each other that are placed.
        for x in 0..2 {
            noises.block_changed(pos(x, 4, 5), Some(block(7, true)), block(7, false), |_| {
                STONE
            });
        }
        for y in 0..2 {
            noises.block_changed(pos(9, y, 5), Some(AIR), block(7, false), |_| STONE);
        }
        assert_eq!(noises.take().len(), 4);
    }

    #[test]
    fn items_and_blocks_without_a_material_sound_like_the_default() {
        let item = |id: &str, more: &str| {
            (
                id.to_owned(),
                format!("name = \"\"\ncategory = \"\"\n{more}"),
            )
        };
        let items = [item("bell", "material = \"metal\""), item("thing", "")];
        let catalog = Catalog::parse(&items).unwrap();
        let ids = ["bell", "thing", "gone"].map(str::to_owned);
        let numbers = ItemNumbers::from_entries((1..).zip(ids)).unwrap();

        let of = |block| material(&catalog, &numbers, block);
        assert_eq!(of(Some(1)), Material::Metal);
        let turned = BlockState {
            number: 1,
            facing: Facing::West,
            open: true,
        };
        assert_eq!(of(Some(turned.value())), Material::Metal);
        // Without a material, not in the catalog, without an ID, and not loaded.
        for block in [Some(2), Some(3), Some(9), None] {
            assert_eq!(of(block), Material::Earth, "{block:?}");
        }
    }

    #[test]
    fn only_more_of_something_is_picked_up() {
        let carry = |items: &[(&str, u32)]| {
            let items = items.iter().map(|(id, count)| (id.to_string(), *count));
            Inventory::with_items(100, items).unwrap()
        };
        let heard = |before: &[(&str, u32)], after: &[(&str, u32)]| {
            let mut noises = Noises::default();
            noises.carries(&carry(before), &carry(after));
            noises.take()
        };
        let picked_up = [Noise::own(Sound::PickUp)];
        assert_eq!(heard(&[], &[("a", 1)]), picked_up);
        assert_eq!(heard(&[("a", 1)], &[("a", 3)]), picked_up);
        // One thing was placed just when another one was picked up.
        assert_eq!(heard(&[("a", 5)], &[("a", 1), ("b", 1)]), picked_up);
        assert_eq!(heard(&[("a", 2)], &[("a", 1)]), []);
        assert_eq!(heard(&[("a", 2)], &[("a", 2)]), []);
        assert_eq!(heard(&[("a", 2)], &[]), []);
    }

    #[test]
    fn digging_hits_at_once_and_then_four_times_a_second() {
        let mut noises = Noises::default();
        let mut hits = Vec::new();
        for done in 0..u64::from(TICKS_PER_SECOND) {
            noises.dug(middle(pos(1, 2, 3)), done, STONE);
            let heard = noises.take();
            if !heard.is_empty() {
                let at = Some(Vec3::new(1.5, 2.5, 3.5));
                let sound = Sound::Hit(STONE);
                assert_eq!(
                    heard,
                    [Noise {
                        at,
                        ..Noise::own(sound)
                    }]
                );
                hits.push(done);
            }
        }
        assert_eq!(hits, [0, 5, 10, 15]);
    }

    /// Someone on flat ground at height 10, with a wall at x = 30. Up to x = 8, the ground can be
    /// higher.
    struct Someone {
        ledge: i32,
        body: Player,
        noises: Noises,
    }

    impl Someone {
        fn standing() -> Self {
            Self::on_ledge(0, 5.0)
        }

        fn on_ledge(ledge: i32, x: f64) -> Self {
            Self {
                ledge,
                body: Player {
                    position: [x, f64::from(10 + ledge), 5.0],
                    velocity: [0.0; 3],
                    on_ground: true,
                },
                noises: Noises::default(),
            }
        }

        fn go(&mut self, input: Input, ticks: u32) -> Vec<Sound> {
            let heard = self.hear(input, ticks);
            heard.iter().map(|noise| noise.sound).collect()
        }

        /// Moves by the real rules. Returns what was heard, all of which has no place.
        fn hear(&mut self, input: Input, ticks: u32) -> Vec<Noise> {
            let settings = Settings::parse(MOVEMENT).unwrap();
            for _ in 0..ticks {
                let space = |pos: BlockPos| {
                    let ground = if pos.x() < 8 { 10 + self.ledge } else { 10 };
                    if (pos.y() as i32) < ground || pos.x() >= 30 {
                        Space::Solid
                    } else {
                        Space::Free
                    }
                };
                let before = self.body;
                self.body = movement::step(&settings, before, input, space);
                self.noises.moved(&before, &self.body, |feet| {
                    assert_eq!(feet, DVec3::from(self.body.position).as_vec3());
                    STONE
                });
            }
            let heard = self.noises.take();
            assert!(heard.iter().all(|noise| noise.at.is_none()));
            heard
        }
    }

    #[test]
    fn who_is_put_into_a_hole_by_the_server_lands_there_too() {
        let gravity = Settings::parse(MOVEMENT).unwrap().gravity();
        let heard = |depth: f64, speed: f64| {
            let before = Player {
                position: [5.0, 10.0, 5.0],
                velocity: [0.0, -speed, 0.0],
                on_ground: speed == 0.0,
            };
            let after = Player {
                position: [5.0, 10.0 - depth, 5.0],
                velocity: [0.0; 3],
                on_ground: true,
            };
            let mut noises = Noises::default();
            noises.corrected(&before, &after, gravity, STONE);
            noises.take()
        };
        let step = [Noise::own(Sound::Step(STONE))];
        assert_eq!(heard(1.0, 0.0), step);
        assert_eq!(heard(0.1, 7.0), step);
        // Up, or down a slope.
        assert_eq!(heard(-1.0, 0.0), []);
        assert_eq!(heard(0.1, 0.0), []);
        // Much like a fall that nobody corrected.
        let mut someone = Someone::standing();
        someone.body.position[1] += 4.0;
        someone.body.on_ground = false;
        let ([fall], [corrected]) = (&someone.hear(STAND, 60)[..], &heard(4.0, 0.0)[..]) else {
            panic!("not one sound each");
        };
        assert_eq!(corrected.sound, fall.sound);
        let more = (corrected.volume - fall.volume).abs();
        assert!(more < 0.1, "{corrected:?} {fall:?}");
    }

    const STAND: Input = Input {
        right: 0.0,
        forward: 0.0,
        jump: false,
        yaw: 0.0,
        pitch: 0.0,
        fly: None,
    };
    const WALK: Input = Input {
        right: 1.0,
        ..STAND
    };
    const JUMP: Input = Input { jump: true, ..WALK };

    #[test]
    fn walking_makes_steps() {
        let mut someone = Someone::standing();
        assert_eq!(someone.go(STAND, 100), []);
        // Soon after starting, and then as often as a figure at this speed puts a foot down.
        assert_eq!(someone.go(WALK, 3), [Sound::Step(STONE)]);
        let steps = someone.go(WALK, 80);
        assert!(steps.iter().all(|sound| *sound == Sound::Step(STONE)));
        assert!((14..=16).contains(&steps.len()), "{}", steps.len());
        // Each time after standing still.
        for _ in 0..3 {
            assert_eq!(someone.go(STAND, 1), []);
            assert_eq!(someone.go(WALK, 3), [Sound::Step(STONE)]);
        }

        // Against the wall, nobody gets anywhere.
        someone.go(WALK, 200);
        assert_eq!(someone.go(WALK, 100), []);
    }

    #[test]
    fn a_jump_is_heard_as_one_step() {
        let mut someone = Someone::standing();
        assert_eq!(someone.go(JUMP, 1), []);
        // No steps in the air.
        let mut heard = Vec::new();
        while !someone.body.on_ground {
            assert_eq!(heard, []);
            heard = someone.go(WALK, 1);
        }
        assert_eq!(heard, [Sound::Step(STONE)]);
        assert_eq!(someone.go(STAND, 50), []);

        // A very small drop, such as after a correction by the server.
        someone.body.position[1] += 0.12;
        someone.body.on_ground = false;
        assert_eq!(someone.go(STAND, 20), []);
        assert!(someone.body.on_ground);
    }

    #[test]
    fn a_ledge_or_a_jump_on_the_way_makes_one_step_at_a_time() {
        // From different places, so that the last step before the edge is at different places too.
        for start in 0..12 {
            for jumps in [false, true] {
                let ledge = if jumps { 0 } else { 1 };
                let mut someone = Someone::on_ledge(ledge, 5.0 + 0.1 * f64::from(start));
                // When something was heard, in ticks.
                let mut heard = Vec::new();
                let mut landed = None;
                for tick in 0..40 {
                    let was_in_air = !someone.body.on_ground;
                    let input = if jumps && tick == 10 { JUMP } else { WALK };
                    for sound in someone.go(input, 1) {
                        assert_eq!(sound, Sound::Step(STONE));
                        heard.push(tick);
                    }
                    if was_in_air && someone.body.on_ground {
                        assert_eq!(landed.replace(tick), None);
                    }
                }
                assert!(heard.contains(&landed.unwrap()), "{landed:?} {heard:?}");
                // A fifth of a second or more between them, as while walking on level ground.
                let gaps = heard.windows(2).map(|pair| pair[1] - pair[0]);
                assert!(gaps.min().unwrap() >= 4, "{landed:?} {heard:?}");
            }
        }
    }

    #[test]
    fn deeper_falls_are_louder() {
        let land = |depth: i32| {
            let mut someone = Someone::standing();
            someone.body.position[1] += f64::from(depth);
            someone.body.on_ground = false;
            let heard = someone.hear(STAND, 60);
            assert!(someone.body.on_ground);
            let [noise] = heard[..] else {
                panic!("{depth}: {heard:?}");
            };
            noise
        };
        assert_eq!(land(1), Noise::own(Sound::Step(STONE)));
        let falls: Vec<_> = (2..=20).map(land).collect();
        assert!(falls.iter().all(|noise| noise.sound == Sound::Land));
        let volumes: Vec<_> = falls.iter().map(|noise| noise.volume).collect();
        assert!(volumes[0] < 0.25, "{volumes:?}");
        assert!(volumes.is_sorted(), "{volumes:?}");
        // Of 2, 4, 8 and 14 blocks.
        let some = [0, 2, 6, 12].map(|index: usize| volumes[index]);
        assert!(
            some.windows(2).all(|pair| pair[1] > 1.3 * pair[0]),
            "{some:?}"
        );
        assert_eq!(volumes.last(), Some(&1.0));
    }

    #[test]
    fn the_ground_is_under_the_middle_or_else_under_a_side() {
        let on = |feet: Vec3, blocks: &[BlockPos]| ground(feet, |pos| blocks.contains(&pos));
        let (left, right) = (pos(4, 9, 5), pos(5, 9, 5));
        let feet = |x, y| Vec3::new(x, y, 5.5);
        assert_eq!(on(feet(4.9, 10.0), &[left, right]), Some(left));
        assert_eq!(on(feet(5.1, 10.0), &[left, right]), Some(right));
        // Over the edge, with only a side of the foot on the block.
        assert_eq!(on(feet(5.1, 10.0), &[left]), Some(left));
        for (x, z) in [(4, 4), (4, 6), (6, 4), (6, 6)] {
            let feet = Vec3::new(
                if x < 5 { 5.1 } else { 5.9 },
                10.0,
                if z < 5 { 5.1 } else { 5.9 },
            );
            assert_eq!(on(feet, &[pos(x, 9, z)]), Some(pos(x, 9, z)));
        }
        assert_eq!(on(feet(5.5, 10.0), &[left]), None);
    }

    /// What someone hears who walks over generated hills, and jumps where a block is in the way.
    pub fn walk_over_hills(seed: u64, yaw: f64, seconds: u32) -> Vec<Noise> {
        const WORLDGEN: &str = include_str!("../../../../data/worldgen.toml");
        let catalog = Catalog::parse(&ITEMS).unwrap();
        let mut numbers = ItemNumbers::default();
        numbers.extend(&catalog).unwrap();
        let settings = worldgen::Settings::parse(WORLDGEN, &catalog).unwrap();
        let generator = WorldGenerator::new(seed, &settings, &numbers).unwrap();
        let spaces = Spaces::new(&catalog, &numbers);
        let chunks = RefCell::new(HashMap::new());
        let block = |pos: BlockPos| {
            let mut chunks = chunks.borrow_mut();
            let chunk = (chunks.entry(pos.chunk())).or_insert_with(|| generator.chunk(pos.chunk()));
            chunk.get(pos.local())
        };
        let is_solid = |pos: BlockPos| spaces.is_solid(Some(block(pos)));
        let space = |pos| spaces.space(pos, |pos| Some(block(pos)));
        let settings = Settings::parse(MOVEMENT).unwrap();
        let spawn = generator.spawn();
        let mut body = Player {
            position: [spawn.x(), spawn.y(), spawn.z()].map(|at| f64::from(at) + 0.5),
            velocity: [0.0; 3],
            on_ground: true,
        };
        body.position[1] -= 0.5;
        let mut input = Input {
            forward: 1.0,
            yaw,
            ..STAND
        };
        let mut noises = Noises::default();
        // Ticks without getting on.
        let mut stopped = 0;
        for _ in 0..seconds * TICKS_PER_SECOND {
            let before = body;
            input.jump = stopped > 0;
            body = movement::step(&settings, before, input, space);
            noises.moved(&before, &body, |feet| {
                material(&catalog, &numbers, ground(feet, is_solid).map(block))
            });
            let way = |axis: usize| body.position[axis] - before.position[axis];
            let is_blocked = way(0).hypot(way(2)) < 0.1;
            stopped = if is_blocked { stopped + 1 } else { 0 };
            if stopped > 30 {
                // A tree or a cliff.
                input.yaw += 0.7;
                stopped = 0;
            }
        }
        noises.take()
    }
}
