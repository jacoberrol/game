use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI};

use game_core::block::{BlockState, Facing};
use game_core::building::{BlockRules, Settings, SettingsError, Target};
use game_core::catalog::{AIR, Catalog, ItemNumbers};
use game_core::movement;
use game_core::position::BlockPos;

const BUILDING: &str = include_str!("../../../data/building.toml");
const MOVEMENT: &str = include_str!("../../../data/movement.toml");

const STONE: u16 = 1;
const PLANT: u16 = 2;
const HAZE: u16 = 3;
const COIN: u16 = 4;
const BEDROCK: u16 = 5;
const GONE: u16 = 6;
const DOOR: u16 = 7;
const LADDER: u16 = 8;
const CHEST: u16 = 9;
const NAMES: [&str; 9] = [
    "stone", "plant", "haze", "coin", "bedrock", "gone", "door", "ladder", "chest",
];

const EYE: [f64; 3] = [50.5, 50.5, 50.5];

fn settings() -> Settings {
    Settings::parse(BUILDING).unwrap_or_else(|error| panic!("{error}"))
}

/// Rules for blocks with the numbers above. The last one has left the catalog.
fn rules() -> BlockRules {
    let extra = [
        "block = { solid = true, dig = { seconds = 1.0 } }",
        "block = { solid = false, dig = { seconds = 1.0 } }",
        "block = { solid = false }",
        "",
        "block = { solid = true }",
        "",
        "block = { solid = true }\ndoor = true",
        "block = { solid = false, dig = { seconds = 1.0 } }\nladder = true",
        "block = { solid = true, dig = { seconds = 1.0 } }\nstorage = { limit = 7 }",
    ];
    let items: String = (NAMES.iter().zip(extra))
        .filter(|(id, _)| **id != "gone")
        .map(|(id, extra)| {
            format!(
                "[[item]]\nid = \"{id}\"\nname = \"\"\ncategory = \"\"\ntexture = \"\"\n{extra}\n"
            )
        })
        .collect();
    let catalog = Catalog::parse(&items, "recipe = []").unwrap();
    let numbers = ItemNumbers::from_entries((1..).zip(NAMES.map(str::to_owned))).unwrap();
    BlockRules::new(settings(), &catalog, &numbers)
}

fn pos(x: i32, y: i32, z: i32) -> BlockPos {
    BlockPos::new(x, y, z).unwrap()
}

/// A world of air with a few blocks.
fn world(blocks: &[(BlockPos, u16)]) -> impl Fn(BlockPos) -> Option<u16> {
    move |pos| {
        let block = blocks.iter().find(|(place, _)| *place == pos);
        Some(block.map_or(AIR, |&(_, block)| block))
    }
}

fn target(block: BlockPos, side: [i32; 3]) -> Option<Target> {
    Some(Target {
        block,
        side: Some(side),
    })
}

#[test]
fn rejects_bad_settings() {
    for text in [
        "reach = 0.9\ncarry_limit = 1",
        "reach = 16.1\ncarry_limit = 1",
        "reach = nan\ncarry_limit = 1",
        "reach = 5.0\ncarry_limit = 0",
        "reach = 5.0\ncarry_limit = 1000001",
    ] {
        let error = Settings::parse(text).unwrap_err();
        assert!(matches!(error, SettingsError::OutOfRange(_)), "{text}");
    }
    for text in [
        "reach = 5.0",
        "reach = 5.0\ncarry_limit = -1",
        "reach = 5.0\ncarry_limit = 1.5",
        "reach = 5.0\ncarry_limit = 1\nspeed = 1",
    ] {
        let error = Settings::parse(text).unwrap_err();
        assert!(matches!(error, SettingsError::Syntax(_)), "{text}");
    }
}

#[test]
fn only_blocks_with_digging_data_can_be_dug() {
    let rules = rules();
    for (block, can_dig) in [
        (AIR, false),
        (STONE, true),
        (PLANT, true),
        (HAZE, false),
        (COIN, false),
        (BEDROCK, false),
        (GONE, false),
        (999, false),
    ] {
        assert_eq!(rules.dig(block).is_some(), can_dig, "{block}");
    }
}

#[test]
fn finds_the_side_the_player_looks_at() {
    let rules = rules();
    for (yaw, pitch, [x, y, z]) in [
        (0.0, 0.0, [0, 0, -1]),
        (FRAC_PI_2, 0.0, [1, 0, 0]),
        (PI, 0.0, [0, 0, 1]),
        (-FRAC_PI_2, 0.0, [-1, 0, 0]),
        (0.3, FRAC_PI_2, [0, 1, 0]),
        (0.3, -FRAC_PI_2, [0, -1, 0]),
    ] {
        let block = pos(50 + 3 * x, 50 + 3 * y, 50 + 3 * z);
        let behind = pos(50 + 4 * x, 50 + 4 * y, 50 + 4 * z);
        let blocks = [(behind, STONE), (block, STONE)];
        let found = rules.find_target(EYE, yaw, pitch, world(&blocks));
        assert_eq!(found, target(block, [-x, -y, -z]));
        let in_front = pos(50 + 2 * x, 50 + 2 * y, 50 + 2 * z);
        assert_eq!(found.unwrap().in_front(), Some(in_front));
    }
}

#[test]
fn looks_through_air_and_what_is_neither_solid_nor_diggable() {
    let rules = rules();
    let (near, far) = (pos(50, 50, 48), pos(50, 50, 47));
    for (block, found) in [
        (AIR, far),
        (HAZE, far),
        (PLANT, near),
        (BEDROCK, near),
        (GONE, near),
    ] {
        let blocks = [(near, block), (far, STONE)];
        let hit = rules.find_target(EYE, 0.0, 0.0, world(&blocks));
        assert_eq!(hit, target(found, [0, 0, 1]), "{block}");
    }
}

#[test]
fn stops_at_the_end_of_reach_and_at_land_that_is_not_loaded() {
    let rules = rules();
    let look = |z, block_at: &dyn Fn(BlockPos) -> Option<u16>| {
        rules.find_target([50.5, 50.5, z], 0.0, 0.0, block_at)
    };
    let block = pos(50, 50, 45);
    let one = [(block, STONE)];
    // The closest side is at 46.
    assert_eq!(look(50.99, &world(&one)), target(block, [0, 0, 1]));
    assert_eq!(look(51.01, &world(&one)), None);

    let gap = |place: BlockPos| match place.z() {
        48.. => Some(AIR),
        47 => None,
        _ => Some(STONE),
    };
    assert_eq!(look(50.5, &gap), None);
}

#[test]
fn eyes_inside_a_block_hit_no_side() {
    let block = pos(50, 50, 50);
    let found = rules().find_target(EYE, 0.0, 0.0, world(&[(block, PLANT)]));
    assert_eq!(found, Some(Target { block, side: None }));
    assert_eq!(found.unwrap().in_front(), None);
}

#[test]
fn looks_into_the_world_from_outside_and_out_of_it() {
    let rules = rules();
    let top = pos(3, 127, 3);
    let blocks = [(top, STONE)];
    let found = rules.find_target([3.5, 129.6, 3.5], 0.0, -FRAC_PI_2, world(&blocks));
    assert_eq!(found, target(top, [0, 1, 0]));
    // Nothing can be placed above the world.
    assert_eq!(found.unwrap().in_front(), None);
    let out = rules.find_target([0.5, 5.5, 0.5], -FRAC_PI_4, 0.0, world(&blocks));
    assert_eq!(out, None);
}

#[test]
fn any_eyes_and_angles_are_safe() {
    let rules = rules();
    let odd = [f64::NAN, f64::INFINITY, f64::MIN, f64::MAX, -0.0, 1e9, 50.0];
    for a in odd {
        for b in odd {
            rules.find_target([a, b, 50.0], a, b, |_| Some(AIR));
            rules.find_target(EYE, a, b, |_| Some(AIR));
        }
        let eye = [a, 50.0, 50.0];
        assert!(a == 50.0 || !settings().reaches(eye, pos(50, 50, 50)));
    }
}

/// Compares with walking along the ray in tiny steps.
#[test]
fn random_looks_find_the_first_block() {
    let rules = rules();
    let mut random = 1_u32;
    let mut part = || {
        random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        f64::from(random >> 16) / 65536.0
    };
    let block_at = |place: BlockPos| {
        let mixed = (place.x() * 7 + place.y() * 13 + place.z() * 29) % 31;
        Some(if mixed == 0 { STONE } else { AIR })
    };
    let (mut hits, mut corners) = (0, 0);
    for _ in 0..1000 {
        let eye = [0; 3].map(|_| 50.0 + 10.0 * part());
        let (yaw, pitch) = (part() * 7.0, (part() - 0.5) * 3.0);
        let direction = [
            yaw.sin() * pitch.cos(),
            pitch.sin(),
            -yaw.cos() * pitch.cos(),
        ];
        let at = |distance: f64| {
            let [x, y, z] = [0, 1, 2].map(|i| (eye[i] + direction[i] * distance).floor() as i32);
            pos(x, y, z)
        };
        let first = (0..5000)
            .map(|step| at(f64::from(step) / 1000.0))
            .find(|&place| block_at(place) == Some(STONE));
        let found = rules.find_target(eye, yaw, pitch, block_at);
        // The steps can miss a corner, which the search must not.
        corners += u32::from(found.map(|found| found.block) != first);
        if let Some(found) = found {
            assert!(settings().reaches(eye, found.block));
            if let Some(place) = found.in_front().filter(|_| first == Some(found.block)) {
                assert_eq!(block_at(place), Some(AIR));
                assert!(settings().reaches(eye, place));
                hits += 1;
            }
        } else {
            assert_eq!(first, None);
        }
    }
    assert!(hits > 200 && corners < 10, "{hits} {corners}");
}

/// Whether a builder standing on the ground at y = 10 can place a block. The blocks at y = 9
/// are ground.
fn can_place(block: u16, place: BlockPos, builder: [f64; 3], others: &[[f64; 3]]) -> bool {
    let movement = movement::Settings::parse(MOVEMENT).unwrap();
    let ground = |place: BlockPos| Some(if place.y() < 10 { STONE } else { AIR });
    rules().can_place(&movement, block, place, builder, others, ground)
}

const BUILDER: [f64; 3] = [50.5, 10.0, 50.5];

#[test]
fn places_only_blocks_in_empty_places_next_to_others() {
    let place = pos(52, 10, 50);
    for (block, expected) in [
        (STONE, true),
        (HAZE, true),
        (AIR, false),
        (COIN, false),
        (GONE, false),
        (999, false),
    ] {
        assert_eq!(can_place(block, place, BUILDER, &[]), expected, "{block}");
    }
    // In the ground, and in the air.
    assert!(!can_place(STONE, pos(52, 9, 50), BUILDER, &[]));
    assert!(!can_place(STONE, pos(52, 11, 50), BUILDER, &[]));

    // Every side counts, but a corner does not.
    let movement = movement::Settings::parse(MOVEMENT).unwrap();
    let place = pos(52, 11, 50);
    for ([x, y, z], expected) in [
        ([1, 0, 0], true),
        ([-1, 0, 0], true),
        ([0, 1, 0], true),
        ([0, -1, 0], true),
        ([0, 0, 1], true),
        ([0, 0, -1], true),
        ([1, 1, 0], false),
    ] {
        let blocks = [(pos(52 + x, 11 + y, 50 + z), STONE)];
        let block_at = world(&blocks);
        assert_eq!(
            rules().can_place(&movement, STONE, place, BUILDER, &[], block_at),
            expected
        );
    }
    // Land that is not loaded is neither empty nor something to build on.
    for loaded in [place, pos(52, 10, 50)] {
        let block_at =
            |at: BlockPos| (at == loaded).then_some(if at.y() == 10 { STONE } else { AIR });
        assert!(!rules().can_place(&movement, STONE, place, BUILDER, &[], block_at));
    }
}

#[test]
fn only_blocks_with_the_behavior_are_storages() {
    let limits = [AIR, STONE, PLANT, GONE, CHEST, 99].map(|block| rules().storage_limit(block));
    assert_eq!(limits, [None, None, None, None, Some(7), None]);
}

/// Every way to place a block.
fn states(number: u16) -> impl Iterator<Item = u16> {
    let both = move |facing| {
        [false, true].map(|open| {
            BlockState {
                number,
                facing,
                open,
            }
            .value()
        })
    };
    Facing::ALL.into_iter().flat_map(both)
}

#[test]
fn a_block_keeps_its_rules_however_it_was_placed() {
    let rules = rules();
    let look = |block| {
        let blocks = [(pos(50, 50, 48), block)];
        rules.find_target(EYE, 0.0, 0.0, world(&blocks)).is_some()
    };
    for block in states(CHEST) {
        assert_eq!(rules.storage_limit(block), Some(7));
        assert!(rules.dig(block).is_some() && rules.is_open(block).is_none());
    }
    for block in states(LADDER) {
        assert!(rules.dig(block).is_some() && look(block));
    }
    for block in states(DOOR) {
        // Although this one cannot be dug.
        assert!(look(block));
        assert_eq!(rules.is_open(block), Some(BlockState::of(block).open));
    }
    // Land that the server cannot read.
    assert!(look(u16::MAX) && rules.dig(u16::MAX).is_none());
    assert_eq!(
        (rules.is_open(u16::MAX), rules.storage_limit(u16::MAX)),
        (None, None)
    );
}

#[test]
fn looks_out_of_a_door_or_ladder_but_not_through_it() {
    let rules = rules();
    let (here, wall) = (pos(50, 50, 50), pos(50, 50, 48));
    let open_door = BlockState {
        open: true,
        ..BlockState::of(DOOR)
    }
    .value();
    for inside in [LADDER, open_door] {
        let blocks = [(here, inside), (wall, STONE)];
        let found = rules.find_target(EYE, 0.0, 0.0, world(&blocks));
        assert_eq!(found, target(wall, [0, 0, 1]));
        // The next one is in the way, so that players can dig or close it.
        let next = pos(50, 50, 49);
        let blocks = [(here, inside), (next, inside), (wall, STONE)];
        let found = rules.find_target(EYE, 0.0, 0.0, world(&blocks));
        assert_eq!(found, target(next, [0, 0, 1]));
    }
}

#[test]
fn placed_blocks_face_the_player_or_away_from_the_wall() {
    let rules = rules();
    let place = pos(50, 50, 50);
    let facing =
        |item, yaw, side| BlockState::of(rules.placed(item, yaw, side, place, world(&[]))).facing;
    let top = [0, 1, 0];
    for (yaw, expected) in [
        (0.0, Facing::South),
        (FRAC_PI_4 - 0.01, Facing::South),
        (FRAC_PI_4 + 0.01, Facing::West),
        (FRAC_PI_2, Facing::West),
        (PI, Facing::North),
        (3.0 * FRAC_PI_2, Facing::East),
        (2.0 * PI - 0.01, Facing::South),
        (-FRAC_PI_2, Facing::East),
        (f64::NAN, Facing::South),
    ] {
        for item in [DOOR, CHEST, LADDER] {
            assert_eq!(facing(item, yaw, top), expected, "{item} {yaw}");
        }
        assert_eq!(rules.placed(STONE, yaw, top, place, world(&[])), STONE);
        for (side, expected) in [
            ([0, 0, 1], Facing::South),
            ([1, 0, 0], Facing::East),
            ([0, 0, -1], Facing::North),
            ([-1, 0, 0], Facing::West),
        ] {
            assert_eq!(facing(LADDER, yaw, side), expected);
        }
    }
}

#[test]
fn doors_above_each_other_open_and_close_together() {
    let rules = rules();
    let movement = movement::Settings::parse(MOVEMENT).unwrap();
    let door = |facing, open| {
        BlockState {
            number: DOOR,
            facing,
            open,
        }
        .value()
    };
    let (closed, open) = (door(Facing::East, false), door(Facing::East, true));
    let at = |y| pos(50, y, 50);
    let blocks = [
        (at(8), closed),
        (at(9), STONE),
        (at(10), closed),
        (at(11), closed),
        (at(12), open),
        (at(13), door(Facing::West, false)),
        (pos(51, 10, 50), closed),
    ];
    let turn = |place, open, players: &[_]| {
        let turned = rules.turn_door(&movement, place, open, players, world(&blocks));
        turned.map(|mut parts| {
            parts.sort_by_key(|(pos, _)| pos.y());
            parts
        })
    };
    let all = |value| Some(vec![(at(10), value), (at(11), value), (at(12), value)]);
    for y in 10..13 {
        assert_eq!(turn(at(y), true, &[]), all(open), "{y}");
        assert_eq!(turn(at(y), false, &[]), all(closed), "{y}");
    }
    assert_eq!(turn(at(9), true, &[]), None);
    assert_eq!(turn(at(20), true, &[]), None);

    // Never on a player, not even with a part that the player does not look at.
    for (x, y, is_inside) in [
        (50.5, 10.0, true),
        (49.75, 10.0, true),
        (49.7, 10.0, false),
        (50.5, 12.9, true),
        (50.5, 13.0, false),
        (50.5, 8.3, true),
        (50.5, 8.2, false),
    ] {
        let players = [[90.5, 10.0, 90.5], [x, y, 50.5]];
        assert_eq!(
            turn(at(11), false, &players).is_none(),
            is_inside,
            "{x} {y}"
        );
        assert!(turn(at(11), true, &players).is_some());
    }
}

#[test]
fn a_door_joins_the_one_next_to_it() {
    let rules = rules();
    let door = |facing, open| {
        BlockState {
            number: DOOR,
            facing,
            open,
        }
        .value()
    };
    let place = pos(50, 11, 50);
    let placed = |other, y| {
        let blocks = [(pos(50, y, 50), other)];
        rules.placed(DOOR, 0.0, [0, 1, 0], place, world(&blocks))
    };
    for y in [10, 12] {
        for is_open in [true, false] {
            let same = door(Facing::South, is_open);
            assert_eq!(placed(same, y), same);
            let turned = door(Facing::East, is_open);
            assert_eq!(placed(turned, y), door(Facing::South, false));
        }
    }
}

#[test]
fn places_at_the_edge_of_the_world() {
    assert!(can_place(STONE, pos(0, 10, 0), [1.5, 10.0, 0.5], &[]));
}

#[test]
fn places_within_reach_of_the_eyes() {
    // The eyes are at 11.6, so 0.6 above the place, and sqrt(25 - 0.36) is 4.96.
    let place = pos(55, 10, 50);
    assert!(can_place(STONE, place, [50.05, 10.0, 50.5], &[]));
    assert!(!can_place(STONE, place, [50.03, 10.0, 50.5], &[]));
}

#[test]
fn solid_blocks_are_never_placed_inside_players() {
    let place = pos(52, 10, 50);
    // Players are 0.6 wide. Touching is not being inside.
    for (x, y, is_inside) in [
        (52.5, 10.0, true),
        (51.75, 10.0, true),
        (51.7, 10.0, false),
        (53.25, 10.5, true),
        (53.31, 10.0, false),
        (52.5, 11.0, false),
        (52.5, 8.3, true),
        (52.5, 8.1, false),
    ] {
        let player = [x, y, 50.5];
        assert_eq!(can_place(STONE, place, BUILDER, &[player]), !is_inside);
        assert!(can_place(PLANT, place, BUILDER, &[player]));
        assert_eq!(can_place(STONE, place, player, &[]), !is_inside);
    }
}
