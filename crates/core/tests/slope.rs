//! Roofs of blocks laid as stairs: their shape, and how players walk and build on them.

use std::collections::HashMap;
use std::f64::consts::{FRAC_PI_2, PI};

use game_core::building::{self, BlockRules};
use game_core::catalog::{AIR, Catalog, ITEMS, ItemNumbers};
use game_core::movement::{self, Flight, Input, Player, Settings, Space, Spaces};
use game_core::position::BlockPos;
use game_core::slope::Slope;

const MOVEMENT: &str = include_str!("../../../data/movement.toml");
const BUILDING: &str = include_str!("../../../data/building.toml");

const TILE: u16 = 1;
const STONE: u16 = 2;
const DOOR: u16 = 3;
const LADDER: u16 = 4;

/// How thick a roof of the game is, straight down.
fn thickness() -> f64 {
    let catalog = Catalog::parse(&ITEMS).unwrap();
    let block = catalog.item("roof_tile").unwrap().block.clone();
    block.unwrap().slopes.unwrap().thickness
}

const HALF_WIDTH: f64 = 0.3;
const HEIGHT: f64 = 1.8;
const WALK_PER_TICK: f64 = 4.5 / 20.0;
/// Rounding in the height of a slope.
const TINY: f64 = 1e-6;

struct World {
    blocks: HashMap<[i32; 3], u16>,
    spaces: Spaces,
    rules: BlockRules,
    settings: Settings,
}

impl World {
    fn new(blocks: impl IntoIterator<Item = ([i32; 3], u16)>) -> Self {
        let catalog = Catalog::parse(&ITEMS).unwrap();
        let names = ["roof_tile", "stone_brick", "door", "ladder"].map(str::to_owned);
        let numbers = ItemNumbers::from_entries((1..).zip(names)).unwrap();
        let building = building::Settings::parse(BUILDING).unwrap();
        Self {
            blocks: blocks.into_iter().collect(),
            spaces: Spaces::new(&catalog, &numbers),
            rules: BlockRules::new(building, &catalog, &numbers),
            settings: Settings::parse(MOVEMENT).unwrap(),
        }
    }

    /// Only tiles.
    fn tiles(places: impl IntoIterator<Item = [i32; 3]>) -> Self {
        Self::new(places.into_iter().map(|place| (place, TILE)))
    }

    /// A roof that is as many blocks higher than y = 20 as `level` says, one block thick, above
    /// stone up to y = 10.
    fn roof(width: i32, level: impl Fn(i32, i32) -> Option<i32>) -> Self {
        let places = (0..width).flat_map(|x| (0..width).map(move |z| (x, z)));
        let tiles = places.filter_map(|(x, z)| Some([x + 40, level(x, z)? + 20, z + 40]));
        Self::tiles(tiles)
    }

    fn block(&self, pos: BlockPos) -> Option<u16> {
        let place = [pos.x(), pos.y(), pos.z()].map(|at| at as i32);
        let ground = if place[1] < 10 { STONE } else { AIR };
        Some(*self.blocks.get(&place).unwrap_or(&ground))
    }

    fn space(&self, pos: BlockPos) -> Space {
        self.spaces.space(pos, |pos| self.block(pos))
    }

    fn slope(&self, [x, y, z]: [i32; 3]) -> Slope {
        match self.space(BlockPos::new(x, y, z).unwrap()) {
            Space::Slope(slope) => slope,
            other => panic!("{other:?} at {x} {y} {z}"),
        }
    }

    /// Tiles below some of the tiles, because a new one can only be placed at the side of another
    /// block.
    fn add_tiles_below(&mut self, part: f64, random: &mut impl FnMut() -> f64) {
        let mut tiles: Vec<_> = self.blocks.keys().copied().collect();
        tiles.sort_unstable();
        for [x, y, z] in tiles {
            if random() < part {
                self.blocks.entry([x, y - 1, z]).or_insert(TILE);
            }
        }
    }

    /// The heights of a block at its corners: at the start of x and z, the end of x, the end of z
    /// and the end of both. Then that in the middle.
    fn heights(&self, block: [i32; 3]) -> [f64; 5] {
        let slope = self.slope(block);
        [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0), (0.5, 0.5)]
            .map(|(x, z)| slope.height(x, z))
    }

    /// The highest solid place at or below a height.
    fn ground(&self, x: f64, z: f64, below: f64) -> f64 {
        let column = |y: i32| {
            let pos = BlockPos::new(x.floor() as i32, y, z.floor() as i32)?;
            match self.space(pos) {
                Space::Solid => Some(f64::from(y) + 1.0),
                Space::Slope(slope) => {
                    let [low, high] = slope.between(x.fract(), z.fract());
                    (low < high).then_some(f64::from(y) + high)
                }
                _ => None,
            }
        };
        let tops = (0..=below.floor() as i32).rev().filter_map(column);
        tops.filter(|top| *top <= below).fold(0.0, f64::max)
    }

    /// Whether any of many points in a player is in something solid.
    fn is_inside(&self, [x, y, z]: [f64; 3]) -> bool {
        let across = [-0.299_999, -0.2, -0.1, 0.0, 0.1, 0.2, 0.299_999];
        let up = [TINY, 0.3, 0.6, 0.9, 1.2, 1.5, HEIGHT - TINY];
        across.iter().any(|by_x| {
            across.iter().any(|by_z| {
                up.iter().any(|by_y| {
                    let (x, y, z) = (x + by_x, y + by_y, z + by_z);
                    let pos = BlockPos::new(x as i32, y as i32, z as i32).unwrap();
                    match self.space(pos) {
                        Space::Solid => true,
                        Space::Slope(slope) => {
                            let [low, high] = slope.between(x.fract(), z.fract());
                            y.fract() > low + TINY && y.fract() < high - TINY
                        }
                        _ => false,
                    }
                })
            })
        })
    }

    #[track_caller]
    fn step(&self, player: Player, input: Input) -> Player {
        let next = movement::step(&self.settings, player, input, |pos| self.space(pos));
        assert!(!self.is_inside(next.position), "{player:?} {next:?}");
        next
    }

    #[track_caller]
    fn land(&self, position: [f64; 3]) -> Player {
        let mut player = Player {
            position,
            velocity: [0.0; 3],
            on_ground: false,
        };
        for _ in 0..100 {
            player = self.step(player, IDLE);
        }
        assert!(player.on_ground, "{player:?}");
        player
    }
}

const IDLE: Input = Input {
    right: 0.0,
    forward: 0.0,
    jump: false,
    yaw: 0.0,
    pitch: 0.0,
    fly: None,
};

fn walk(yaw: f64) -> Input {
    Input {
        forward: 1.0,
        yaw,
        ..IDLE
    }
}

const EAST: f64 = FRAC_PI_2;
const WEST: f64 = -FRAC_PI_2;
const SOUTH: f64 = PI;

/// Numbers that look random, from 0 to 1.
fn random(seed: u32) -> impl FnMut() -> f64 {
    let mut state = seed.wrapping_mul(0x9e37_79b1) | 1;
    move || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        f64::from(state >> 16) / 65536.0
    }
}

/// How high a roof with slopes on all four sides is above its eaves.
fn hipped(from: (i32, i32), to: (i32, i32)) -> impl Fn(i32, i32) -> Option<i32> {
    move |x, z| {
        let level = (x - from.0).min(to.0 - x).min(z - from.1).min(to.1 - z);
        (level >= 0).then_some(level)
    }
}

/// Seven blocks wide with a ridge along z at x = 43, and gables at both ends.
fn gabled() -> World {
    World::roof(12, |x, _| (x <= 6).then_some(x.min(6 - x)))
}

/// A few roofs that grow into each other.
fn random_roof(random: &mut impl FnMut() -> f64) -> World {
    let mut pick = |most: f64| (random() * most) as i32;
    let parts: Vec<_> = (0..1 + pick(3.0))
        .map(|_| {
            let from = (pick(8.0), pick(8.0));
            hipped(from, (from.0 + 2 + pick(9.0), from.1 + 2 + pick(9.0)))
        })
        .collect();
    World::roof(20, |x, z| parts.iter().filter_map(|part| part(x, z)).max())
}

#[test]
fn stairs_become_a_slope_from_the_eaves_to_the_ridge() {
    let world = gabled();
    for z in [40, 45, 51] {
        for level in 0..3 {
            let up_east = [0.0, 1.0, 0.0, 1.0, 0.5];
            assert_eq!(world.heights([40 + level, 20 + level, z]), up_east);
            let up_west = [1.0, 0.0, 1.0, 0.0, 0.5];
            assert_eq!(world.heights([46 - level, 20 + level, z]), up_west);
        }
        // The ridge is a peak at half the height.
        assert_eq!(world.heights([43, 23, z]), [0.0, 0.0, 0.0, 0.0, 0.5]);
        assert_eq!(world.slope([43, 23, z]).height(0.5, 0.0), 0.5);
    }
}

#[test]
fn corners_of_a_roof_are_closed() {
    let world = World::roof(12, hipped((0, 0), (6, 8)));
    // At the eaves too, although no block is right behind the corner.
    for level in 0..3 {
        let y = 20 + level;
        let (east, south) = (46 - level, 48 - level);
        let corner = [0.0, 0.0, 0.0, 1.0, 0.5];
        assert_eq!(world.heights([40 + level, y, 40 + level]), corner);
        assert_eq!(world.heights([east, y, south]), [1.0, 0.0, 0.0, 0.0, 0.5]);
    }

    // Where two parts of a house meet, the slopes meet in a valley.
    let both = |x: i32, z: i32| hipped((0, 0), (12, 6))(x, z).max(hipped((0, 0), (6, 12))(x, z));
    let world = World::roof(13, both);
    for level in 0..3 {
        let valley = [46 - level, 20 + level, 46 - level];
        assert_eq!(world.heights(valley), [1.0, 1.0, 1.0, 0.0, 0.5]);
    }
}

/// The surface of a roof has no steps, whatever its parts are.
#[test]
fn neighbors_are_as_high_as_each_other_where_they_meet() {
    let mut random = random(1);
    for _ in 0..300 {
        let world = random_roof(&mut random);
        let tops: HashMap<_, _> = (world.blocks.keys())
            .map(|&[x, y, z]| ((x, z), y))
            .collect();
        for (&(x, z), &y) in &tops {
            for (by_x, by_z) in [(1, 0), (0, 1)] {
                let Some(&beside) = tops.get(&(x + by_x, z + by_z)) else {
                    continue;
                };
                let slope = world.slope([x, y, z]);
                let next = world.slope([x + by_x, beside, z + by_z]);
                for part in [0.0, 0.25, 0.5, 0.75, 1.0] {
                    let at = |end: f64| if by_x == 1 { (end, part) } else { (part, end) };
                    let ((x1, z1), (x2, z2)) = (at(1.0), at(0.0));
                    let own = f64::from(y) + slope.height(x1, z1);
                    let other = f64::from(beside) + next.height(x2, z2);
                    assert_eq!(own, other, "at {x} {y} {z} of {:?}", world.blocks);
                }
            }
        }
    }
}

#[test]
fn walls_floors_and_single_blocks_stay_whole() {
    let floor = (0..5).flat_map(|x| (0..5).map(move |z| [40 + x, 20, 40 + z]));
    let wall = (0..5).flat_map(|x| (0..4).map(move |y| [60 + x, 20 + y, 40]));
    let world = World::tiles(floor.chain(wall).chain([[80, 20, 40]]));
    for &block in world.blocks.keys() {
        assert_eq!(world.slope(block), Slope::WHOLE, "{block:?}");
    }

    // On top of a floor, a block is where slopes from all sides meet.
    let floor = (38..43).flat_map(|x| (38..43).map(move |z| [x, 20, z]));
    let world = World::tiles(floor.chain([[40, 21, 40]]));
    assert_eq!(world.heights([40, 21, 40]), [0.0, 0.0, 0.0, 0.0, 0.5]);
    assert_eq!(world.slope([39, 20, 40]), Slope::WHOLE);
}

#[test]
fn a_flat_top_and_the_lowest_row_between_two_roofs_stay_whole() {
    // Up, three level blocks, down, and up again.
    let levels = [0, 1, 2, 2, 2, 1, 0, 1, 2];
    let world = World::roof(9, |x, _| Some(levels[x as usize]));
    let at = |x: i32| world.heights([40 + x, 20 + levels[x as usize], 44]);
    for (x, ends) in [
        (1, [0.0, 1.0]),
        (2, [0.0, 1.0]),
        (4, [1.0, 0.0]),
        (7, [0.0, 1.0]),
    ] {
        assert_eq!(at(x)[..2], ends, "{x}");
    }
    for x in [3, 6] {
        assert_eq!(at(x), [1.0; 5], "{x}");
    }
}

#[test]
fn other_blocks_do_not_change_a_slope_beside_them_but_one_on_top_does() {
    let stairs = [[40, 20, 40], [41, 21, 40], [42, 22, 40]];
    let slope = World::tiles(stairs).slope([41, 21, 40]);
    assert_ne!(slope, Slope::WHOLE);
    let with = |place, block| {
        let tiles = stairs.map(|stair| (stair, TILE));
        World::new(tiles.into_iter().chain([(place, block)])).slope([41, 21, 40])
    };
    // Such as a chimney below it.
    assert_eq!(with([40, 21, 40], STONE), slope);
    assert_eq!(with([41, 22, 40], STONE), Slope::WHOLE);
    // A door is the same whether it is open or not.
    assert_eq!(with([41, 22, 40], DOOR), Slope::WHOLE);
    assert_eq!(with([41, 22, 40], DOOR | 1 << 15), Slope::WHOLE);
}

#[test]
fn the_highest_place_in_any_part_is_found() {
    let mut random = random(2);
    for _ in 0..40 {
        let world = random_roof(&mut random);
        for &block in world.blocks.keys() {
            let slope = world.slope(block);
            let [x, z] = [0, 1].map(|_| {
                let (a, b) = (random() * 1.4 - 0.2, random() * 1.4 - 0.2);
                [a.min(b), a.max(b)]
            });
            let steps = |[low, high]: [f64; 2]| {
                (0..=20)
                    .map(move |step| (low + (high - low) * f64::from(step) / 20.0).clamp(0.0, 1.0))
            };
            let heights = steps(x).flat_map(|x| steps(z).map(move |z| slope.height(x, z)));
            let most = heights.fold(0.0, f64::max);
            let top = slope.reach(x, z).unwrap()[1];
            assert!(
                top >= most - 1e-9 && top < most + 0.08,
                "{top} {most} {slope:?} {x:?} {z:?}"
            );
        }
    }
}

#[test]
fn walking_over_a_roof_needs_no_jump_and_keeps_its_speed() {
    for (start, yaw) in [(39.6, EAST), (47.4, WEST)] {
        let mut world = gabled();
        // Something to start from in front of the eaves.
        world.blocks.insert([start as i32, 19, 45], STONE);
        let mut player = world.land([start, 20.0, 45.5]);
        let mut highest = 0.0_f64;
        for tick in 1..=30 {
            player = world.step(player, walk(yaw));
            let [x, y, _] = player.position;
            let expected = start + yaw.signum() * WALK_PER_TICK * f64::from(tick);
            assert!((x - expected).abs() < 1e-9, "tick {tick}: {player:?}");
            assert!(player.on_ground, "tick {tick}: {player:?}");
            // On the highest place below the feet.
            let sides = [-HALF_WIDTH, 0.0, HALF_WIDTH];
            let ground = sides.map(|by| world.ground(x + by, 45.5, y + TINY));
            let ground = ground.into_iter().fold(0.0, f64::max);
            let is_ridge = (y - 23.5).abs() < TINY;
            assert!((y - ground).abs() < TINY || is_ridge, "{y} {ground}");
            highest = highest.max(y);
        }
        assert_eq!(highest, 23.5);
    }
}

#[test]
fn nobody_slides_down_a_slope() {
    let world = gabled();
    let standing = world.land([41.3, 23.0, 45.5]);
    assert!((standing.position[1] - 21.6).abs() < TINY, "{standing:?}");
    let mut player = standing;
    for _ in 0..100 {
        player = world.step(player, IDLE);
        assert_eq!(player.position, standing.position);
        assert!(player.on_ground);
    }
}

#[test]
fn a_roof_can_be_walked_along_and_left_at_the_eaves_and_the_gable() {
    let world = gabled();
    // Along the slope, at one height.
    let mut player = world.land([41.5, 24.0, 41.0]);
    let height = player.position[1];
    for _ in 0..40 {
        player = world.step(player, walk(SOUTH));
        assert_eq!((player.position[1], player.on_ground), (height, true));
    }
    // Over the gable, which ends at z = 52.
    for _ in 0..40 {
        player = world.step(player, walk(SOUTH));
    }
    assert_eq!((player.position[1], player.on_ground), (10.0, true));

    // Down to the eaves and off.
    let mut player = world.land([41.5, 24.0, 45.5]);
    for _ in 0..40 {
        player = world.step(player, walk(WEST));
    }
    assert_eq!((player.position[1], player.on_ground), (10.0, true));
}

#[test]
fn walks_and_jumps_on_random_roofs_never_enter_them() {
    let mut random = random(3);
    let mut on_slopes = 0;
    for _ in 0..60 {
        let mut world = random_roof(&mut random);
        // Something in the way here and there, also above the head.
        for _ in 0..8 {
            let [x, y, z] = [(20.0, 40.0), (7.0, 20.0), (20.0, 40.0)]
                .map(|(size, from)| (random() * size + from) as i32);
            world.blocks.entry([x, y, z]).or_insert(STONE);
        }
        let mut player = world.land([45.5, 34.0, 45.5]);
        let mut input = IDLE;
        for tick in 0..400 {
            if tick % 25 == 0 {
                input = Input {
                    jump: random() < 0.3,
                    ..walk(random() * 2.0 * PI)
                };
            }
            // Stays near the roof.
            let [x, _, z] = player.position;
            if !(42.0..56.0).contains(&x) || !(42.0..56.0).contains(&z) {
                input.yaw = (49.0 - x).atan2(z - 49.0);
            }
            let before = player;
            player = world.step(before, input);
            assert_eq!(player, world.step(before, input));
            on_slopes += u32::from(player.on_ground && player.position[1].fract() != 0.0);
        }
    }
    assert!(on_slopes > 1000, "{on_slopes}");
}

#[test]
fn a_change_under_a_player_neither_traps_nor_drops_them() {
    let mut world = gabled();
    let player = world.land([41.5, 24.0, 45.5]);
    assert!(player.position[1] < 21.9);
    // Without the steps next to it, the block becomes whole and lifts the player.
    let beside = [[40, 20], [42, 22]].map(|[x, y]| (44..=46).map(move |z| [x, y, z]));
    let beside: Vec<_> = beside.into_iter().flatten().collect();
    for block in &beside {
        world.blocks.remove(block);
    }
    assert_eq!(world.slope([41, 21, 45]), Slope::WHOLE);
    let lifted = world.step(player, IDLE);
    assert_eq!((lifted.position[1], lifted.on_ground), (22.0, true));

    // With them, it lets the player down again.
    world
        .blocks
        .extend(beside.iter().map(|&block| (block, TILE)));
    let down = (0..10).fold(lifted, |player, _| world.step(player, IDLE));
    assert_eq!(down.position, player.position);

    // Without room above them, players stay where they are and can only leave.
    for block in &beside {
        world.blocks.remove(block);
    }
    world.blocks.insert([41, 23, 45], STONE);
    let step = |player, input| {
        let space = |pos| world.space(pos);
        movement::step(&world.settings, player, input, space)
    };
    assert_eq!(step(player, IDLE).position, player.position);
    let out = (0..10).fold(player, |player, _| step(player, walk(WEST)));
    assert!(!world.is_inside(out.position), "{out:?}");
}

#[test]
fn flying_goes_along_a_slope_and_never_through_it() {
    let world = gabled();
    let fly = |from, way| {
        let end = movement::fly(&world.settings, from, way, |pos| world.space(pos));
        assert!(!world.is_inside(end), "{from:?} {way:?} {end:?}");
        end
    };
    // Straight on against the roof, and up to the ridge.
    let mut place = [38.0, 20.1, 45.5];
    while place[0] < 43.45 {
        let next = fly(place, [0.1, 0.0, 0.0]);
        assert!((next[0] - place[0] - 0.1).abs() < 1e-9, "{next:?}");
        place = next;
    }
    assert_eq!(place[1], 23.5);
    // Down onto it, slowly and fast.
    for speed in [0.1, 50.0] {
        let mut place = [41.5, 30.0, 45.5];
        for _ in 0..200 {
            place = fly(place, [0.0, -speed, 0.0]);
        }
        assert!((place[1] - 21.8).abs() < TINY, "{place:?}");
    }
    let mut random = random(4);
    for _ in 0..200 {
        let mut place = [43.0, 26.0, 45.5];
        for _ in 0..20 {
            let mut way = || random() * 6.0 - 3.0;
            place = fly(place, [way(), way(), way()]);
        }
    }
}

/// Compares with walking along the look in tiny steps.
#[test]
fn looks_hit_what_is_left_of_a_block_and_go_on_through_the_rest() {
    let mut random = random(5);
    let (mut hits, mut wrong) = (0, 0);
    for _ in 0..40 {
        let mut world = random_roof(&mut random);
        world.add_tiles_below(0.5, &mut random);
        for _ in 0..50 {
            let eye = [42.0, 21.0, 42.0].map(|from| from + 10.0 * random());
            let (yaw, pitch) = (random() * 7.0, (random() - 0.7) * 2.0);
            let direction = [
                yaw.sin() * pitch.cos(),
                pitch.sin(),
                -yaw.cos() * pitch.cos(),
            ];
            let solid_at = |distance: f64| {
                let [x, y, z] = [0, 1, 2].map(|axis| eye[axis] + direction[axis] * distance);
                let pos = BlockPos::new(x as i32, y as i32, z as i32)?;
                let is_solid = match world.space(pos) {
                    Space::Solid => true,
                    Space::Slope(slope) => {
                        let [low, high] = slope.between(x.fract(), z.fract());
                        low < high && (low..=high).contains(&y.fract())
                    }
                    _ => false,
                };
                // What hangs below a block belongs to it.
                let up = i32::from(world.block(pos) == Some(AIR));
                is_solid.then(|| BlockPos::new(x as i32, y as i32 + up, z as i32).unwrap())
            };
            let first = (0..5000).find_map(|step| solid_at(f64::from(step) / 1000.0));
            let found = (world.rules).find_target(eye, yaw, pitch, |pos| world.block(pos));
            // The steps can miss an edge.
            wrong += u32::from(found.map(|found| found.block) != first);
            hits += u32::from(found.is_some());
        }
    }
    assert!(hits > 200 && wrong < 10, "{hits} {wrong}");
}

#[test]
fn a_new_block_goes_to_the_side_where_the_look_came_in() {
    let world = World::tiles([[40, 20, 40], [41, 21, 40], [42, 22, 40]]);
    let block_at = |pos| world.block(pos);
    let target = |eye, pitch| {
        let target = (world.rules).find_target(eye, EAST, pitch, block_at);
        target.map(|target| (target.block.x(), target.side.unwrap()))
    };
    // From the front, and from above.
    assert_eq!(target([38.5, 21.4, 40.5], 0.0), Some((41, [-1, 0, 0])));
    assert_eq!(target([41.2, 23.9, 40.5], -1.5), Some((41, [0, 1, 0])));
    // Through what is cut off the lowest block to the one behind it.
    assert_eq!(target([39.5, 20.95, 40.5], 0.1), Some((41, [-1, 0, 0])));

    // Nothing fits into the part that is cut off.
    let can_place = |x, y| {
        let place = BlockPos::new(x, y, 40).unwrap();
        let builder = [39.5, 21.0, 42.5];
        (world.rules).can_place(&world.settings, TILE, place, builder, &[], block_at)
    };
    assert!(!can_place(41, 21));
    assert!(can_place(40, 21));
}

#[test]
fn a_roof_is_as_thick_everywhere_and_goes_down_to_what_is_below_it() {
    let thickness = thickness();
    let mut random = random(6);
    for _ in 0..60 {
        let mut world = random_roof(&mut random);
        let tiles: Vec<_> = world.blocks.keys().copied().collect();
        for &[x, y, z] in &tiles {
            if random() < 0.2 {
                world.blocks.insert([x, y - 1, z], STONE);
            }
        }
        for [x, y, z] in tiles {
            let slope = world.slope([x, y, z]);
            for (by_x, by_z) in [(0.0, 0.0), (0.3, 0.6), (0.5, 0.5), (1.0, 0.2)] {
                let [low, high] = slope.between(by_x, by_z);
                assert_eq!(high, slope.height(by_x, by_z));
                let below = match world.space(BlockPos::new(x, y - 1, z).unwrap()) {
                    Space::Slope(below) => below.between(by_x, by_z),
                    Space::Solid => [0.0, 1.0],
                    _ => [1.0, 1.0],
                };
                let is_free = world.block(BlockPos::new(x, y - 1, z).unwrap()) == Some(AIR);
                let expected = if slope == Slope::WHOLE || !is_free {
                    high
                } else {
                    thickness
                };
                let solid = high - low + if is_free { below[1] - below[0] } else { 0.0 };
                assert!((solid - expected).abs() < 1e-9, "{solid} at {x} {y} {z}");
                // In one piece.
                assert!(low == 0.0 || below[0] == below[1], "{low} {below:?}");
                assert_eq!(below[1], 1.0);
            }
        }
    }
}

#[test]
fn heads_stop_at_the_underside_of_a_roof() {
    let mut world = gabled();
    for x in 40..47 {
        for z in 40..52 {
            world.blocks.insert([x, 18, z], STONE);
        }
    }
    let edge = |player: Player, side: f64| {
        let [x, y, _] = player.position;
        // The underside above the outer edge of the player, which is the lowest there.
        let outer = x + side * HALF_WIDTH;
        let surface = 20.0 + (outer - 40.0).min(47.0 - outer);
        surface - thickness() - (y + HEIGHT)
    };
    // On the way out to the eaves, with nothing but a tiny gap.
    for (yaw, side) in [(WEST, -1.0), (EAST, 1.0)] {
        let mut player = world.land([43.5, 19.0, 45.5]);
        for _ in 0..60 {
            player = world.step(player, walk(yaw));
        }
        assert!((0.0..0.01).contains(&edge(player, side)), "{player:?}");
        // Along the slope and back, nobody sticks to it.
        let along = world.step(player, walk(SOUTH));
        assert!((along.position[2] - player.position[2] - WALK_PER_TICK).abs() < 1e-9);
        let back = world.step(player, walk(-yaw));
        assert!(((back.position[0] - player.position[0]).abs() - WALK_PER_TICK).abs() < 1e-9);
        // And up.
        let jump = Input { jump: true, ..IDLE };
        let jumped = world.step(player, jump);
        assert!((0.0..0.01).contains(&edge(jumped, side)), "{jumped:?}");
    }
}

#[test]
fn flying_players_stop_at_the_underside_of_a_roof_and_slide_along_it() {
    let world = gabled();
    let fly = |player, yaw, forward| {
        let flight = Flight {
            up: 1.0,
            fast: true,
        };
        let input = Input {
            forward,
            fly: Some(flight),
            ..walk(yaw)
        };
        world.step(player, input)
    };
    // How far the underside is above the western edge of the head, where it is the lowest.
    let gap = |player: Player| {
        let [x, y, _] = player.position;
        x - HALF_WIDTH - 20.0 - thickness() - (y + HEIGHT)
    };
    let start = Player {
        position: [41.5, 16.0, 45.5],
        velocity: [0.0; 3],
        on_ground: false,
    };
    let below = (0..20).fold(start, |player, _| fly(player, 0.0, 0.0));
    assert!((0.0..0.01).contains(&gap(below)), "{below:?}");
    // Along the roof, to its lower side, and up with it.
    let along = (0..5).fold(below, |player, _| fly(player, SOUTH, 1.0));
    assert!(along.position[2] > below.position[2] + 1.0, "{along:?}");
    assert!((0.0..0.01).contains(&gap(along)), "{along:?}");
    let lower = (0..5).fold(below, |player, _| fly(player, WEST, 1.0));
    assert!(
        (lower.position[0] - below.position[0]).abs() < 0.01,
        "{lower:?}"
    );
    let higher = (0..5).fold(below, |player, _| fly(player, EAST, 1.0));
    assert!(higher.position[1] > below.position[1] + 1.0, "{higher:?}");
}

#[test]
fn walks_and_jumps_under_random_roofs_never_enter_them() {
    let mut random = random(7);
    for run in 0..40 {
        let mut world = random_roof(&mut random);
        world.add_tiles_below(f64::from(run % 3) / 2.0, &mut random);
        for x in 38..62 {
            for z in 38..62 {
                world.blocks.entry([x, 18, z]).or_insert(STONE);
            }
        }
        for _ in 0..10 {
            let [x, z] = [0, 1].map(|_| (random() * 20.0) as i32 + 40);
            world.blocks.entry([x, 19, z]).or_insert(STONE);
        }
        world
            .blocks
            .retain(|&[x, y, z], _| y != 19 || (x, z) != (49, 49));
        let position = [49.5, 19.0, 49.5];
        if world.is_inside(position) {
            continue;
        }
        let mut player = world.land(position);
        let mut input = IDLE;
        for tick in 0..400 {
            if tick % 25 == 0 {
                input = Input {
                    jump: random() < 0.4,
                    ..walk(random() * 2.0 * PI)
                };
            }
            let [x, _, z] = player.position;
            if !(42.0..58.0).contains(&x) || !(42.0..58.0).contains(&z) {
                input.yaw = (49.0 - x).atan2(z - 49.0);
            }
            player = world.step(player, input);
        }
    }
}

/// For example when a ladder or a block on top of the roof is dug.
#[test]
fn a_wedge_that_appears_around_a_player_lets_them_out() {
    let mut world = gabled();
    let step = |world: &World, player, input| {
        movement::step(&world.settings, player, input, |pos| world.space(pos))
    };
    // In the air, down. The head is in what hangs from the tile.
    let player = Player {
        position: [41.5, 19.3, 45.5],
        velocity: [0.0; 3],
        on_ground: false,
    };
    assert!(world.is_inside(player.position));
    let hover = Some(Flight::default());
    for fly in [None, hover] {
        let out = step(&world, player, Input { fly, ..IDLE });
        assert!(!world.is_inside(out.position), "{out:?}");
    }

    // On the ground, to where the roof is higher, but not deeper into it.
    for x in 38..49 {
        for z in 38..54 {
            world.blocks.insert([x, 18, z], STONE);
        }
    }
    // The head is 0.1 blocks too high for the underside.
    let start = 20.7 + thickness() - 20.0 + 40.0 + HALF_WIDTH;
    let player = Player {
        position: [start, 19.0, 45.5],
        on_ground: true,
        ..player
    };
    assert!(world.is_inside(player.position));
    for fly in [None, hover] {
        let go = |yaw| {
            let input = Input { fly, ..walk(yaw) };
            (0..20).fold(player, |player, _| step(&world, player, input))
        };
        let out = go(EAST);
        assert!(!world.is_inside(out.position), "{out:?}");
        let deeper = go(WEST);
        assert!(deeper.position[0] > start - 0.3, "{deeper:?}");
    }
}

#[test]
fn the_underside_belongs_to_the_block_that_it_hangs_from() {
    let mut world = gabled();
    // Up through the empty place below the tile at y = 21, whose west half is filled.
    let eye = [41.2, 18.5, 45.5];
    let look = |world: &World| {
        let target = (world.rules).find_target(eye, 0.0, 1.55, |pos| world.block(pos));
        target.map(|target| (target.block, target.side))
    };
    let tile = BlockPos::new(41, 21, 45).unwrap();
    let below = BlockPos::new(41, 20, 45).unwrap();
    assert_eq!(look(&world), Some((tile, Some([0, -1, 0]))));

    // So a block goes into that place, and closes against the tile.
    let can_place = (world.rules).can_place(
        &world.settings,
        STONE,
        below,
        [41.5, 17.0, 45.5],
        &[],
        |pos| world.block(pos),
    );
    assert!(can_place);
    world.blocks.insert([41, 20, 45], STONE);
    assert_eq!(world.space(below), Space::Solid);
    let slope = world.slope([41, 21, 45]);
    assert_eq!(slope.between(0.7, 0.5), [0.0, slope.height(0.7, 0.5)]);
    assert_eq!(look(&world), Some((below, Some([0, -1, 0]))));
}

#[test]
fn no_roof_block_is_placed_whose_underside_is_in_a_player() {
    let mut world = gabled();
    world.blocks.remove(&[41, 21, 45]);
    let tile = BlockPos::new(41, 21, 45).unwrap();
    let can_place = |feet: f64, block| {
        // Someone who stays in the air there.
        let player = Player {
            position: [41.5, feet, 45.5],
            velocity: [0.0; 3],
            on_ground: false,
        };
        let hover = Input {
            fly: Some(Flight::default()),
            ..IDLE
        };
        let player = world.step(player, hover).position;
        assert_eq!(player, [41.5, feet, 45.5]);
        let builder = [44.0, 18.0, 45.5];
        let block_at = |pos| world.block(pos);
        (world.rules).can_place(&world.settings, block, tile, builder, &[player], block_at)
    };
    // The head is below the block itself, but not below what hangs from it.
    let below_block = 21.0 - HEIGHT - 0.01;
    assert!(!can_place(below_block + 1.0, TILE));
    assert!(!can_place(below_block, TILE));
    assert!(can_place(below_block, STONE));
    assert!(can_place(21.2 - thickness() - HEIGHT - 0.01, TILE));
}

/// Such a player may have been offline when the roof was built.
#[test]
fn only_whole_blocks_raise_a_player_who_joins() {
    let mut world = gabled();
    let raise = |world: &World, position| {
        let player = Player {
            position,
            velocity: [0.0; 3],
            on_ground: true,
        };
        movement::raise(&world.settings, player, |pos| world.space(pos)).position
    };
    // With the head in the underside, not through the roof.
    let below = [41.5, 19.3, 45.5];
    assert!(world.is_inside(below));
    assert_eq!(raise(&world, below), below);
    // With the feet in the lowest step.
    let above = [40.5, 20.2, 45.5];
    assert!(world.is_inside(above));
    assert_eq!(raise(&world, above), above);

    // A whole block in the way as well.
    world.blocks.insert([41, 19, 45], STONE);
    let [x, y, z] = raise(&world, below);
    assert!(y > below[1] && !world.is_inside([x, y, z]), "{y}");
}

/// The tile goes down to whatever is below it.
#[test]
fn nothing_is_placed_that_makes_a_roof_go_down_into_a_player() {
    let world = gabled();
    let below = BlockPos::new(41, 20, 45).unwrap();
    // The head is just under the tile, beside the place below it.
    let underside = |x: f64| 21.0 + (x - HALF_WIDTH - 41.0) - thickness();
    let x = 41.0 + HALF_WIDTH + thickness() + (1.0 - thickness()) / 2.0;
    let player = [x, underside(x) - HEIGHT - 0.01, 45.5];
    let can_place = |player| {
        let builder = [44.0, 18.0, 45.5];
        let block_at = |pos| world.block(pos);
        (world.rules).can_place(&world.settings, LADDER, below, builder, &[player], block_at)
    };
    assert!(!world.is_inside(player));
    assert_eq!(can_place(player), thickness() == 1.0);
    assert!(can_place([x, 21.0 - HEIGHT - 0.01, 45.5]));
}

/// A roof that players build has tiles below others, at least where a new row starts.
#[test]
fn tiles_below_a_roof_change_nothing() {
    let mut random = random(8);
    let mut hanging = 0;
    for run in 0..200 {
        let bare = random_roof(&mut random);
        let mut world = World::new(bare.blocks.clone());
        world.add_tiles_below([0.1, 0.5, 1.0][run % 3], &mut random);
        for &[x, y, z] in bare.blocks.keys() {
            let place = |y| BlockPos::new(x, y, z).unwrap();
            assert_eq!(world.space(place(y)), bare.space(place(y)));
            let below = world.space(place(y - 1));
            if bare.slope([x, y, z]) != Slope::WHOLE {
                assert_eq!(below, bare.space(place(y - 1)));
                hanging += u32::from(world.block(place(y - 1)) == Some(TILE));
            } else if world.block(place(y - 1)) == Some(TILE) {
                assert_eq!(below, Space::Slope(Slope::WHOLE));
            }
        }
    }
    assert!(hanging > 5000, "{hanging}");
}

#[test]
fn a_tile_below_a_roof_goes_down_to_what_is_below_it() {
    for below in [TILE, STONE, DOOR, LADDER] {
        let mut world = gabled();
        world.blocks.insert([41, 20, 45], TILE);
        assert_ne!(world.slope([41, 20, 45]), Slope::WHOLE);
        assert_eq!(world.slope([41, 21, 45]).thickness(), Some(thickness()));
        world.blocks.insert([41, 19, 45], below);
        assert_eq!(world.slope([41, 20, 45]), Slope::WHOLE);
        assert_eq!(world.slope([41, 21, 45]).thickness(), None);
    }
}

#[test]
fn nothing_is_placed_that_makes_a_tile_below_a_roof_whole_around_a_player() {
    let mut world = gabled();
    world.blocks.insert([41, 20, 45], TILE);
    let below = BlockPos::new(41, 19, 45).unwrap();
    // The head is in the free part of the tile's place.
    let player = [41.99, 18.4, 45.5];
    assert!(!world.is_inside(player));
    let can_place = |world: &World, player| {
        let builder = [44.0, 18.0, 45.5];
        let block_at = |pos| world.block(pos);
        (world.rules).can_place(&world.settings, LADDER, below, builder, &[player], block_at)
    };
    assert!(!can_place(&world, player));
    assert!(can_place(&world, [41.99, 18.1, 45.5]));
}

/// The tile below becomes whole where its free part was, and the head can be there.
#[test]
fn players_get_out_when_the_tile_above_the_one_around_their_head_is_dug() {
    let mut world = gabled();
    for x in 38..49 {
        for z in 38..54 {
            world.blocks.insert([x, 17, z], STONE);
        }
    }
    for z in 40..52 {
        world.blocks.insert([42, 21, z], TILE);
    }
    let position = [42.95, 22.0 - 0.36 - HEIGHT, 45.5];
    assert!(!world.is_inside(position));
    let mut dug = World::new(world.blocks);
    dug.blocks.remove(&[42, 22, 45]);
    assert!(dug.is_inside(position));
    for fly in [None, Some(Flight::default())] {
        let mut player = Player {
            position,
            velocity: [0.0; 3],
            on_ground: false,
        };
        for _ in 0..40 {
            let input = Input { fly, ..walk(EAST) };
            player = movement::step(&dug.settings, player, input, |pos| dug.space(pos));
        }
        assert!(!dug.is_inside(player.position), "{player:?}");
    }
}
