use std::cell::RefCell;
use std::collections::HashMap;
use std::f64::consts::{FRAC_PI_2, PI};

use game_core::block::BlockState;
use game_core::catalog::{AIR, Catalog, ItemNumbers};
use game_core::chunk::Chunk;
use game_core::movement::{
    self, Flight, Input, Player, Settings, SettingsError, Space, Spaces, fly, raise,
};
use game_core::position::{BlockPos, ChunkPos};
use game_core::worldgen::{self, WorldGenerator};

const ITEMS: &str = include_str!("../../../data/items.toml");
const RECIPES: &str = include_str!("../../../data/recipes.toml");
const WORLDGEN: &str = include_str!("../../../data/worldgen.toml");
const MOVEMENT: &str = include_str!("../../../data/movement.toml");

const HALF_WIDTH: f64 = 0.3;
const HEIGHT: f64 = 1.8;
const WALK_PER_TICK: f64 = 4.5 / 20.0;
/// The ground in most tests fills the blocks below this height.
const GROUND: i32 = 10;

const IDLE: Input = Input {
    right: 0.0,
    forward: 0.0,
    jump: false,
    yaw: 0.0,
    pitch: 0.0,
    fly: None,
};
const JUMP: Input = Input { jump: true, ..IDLE };
const EAST: Input = Input { right: 1.0, ..IDLE };
const WEST: Input = Input {
    right: -1.0,
    ..IDLE
};
const NORTH: Input = Input {
    forward: 1.0,
    ..IDLE
};
const SOUTH: Input = Input {
    forward: -1.0,
    ..IDLE
};

fn settings() -> Settings {
    Settings::parse(MOVEMENT).unwrap_or_else(|error| panic!("{error}"))
}

fn at(x: f64, y: f64, z: f64) -> Player {
    Player {
        position: [x, y, z],
        velocity: [0.0; 3],
        on_ground: false,
    }
}

/// A player standing on the ground.
fn standing(x: f64, z: f64) -> Player {
    Player {
        on_ground: true,
        ..at(x, GROUND.into(), z)
    }
}

/// Block coordinates, for closures that describe a test world.
fn coordinates(pos: BlockPos) -> (i32, i32, i32) {
    (pos.x() as i32, pos.y() as i32, pos.z() as i32)
}

fn flat(pos: BlockPos) -> bool {
    coordinates(pos).1 < GROUND
}

/// Flat ground with one more solid block.
fn flat_with(x: i32, y: i32, z: i32) -> impl Fn(BlockPos) -> bool {
    move |pos| flat(pos) || coordinates(pos) == (x, y, z)
}

/// A world without ladders and slopes.
fn spaces(solid: impl Fn(BlockPos) -> bool) -> impl Fn(BlockPos) -> Space {
    move |pos| {
        if solid(pos) {
            Space::Solid
        } else {
            Space::Free
        }
    }
}

/// Moves for one tick in a world without ladders and slopes.
fn move_once(
    settings: &Settings,
    player: Player,
    input: Input,
    solid: impl Fn(BlockPos) -> bool,
) -> Player {
    movement::step(settings, player, input, spaces(solid))
}

fn run(mut player: Player, input: Input, ticks: usize, solid: impl Fn(BlockPos) -> bool) -> Player {
    let settings = settings();
    for _ in 0..ticks {
        player = move_once(&settings, player, input, &solid);
    }
    player
}

/// Whether any part of the player is in a solid block or outside the world.
fn is_inside_solid(player: Player, solid: impl Fn(BlockPos) -> bool) -> bool {
    let [x, y, z] = player.position;
    let range = |low: f64, high: f64| low.floor() as i32..high.ceil() as i32;
    range(x - HALF_WIDTH, x + HALF_WIDTH).any(|x| {
        range(z - HALF_WIDTH, z + HALF_WIDTH).any(|z| {
            range(y, y + HEIGHT).any(|y| match BlockPos::new(x, y, z) {
                Some(pos) => solid(pos),
                None => y < 128 || BlockPos::new(x, 0, z).is_none(),
            })
        })
    })
}

#[track_caller]
fn assert_close(actual: [f64; 3], expected: [f64; 3]) {
    let close = (0..3).all(|axis| (actual[axis] - expected[axis]).abs() < 1e-5);
    assert!(close, "{actual:?} is not {expected:?}");
}

#[test]
fn walks_where_the_player_looks() {
    let start = standing(50.0, 50.0);
    let distance = 20.0 * WALK_PER_TICK;
    for (yaw, x, z) in [
        (0.0, 0.0, -1.0),
        (FRAC_PI_2, 1.0, 0.0),
        (PI, 0.0, 1.0),
        (-FRAC_PI_2, -1.0, 0.0),
    ] {
        // Looking up or down does not change the speed.
        let forward = Input {
            yaw,
            pitch: 1.0,
            ..NORTH
        };
        let end = run(start, forward, 20, flat);
        assert_close(
            end.position,
            [50.0 + x * distance, 10.0, 50.0 + z * distance],
        );
        assert!(end.on_ground);

        // Right is a quarter turn clockwise from forward.
        let end = run(start, Input { yaw, ..EAST }, 20, flat);
        assert_close(
            end.position,
            [50.0 - z * distance, 10.0, 50.0 + x * distance],
        );
    }
    assert_eq!(run(start, IDLE, 20, flat).position, start.position);
}

#[test]
fn a_jump_peaks_at_the_configured_height_and_repeats_while_held() {
    let settings = settings();
    let mut player = standing(50.5, 50.5);
    let (mut peak, mut landings) = (0.0_f64, 0);
    for _ in 0..60 {
        player = move_once(&settings, player, JUMP, flat);
        peak = peak.max(player.position[1] - f64::from(GROUND));
        landings += usize::from(player.on_ground);
    }
    assert!((peak - 1.25).abs() < 1e-9, "{peak}");
    assert!(landings >= 3, "{landings}");
}

#[test]
fn a_ceiling_ends_a_jump() {
    let ceiling = flat_with(50, 12, 50);
    let player = run(standing(50.5, 50.5), JUMP, 1, &ceiling);
    assert!(player.position[1] + HEIGHT < 12.0);
    assert_eq!(player.velocity[1], 0.0);
    assert!(!player.on_ground);
    assert!(run(player, IDLE, 5, &ceiling).on_ground);
}

#[test]
fn falling_speeds_up_to_the_limit_and_never_skips_a_thin_floor() {
    let settings = settings();
    // Different heights reach the floor at different points within a tick.
    for offset in 0..50 {
        let floor = |pos| coordinates(pos).1 == 5;
        let mut player = at(50.5, 125.0 + f64::from(offset) * 0.05, 50.5);
        let mut fastest = 0.0_f64;
        for _ in 0..200 {
            player = move_once(&settings, player, IDLE, floor);
            fastest = fastest.min(player.velocity[1]);
            assert!(!is_inside_solid(player, floor));
        }
        assert_eq!(fastest, -50.0);
        assert_eq!(player.position[1], 6.0);
        assert!(player.on_ground);
    }
}

#[test]
fn the_sides_and_bottom_of_the_world_are_solid_and_the_top_is_open() {
    let nothing = |_| false;
    for (input, x, z) in [
        (WEST, HALF_WIDTH, 1024.5),
        (EAST, 2048.0 - HALF_WIDTH, 1024.5),
        (NORTH, 1024.5, HALF_WIDTH),
        (SOUTH, 1024.5, 2048.0 - HALF_WIDTH),
    ] {
        let start = at(x.clamp(3.0, 2045.0), 0.0, z.clamp(3.0, 2045.0));
        let end = run(start, input, 100, nothing);
        assert_close(end.position, [x, 0.0, z]);
        assert!(end.on_ground);
        assert!(!is_inside_solid(end, nothing));

        // The sides also hold above the top of the world.
        let full = |_| true;
        let start = at(start.position[0], 128.0, start.position[2]);
        let end = run(start, input, 100, full);
        assert_close(end.position, [x, 128.0, z]);
        assert!(!is_inside_solid(end, full));
        assert!(run(end, JUMP, 3, full).position[1] > 128.9);
    }
}

#[test]
fn slides_along_walls_without_creeping_in() {
    // The same corridor at both ends of the world.
    for base in [0, 2040] {
        let wall = |pos| flat(pos) || coordinates(pos).0 == base + 4;
        for (start, right) in [(2.0, 1.0), (6.5, -1.0)] {
            let diagonal = Input {
                right,
                forward: 0.0,
                yaw: 0.5 * right,
                ..IDLE
            };
            let start = standing(f64::from(base) + start, 1024.0);
            let touching = run(start, diagonal, 40, wall);
            let later = run(touching, diagonal, 1000, wall);

            assert!(!is_inside_solid(later, wall));
            assert_eq!(later.position[0], touching.position[0]);
            let edge = f64::from(base) + if right > 0.0 { 4.0 } else { 5.0 };
            assert!((later.position[0] - (edge - right * HALF_WIDTH)).abs() < 1e-5);
            // The part of the movement along the wall is kept.
            let along = later.position[2] - touching.position[2];
            assert!((along - 1000.0 * WALK_PER_TICK * 0.5_f64.sin()).abs() < 1e-6);
        }
    }
}

/// At powers of two, adding and taking away the half width rounds into the wall.
#[test]
fn a_wall_never_lifts_a_player_who_moves_into_it_in_the_air() {
    for face in [512, 1024] {
        for (input, side, start, wall) in [
            (EAST, 0, -0.4, face),
            (WEST, 0, 0.4, face - 1),
            (SOUTH, 2, -0.4, face),
            (NORTH, 2, 0.4, face - 1),
        ] {
            let is_wall = |pos| {
                let (x, y, z) = coordinates(pos);
                (y, [x, y, z][side]) == (13, wall)
            };
            for step in 0..100 {
                let mut position = [700.5, 13.0 + f64::from(step) / 100.0, 700.5];
                position[side] = f64::from(face) + start;
                let player = Player {
                    position,
                    ..at(0.0, 0.0, 0.0)
                };
                let beside = move_once(&settings(), player, input, is_wall);
                let alone = move_once(&settings(), player, input, |_| false);
                assert_eq!(beside.position[1], alone.position[1], "{player:?}");
                assert!(!is_inside_solid(beside, is_wall), "{beside:?}");
            }
        }
    }
}

#[test]
fn one_block_needs_a_jump_and_two_are_too_high() {
    for base in [0, 2040] {
        let start = standing(f64::from(base) + 2.0, 1024.5);
        let step = |height| {
            move |pos| {
                let (x, y, _) = coordinates(pos);
                y < GROUND || (x >= base + 4 && y < GROUND + height)
            }
        };
        let jump_east = Input { jump: true, ..EAST };
        let edge = f64::from(base) + 4.0;

        let walked = run(start, EAST, 60, step(1));
        assert!(walked.position[0] < edge && walked.position[1] == 10.0);

        let jumped = run(run(start, jump_east, 25, step(1)), IDLE, 20, step(1));
        assert!(jumped.position[0] > edge, "{jumped:?}");
        assert_eq!(jumped.position[1], 11.0);

        let blocked = run(start, jump_east, 200, step(2));
        assert!(blocked.position[0] < edge, "{blocked:?}");
    }
}

#[test]
fn looking_up_and_down_stops_short_of_straight() {
    let pitch = |pitch| Input { pitch, ..IDLE }.limited().pitch;
    for ordinary in [-1.5, -0.5, 0.0, 0.5, 1.5] {
        assert_eq!(pitch(ordinary), ordinary);
    }
    assert!((1.5..FRAC_PI_2).contains(&pitch(4.0)));
    assert_eq!(pitch(-4.0), -pitch(4.0));
}

#[test]
fn bad_input_is_harmless() {
    let settings = settings();
    let start = standing(50.5, 50.5);
    let bad = [
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::MAX,
        f64::MIN,
        1.0,
        -5.0,
        0.0,
    ];
    for right in bad {
        for forward in bad {
            for angle in bad {
                let input = Input {
                    right,
                    forward,
                    jump: false,
                    yaw: angle,
                    pitch: angle,
                    fly: None,
                };
                let end = move_once(&settings, start, input, flat);
                let moved = (end.position[0] - 50.5).hypot(end.position[2] - 50.5);
                assert!(moved <= WALK_PER_TICK + 1e-9, "{input:?} moved {moved}");
                assert_eq!(end.position[1], 10.0);

                let limited = input.limited();
                assert!(limited.yaw.is_finite());
                assert!(limited.pitch.abs() < FRAC_PI_2);
            }
        }
    }

    // Values that are not finite count as zero, and slow walking stays slow.
    let sideways = Input {
        forward: f64::NAN,
        yaw: f64::INFINITY,
        ..EAST
    };
    assert_eq!(
        move_once(&settings, start, sideways, flat),
        move_once(&settings, start, EAST, flat)
    );
    let slow = Input { right: 0.5, ..IDLE };
    let end = move_once(&settings, start, slow, flat);
    assert_close(end.position, [50.5 + WALK_PER_TICK / 2.0, 10.0, 50.5]);
}

#[test]
fn a_player_inside_a_placed_block_can_leave_but_not_fall() {
    // In mid-air, so leaving the block starts a fall.
    let block = |pos| coordinates(pos) == (50, 20, 50);
    let start = at(50.4, 20.3, 50.6);
    assert_eq!(run(start, IDLE, 50, block).position, start.position);
    for input in [EAST, WEST, NORTH, SOUTH, JUMP] {
        let mut player = start;
        let left = (0..20).any(|_| {
            player = run(player, input, 1, block);
            !is_inside_solid(player, block)
        });
        assert!(left, "{input:?}");
    }
}

#[test]
fn a_player_partly_inside_a_wall_moves_only_out() {
    // In a corner between two walls, 0.1 deep in both.
    let corner = |pos| {
        let (x, y, z) = coordinates(pos);
        y < GROUND || x >= 51 || z >= 51
    };
    let start = standing(50.8, 50.8);
    for input in [EAST, SOUTH, IDLE, JUMP] {
        assert_eq!(run(start, input, 20, corner).position, start.position);
    }
    let out = run(run(start, WEST, 10, corner), NORTH, 10, corner);
    let out = run(out, WEST, 10, corner);
    assert!(!is_inside_solid(out, corner), "{out:?}");
}

#[test]
fn deep_inside_solid_nothing_moves() {
    for start in [
        at(50.4, 20.3, 50.6),
        at(0.0, 0.0, 0.0),
        at(-5.0, 3.0, 3000.0),
    ] {
        for input in [IDLE, JUMP, EAST, WEST, NORTH, SOUTH] {
            let end = run(start, input, 20, |_| true);
            assert_eq!(end.position, start.position);
            assert_eq!(end.velocity, [0.0; 3]);
        }
    }
}

fn catalog() -> Catalog {
    Catalog::parse(ITEMS, RECIPES).unwrap()
}

#[test]
fn solid_blocks_follow_the_catalog() {
    let entries = ["grass", "removed_item", "fiber_plant"];
    let numbers = ItemNumbers::from_entries((1..).zip(entries.map(str::to_owned))).unwrap();
    let solid = Spaces::new(&catalog(), &numbers);
    assert!(!solid.is_solid(Some(AIR)));
    assert!(solid.is_solid(Some(1)));
    assert!(solid.is_solid(Some(2)), "left the catalog");
    assert!(!solid.is_solid(Some(3)));
    assert!(solid.is_solid(Some(4)), "unknown number");
    assert!(solid.is_solid(None), "not loaded");
}

/// However it was placed, a block is what its item is. Only a door can be open.
#[test]
fn doors_and_ladders_leave_room_as_they_were_placed() {
    let entries = ["stone_brick", "door", "ladder", "storage"];
    let numbers = ItemNumbers::from_entries((1..).zip(entries.map(str::to_owned))).unwrap();
    let spaces = Spaces::new(&catalog(), &numbers);
    for turned in 0..4 {
        let at = |number: u16, open: u16| spaces.at(Some(number | turned << 13 | open << 15));
        for (number, closed, open) in [
            (1, Space::Solid, Space::Solid),
            (2, Space::Solid, Space::Free),
            (3, Space::Ladder, Space::Ladder),
            (4, Space::Solid, Space::Solid),
            (5, Space::Solid, Space::Solid),
        ] {
            assert_eq!((at(number, 0), at(number, 1)), (closed, open), "{number}");
        }
    }
    assert_eq!(BlockState::of(2 | 1 << 15).number, 2);
    // Land that the server cannot read.
    assert_eq!(spaces.at(Some(u16::MAX)), Space::Solid);
}

/// A wall north of z = 50 from the ground up to y = 14, with a ladder on it.
fn wall_with_ladder(pos: BlockPos) -> Space {
    match coordinates(pos) {
        (50, 10..14, 50) => Space::Ladder,
        (_, y, z) if y < GROUND || (z < 50 && y < 14) => Space::Solid,
        _ => Space::Free,
    }
}

fn climb(mut player: Player, input: Input, ticks: usize) -> Player {
    let settings = settings();
    for _ in 0..ticks {
        player = movement::step(&settings, player, input, wall_with_ladder);
    }
    player
}

#[test]
fn holding_jump_climbs_a_ladder_and_letting_go_sinks_slowly() {
    let start = standing(50.5, 50.5);
    let up = climb(start, JUMP, 20);
    assert_close(up.position, [50.5, 12.5, 50.5]);
    let sunk = climb(up, IDLE, 21).position[1];
    let fastest = 12.5 - 20.0 * 2.5 / 20.0;
    assert!((fastest - 0.01..11.0).contains(&sunk), "{sunk}");
    let down = climb(up, IDLE, 60);
    assert!(down.on_ground);
    assert_eq!(down.position, start.position);

    // A ladder catches someone who falls.
    let falling = Player {
        velocity: [0.0, -50.0, 0.0],
        ..at(50.5, 13.5, 50.5)
    };
    assert_eq!(climb(falling, IDLE, 1).velocity[1], -2.5);
    // Beside it, everything is as always.
    assert!(climb(standing(52.5, 50.5), JUMP, 1).velocity[1] > 5.0);
}

#[test]
fn a_climber_steps_off_at_the_top_and_can_climb_down_again() {
    let climb_north = Input {
        jump: true,
        ..NORTH
    };
    let mut player = standing(50.5, 50.5);
    // Against the wall all the way, until there is room above it.
    for _ in 0..60 {
        player = climb(player, climb_north, 1);
        if player.position[2] + HALF_WIDTH < 50.0 {
            break;
        }
    }
    let on_top = climb(player, IDLE, 20);
    assert!(on_top.on_ground);
    assert_eq!(on_top.position[1], 14.0);

    // Back over the edge, and down without a hard fall.
    let mut player = on_top;
    let mut fastest: f64 = 0.0;
    for _ in 0..200 {
        let input = if player.position[2] < 50.5 {
            SOUTH
        } else {
            IDLE
        };
        player = climb(player, input, 1);
        fastest = fastest.min(player.velocity[1]);
    }
    assert_eq!((player.position[1], player.on_ground), (10.0, true));
    assert!(fastest > -10.0, "{fastest}");
}

/// Chunks of a generated world, loaded on demand up to a limit along `x`.
struct World {
    generator: WorldGenerator,
    solid: Spaces,
    loaded_below: u32,
    chunks: RefCell<HashMap<ChunkPos, Chunk>>,
}

impl World {
    fn new() -> Self {
        let catalog = catalog();
        let mut numbers = ItemNumbers::default();
        numbers.extend(&catalog).unwrap();
        let settings = worldgen::Settings::parse(WORLDGEN, &catalog).unwrap();
        Self {
            generator: WorldGenerator::new(5, &settings, &numbers).unwrap(),
            solid: Spaces::new(&catalog, &numbers),
            loaded_below: u32::MAX,
            chunks: RefCell::default(),
        }
    }

    fn is_solid(&self, pos: BlockPos) -> bool {
        let block = (pos.x() < self.loaded_below).then(|| {
            let mut chunks = self.chunks.borrow_mut();
            let chunk =
                (chunks.entry(pos.chunk())).or_insert_with(|| self.generator.chunk(pos.chunk()));
            chunk.get(pos.local())
        });
        self.solid.is_solid(block)
    }

    fn spawn(&self) -> Player {
        let spawn = self.generator.spawn();
        at(
            f64::from(spawn.x()) + 0.5,
            spawn.y().into(),
            f64::from(spawn.z()) + 0.5,
        )
    }
}

/// Flies some blocks in one frame.
fn glide(from: [f64; 3], way: [f64; 3], solid: impl Fn(BlockPos) -> bool) -> [f64; 3] {
    let end = fly(&settings(), from, way, spaces(&solid));
    assert!(
        !is_inside_solid(at(end[0], end[1], end[2]), solid),
        "{end:?}"
    );
    end
}

#[test]
fn nothing_is_flown_through_at_any_speed() {
    let box_around = |pos| {
        let (x, y, z) = coordinates(pos);
        [x, y, z].iter().any(|at| [40, 60].contains(at))
    };
    let start = [50.5, 50.0, 50.5];
    for (axis, near, far) in [
        (0, 41.0 + HALF_WIDTH, 60.0 - HALF_WIDTH),
        (1, 41.0, 60.0 - HEIGHT),
        (2, 41.0 + HALF_WIDTH, 60.0 - HALF_WIDTH),
    ] {
        for (way, stop) in [(-1.0, near), (1.0, far)] {
            for distance in [15.0, 400.0] {
                let mut along = [0.0; 3];
                along[axis] = way * distance;
                let mut expected = start;
                expected[axis] = stop;
                assert_close(glide(start, along, box_around), expected);
            }
        }
    }
    assert_close(
        glide(start, [3.0, -4.0, 5.0], box_around),
        [53.5, 46.0, 55.5],
    );

    // Nor around a block that is in the straight way.
    let pillar = |pos| coordinates(pos).0 == 52 && coordinates(pos).2 == 52;
    let end = glide(start, [4.0, 0.0, 4.0], pillar);
    assert!(end[0] < 54.0 || end[2] < 54.0, "{end:?}");
}

#[test]
fn a_flight_slides_along_walls_and_through_a_narrow_tunnel() {
    let mut place = [50.5, 50.0, 50.5];
    let wall = |pos| coordinates(pos).0 >= 53;
    for _ in 0..100 {
        place = glide(place, [0.5, 0.0, 0.25], wall);
    }
    assert_close(place, [53.0 - HALF_WIDTH, 50.0, 75.5]);

    // One block wide and two high.
    let tunnel = |pos| {
        let (_, y, z) = coordinates(pos);
        !((50..52).contains(&y) && z == 50)
    };
    let start = [50.5, 50.0, 50.5];
    let end = glide(start, [20.0, 3.0, 2.0], tunnel);
    assert_close(end, [70.5, 52.0 - HEIGHT, 51.0 - HALF_WIDTH]);
    // A block that appears around the player there lets them out, but not into the rock.
    let blocked = |pos| tunnel(pos) || coordinates(pos).0 == 50;
    for way in [-1.0, 1.0] {
        let out = fly(&settings(), start, [way * 2.0, 0.0, 0.0], spaces(blocked));
        assert_close(out, [50.5 + way * 2.0, 50.0, 50.5]);
    }
    let end = fly(&settings(), start, [0.0, 2.0, 2.0], spaces(blocked));
    assert_close(end, start);
}

#[test]
fn a_flight_stays_in_and_above_the_world() {
    let start = [50.5, 200.0, 50.5];
    for way in [
        [-90.0, 0.0, 0.0],
        [0.0, 900.0, 0.0],
        [9000.0, -900.0, 9000.0],
    ] {
        let end = glide(start, way, |_| false);
        let sides = HALF_WIDTH..=2048.0 - HALF_WIDTH;
        assert!(
            sides.contains(&end[0]) && sides.contains(&end[2]),
            "{end:?}"
        );
        assert!((0.0..=512.0).contains(&end[1]), "{end:?}");
    }
}

#[test]
fn players_fly_where_they_look_and_straight_up_and_down() {
    let start = at(50.5, 50.0, 50.5);
    let (yaw, pitch) = (1.0_f64, 0.5_f64);
    let ahead = [
        yaw.sin() * pitch.cos(),
        pitch.sin(),
        -yaw.cos() * pitch.cos(),
    ];
    let right = [yaw.cos(), 0.0, yaw.sin()];
    let hover = Input {
        yaw,
        pitch,
        fly: Some(Flight::default()),
        ..IDLE
    };
    let with = |right, forward, up, fast| Input {
        right,
        forward,
        fly: Some(Flight { up, fast }),
        ..hover
    };
    for (input, way) in [
        (hover, [0.0; 3]),
        // Jumping is for walking.
        (
            Input {
                jump: true,
                ..hover
            },
            [0.0; 3],
        ),
        (with(0.0, 1.0, 0.0, false), ahead),
        (with(0.0, -1.0, 0.0, false), ahead.map(|part| -part)),
        (with(1.0, 0.0, 0.0, false), right),
        (with(0.0, 0.0, 1.0, false), [0.0, 1.0, 0.0]),
        (with(0.0, 0.0, -9.0, false), [0.0, -1.0, 0.0]),
        (with(0.0, 0.0, f64::NAN, false), [0.0; 3]),
        (with(0.0, 1.0, 0.0, true), ahead.map(|part| part * 4.0)),
    ] {
        // For a second.
        let end = run(start, input, 20, |_| false);
        let expected = [0, 1, 2].map(|axis| start.position[axis] + 10.0 * way[axis]);
        assert_close(end.position, expected);
    }

    // The flight ends in a fall from a stand, wherever it was going, and begins without one.
    let fast_down = with(0.0, 0.0, -1.0, true);
    let falling = run(start, IDLE, 10, flat);
    assert_eq!(run(falling, hover, 5, flat).position, falling.position);
    let flown = run(falling, fast_down, 5, flat);
    let stopped = run(flown, IDLE, 1, flat);
    assert_eq!(
        stopped,
        run(
            Player {
                velocity: [0.0; 3],
                ..flown
            },
            IDLE,
            1,
            flat
        )
    );
    let fallen = flown.position[1] - stopped.position[1];
    assert!(fallen > 0.0 && fallen < 0.1, "{fallen}");
    // On the ground, too, the next step stands there.
    let landed = run(start, fast_down, 40, flat);
    assert_eq!(landed.position[1], f64::from(GROUND));
    assert!(run(landed, IDLE, 1, flat).on_ground);
}

#[test]
fn unloaded_chunks_stop_a_player() {
    let mut world = World::new();
    let start = world.spawn();
    // The first chunk border at least one block away.
    let border = (start.position[0] as u32 + 2).next_multiple_of(32);
    world.loaded_below = border;
    let input = Input { jump: true, ..EAST };
    let end = run(start, input, 400, |pos| world.is_solid(pos));
    assert!(end.position[0] + HALF_WIDTH < border.into());
    assert!(!is_inside_solid(end, |pos| world.is_solid(pos)));
}

#[test]
fn a_long_walk_is_repeatable_and_never_enters_a_block() {
    let world = World::new();
    let settings = settings();
    let walk = || {
        let mut player = world.spawn();
        (0..4000_u32)
            .map(|tick| {
                let input = Input {
                    right: f64::from(tick / 70 % 3) - 1.0,
                    forward: 1.0,
                    jump: tick / 30 % 2 == 0,
                    yaw: f64::from(tick / 200) * 0.7,
                    pitch: 0.0,
                    fly: None,
                };
                player = move_once(&settings, player, input, |pos| world.is_solid(pos));
                assert!(!is_inside_solid(player, |pos| world.is_solid(pos)));
                player
            })
            .collect::<Vec<_>>()
    };
    let first = walk();
    assert!(first == walk());
    let [x, _, z] = first[0].position;
    assert!(
        (first.iter()).any(|p| (p.position[0] - x).hypot(p.position[2] - z) > 20.0),
        "the walk should get somewhere"
    );
}

/// The numbers are from before players could fly. They only come from operations that are exact in
/// the same way on every computer.
#[test]
fn walking_is_the_same_to_the_last_bit() {
    // Steps up to a height of 3, and then a deep fall.
    let steps = |pos| {
        let (_, y, z) = coordinates(pos);
        y < 5 || (y < GROUND + (100 - z) / 4 && z > 88)
    };
    let mut player = standing(50.5, 101.5);
    let mut path = Vec::new();
    for tick in 0..120 {
        let input = Input {
            jump: tick % 40 > 5,
            ..NORTH
        };
        player = move_once(&settings(), player, input, steps);
        if tick % 20 == 19 {
            path.push((player.position[1], player.position[2], player.velocity[1]));
        }
    }
    assert_eq!(
        path,
        [
            (10.696666666666665, 97.300001, 6.266666666666667),
            (11.383333333333333, 93.300001, 7.666666666666667),
            (12.0, 89.2500010000001, 0.0),
            (6.366666666666664, 84.75000100000021, -18.933333333333334),
            (5.696666666666667, 80.25000100000032, 6.266666666666667),
            (5.683333333333333, 75.75000100000044, -4.933333333333335),
        ]
    );
}

#[test]
fn settings_out_of_range_are_rejected() {
    for (from, to) in [
        ("width = 0.6", "width = 0.0"),
        ("width = 0.6", "width = nan"),
        ("\nheight = 1.8", "\nheight = inf"),
        ("eye_height = 1.6", "eye_height = 1.9"),
        ("walk_speed = 4.5", "walk_speed = -1.0"),
        ("gravity = 28.0", "gravity = 0.0"),
        ("top_fall_speed = 50.0", "top_fall_speed = inf"),
        ("jump_height = 1.25", "jump_height = 1.0"),
        ("jump_height = 1.25", "jump_height = 2.0"),
        ("climb_speed = 2.5", "climb_speed = 0.0"),
        ("climb_speed = 2.5", "climb_speed = nan"),
    ] {
        let text = MOVEMENT.replace(from, to);
        assert_ne!(text, MOVEMENT);
        let result = Settings::parse(&text);
        assert!(matches!(result, Err(SettingsError::OutOfRange(_))), "{to}");
    }
    let unknown = format!("{MOVEMENT}\nswim_speed = 1.0");
    assert!(matches!(
        Settings::parse(&unknown),
        Err(SettingsError::Syntax(_))
    ));
}

#[test]
fn a_player_in_something_solid_is_raised_to_the_first_free_place() {
    let raised =
        |player, solid: &dyn Fn(BlockPos) -> bool| raise(&settings(), player, spaces(solid));

    let free = standing(5.5, 5.5);
    assert_eq!(raised(free, &flat), free);
    // In the ground, and with the head in a block that hangs in the air.
    assert_eq!(raised(at(5.5, 3.25, 5.5), &flat).position, free.position);
    let hanging = flat_with(5, GROUND + 1, 5);
    let above = [5.5, f64::from(GROUND) + 2.0, 5.5];
    assert_eq!(raised(free, &hanging).position, above);
    // Only the edge of the player is in the block.
    let beside = flat_with(6, GROUND, 5);
    let [_, height, _] = raised(standing(5.8, 5.5), &beside).position;
    assert_eq!(height, f64::from(GROUND) + 1.0);
    // Everything is solid up to the top of the world.
    let top = raised(at(5.5, 3.0, 5.5), &|_| true).position;
    assert_eq!(top, [5.5, 128.0, 5.5]);
}
