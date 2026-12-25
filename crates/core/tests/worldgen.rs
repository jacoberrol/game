use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use game_core::catalog::{AIR, Catalog, ItemNumbers};
use game_core::chunk::Chunk;
use game_core::position::{BlockPos, ChunkPos, LocalPos};
use game_core::worldgen::{MissingNumber, Settings, SettingsError, WorldGenerator};

const ITEMS: &str = include_str!("../../../data/items.toml");
const RECIPES: &str = include_str!("../../../data/recipes.toml");
const WORLDGEN: &str = include_str!("../../../data/worldgen.toml");

const DEPOSITS: [&str; 5] = [
    "wood_deposit",
    "stone_deposit",
    "ore_deposit",
    "fiber_deposit",
    "coal_deposit",
];

fn catalog() -> Catalog {
    Catalog::parse(ITEMS, RECIPES).unwrap()
}

fn numbers() -> ItemNumbers {
    let mut numbers = ItemNumbers::default();
    numbers.extend(&catalog()).unwrap();
    numbers
}

fn generator(seed: u64) -> WorldGenerator {
    let settings = Settings::parse(WORLDGEN, &catalog()).unwrap_or_else(|error| panic!("{error}"));
    WorldGenerator::new(seed, &settings, &numbers()).unwrap()
}

/// Looks up blocks by world position, generating chunks when needed.
struct World {
    generator: WorldGenerator,
    numbers: ItemNumbers,
    chunks: HashMap<ChunkPos, Chunk>,
}

impl World {
    fn new(seed: u64) -> Self {
        Self {
            generator: generator(seed),
            numbers: numbers(),
            chunks: HashMap::new(),
        }
    }

    /// The block's ID, or "" for air.
    fn block(&mut self, x: u32, y: u32, z: u32) -> &str {
        let pos = BlockPos::new(x as i32, y as i32, z as i32).unwrap();
        let chunk =
            (self.chunks.entry(pos.chunk())).or_insert_with(|| self.generator.chunk(pos.chunk()));
        match chunk.get(pos.local()) {
            AIR => "",
            number => self.numbers.id(number).unwrap(),
        }
    }

    /// Height of the highest block that is part of the ground.
    fn ground(&mut self, x: u32, z: u32) -> u32 {
        (0..128)
            .rev()
            .find(|&y| !["", "log", "leaves", "fiber_plant"].contains(&self.block(x, y, z)))
            .unwrap()
    }
}

/// Every chunk in a square of the world 4 chunks wide, over its full height.
fn sample_chunks() -> Vec<ChunkPos> {
    (0..64)
        .map(|i| ChunkPos::new(30 + i % 4, i / 16, 30 + i / 4 % 4).unwrap())
        .collect()
}

#[test]
fn chunks_do_not_depend_on_generation_order() {
    let forward = generator(7);
    let backward = generator(7);
    let first: Vec<_> = sample_chunks()
        .into_iter()
        .map(|pos| forward.chunk(pos))
        .collect();
    let mut second: Vec<_> = sample_chunks()
        .into_iter()
        .rev()
        .map(|pos| backward.chunk(pos))
        .collect();
    second.reverse();
    assert!(first == second);

    let other = generator(8);
    assert!(other.chunk(sample_chunks()[16]) != first[16]);
}

/// Fails if the same seed gives a different world on another platform or after a change.
/// Existing worlds change too then, so only update the number when that is intended.
#[test]
fn fixed_seed_gives_the_expected_world() {
    let generator = generator(42);
    let deposit_chunks = generator
        .deposits()
        .iter()
        .map(|deposit| ChunkPos::new(deposit.plot().x() as i32, 1, deposit.plot().z() as i32))
        .map(Option::unwrap);
    // FNV-1a over the compact form of all chunks.
    let checksum = sample_chunks()
        .into_iter()
        .chain(deposit_chunks)
        .flat_map(|pos| generator.chunk(pos).encode())
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    assert_eq!(checksum, 1_889_264_257_867_376_692);
}

#[test]
fn block_numbers_come_from_the_world() {
    // A world where the items got their numbers in a different order.
    let mut ids: Vec<_> = numbers().entries().map(|(_, id)| id.to_owned()).collect();
    ids.reverse();
    let reversed = ItemNumbers::from_entries((1..).zip(ids)).unwrap();
    let settings = Settings::parse(WORLDGEN, &catalog()).unwrap();
    let other = WorldGenerator::new(3, &settings, &reversed).unwrap();

    let (original, numbers) = (generator(3), numbers());
    let id = |numbers: &ItemNumbers, block| numbers.id(block).map(str::to_owned);
    for pos in sample_chunks() {
        let (chunk, other_chunk) = (original.chunk(pos), other.chunk(pos));
        for local in (0..32 * 32 * 32).step_by(7) {
            let local = LocalPos::new(local % 32, local / 1024, local / 32 % 32).unwrap();
            assert_eq!(
                id(&numbers, chunk.get(local)),
                id(&reversed, other_chunk.get(local))
            );
        }
    }
}

#[test]
fn a_block_without_a_number_is_an_error() {
    let settings = Settings::parse(WORLDGEN, &catalog()).unwrap();
    let error = WorldGenerator::new(1, &settings, &ItemNumbers::default()).unwrap_err();
    assert_eq!(error, MissingNumber("grass".to_owned()));
}

#[test]
fn ground_is_hilly_but_walkable() {
    let mut world = World::new(5);
    let mut heights = Vec::new();
    let (mut steps, mut climbs) = (0, 0);
    // Lines across the whole world, along both axes.
    for line in [100, 1000, 1900] {
        for (dx, dz) in [(1, 0), (0, 1)] {
            let mut previous = None;
            for i in 0..2048 {
                let ground = world.ground(line * dz + i * dx, line * dx + i * dz);
                if let Some(previous) = previous {
                    steps += 1;
                    climbs += u32::from(ground.abs_diff(previous) > 0);
                    assert!(ground.abs_diff(previous) <= 1, "a cliff at {i}");
                }
                previous = Some(ground);
                heights.push(ground);
            }
        }
    }
    let (lowest, highest) = (heights.iter().min(), heights.iter().max());
    let (lowest, highest) = (*lowest.unwrap(), *highest.unwrap());
    assert!(lowest >= 30 && highest <= 90, "{lowest} to {highest}");
    assert!(highest - lowest >= 25, "{lowest} to {highest}");
    assert!(
        climbs * 4 < steps,
        "{climbs} of {steps} steps change height"
    );
}

#[test]
fn land_has_soil_plants_and_underground_seams() {
    let mut world = World::new(5);
    let mut counts: HashMap<String, u32> = HashMap::new();
    for z in 200..328 {
        for x in 200..328 {
            let ground = world.ground(x, z);
            if world.block(x, ground, z).ends_with("_deposit") {
                continue;
            }
            assert_eq!(world.block(x, ground, z), "grass");
            assert_eq!(world.block(x, ground - 1, z), "dirt");
            for y in 0..ground + 2 {
                *counts.entry(world.block(x, y, z).to_owned()).or_default() += 1;
            }
        }
    }
    let rock = counts["rock"];
    for seam in ["coal_seam", "ore_vein"] {
        let count = counts[seam];
        assert!(
            count * 200 > rock && count * 10 < rock,
            "{seam}: {count} of {rock}"
        );
    }
    assert!(counts["fiber_plant"] > 100);
}

#[test]
fn the_lowest_layer_is_a_block_of_its_own() {
    for seed in [0, 5, 42] {
        let mut world = World::new(seed);
        // The corners of the world, and land in the middle across chunk edges.
        for (start_x, start_z) in [(0, 0), (2016, 0), (0, 2016), (2016, 2016), (1000, 1000)] {
            for z in start_z..start_z + 32 {
                for x in start_x..start_x + 32 {
                    let place = format!("seed {seed} at {x}, {z}");
                    assert_eq!(world.block(x, 0, z), "bedrock", "{place}");
                    for y in 1..128 {
                        assert_ne!(world.block(x, y, z), "bedrock", "{place}, {y} up");
                    }
                }
            }
        }
    }
}

/// Layers of leaves: the height above the top of the trunk, the middle from there, and the
/// square of the radius.
type Crown = &'static [(i32, [i32; 2], i32)];

const CROWNS: [Crown; 5] = [
    &[(-1, [0, 0], 5), (0, [0, 0], 5), (1, [1, 0], 2)],
    &[
        (-1, [0, 0], 2),
        (0, [0, 0], 5),
        (1, [0, 0], 4),
        (2, [1, 0], 1),
    ],
    &[(-1, [0, 0], 2), (0, [0, 0], 10), (1, [1, 0], 4)],
    &[
        (-1, [1, 0], 4),
        (0, [1, 0], 5),
        (1, [1, 0], 2),
        (1, [0, 1], 1),
    ],
    &[(-1, [0, 0], 2), (0, [0, 0], 4), (1, [0, 0], 1)],
];

/// A place after one of the 8 ways to turn and mirror a crown.
fn turned([x, z]: [i32; 2], turn: u32) -> [i32; 2] {
    let [x, z] = if turn & 1 == 0 { [x, z] } else { [z, x] };
    let sign = |bit| if turn & bit == 0 { 1 } else { -1 };
    [x * sign(2), z * sign(4)]
}

/// The places in a layer of leaves, from the trunk.
fn layer([middle_x, middle_z]: [i32; 2], radius_squared: i32) -> impl Iterator<Item = [i32; 2]> {
    (-4..=4)
        .flat_map(|z| (-4..=4).map(move |x| [x, z]))
        .filter(move |[x, z]| (x - middle_x).pow(2) + (z - middle_z).pow(2) <= radius_squared)
}

#[test]
fn trees_are_complete_across_chunk_edges() {
    let mut world = World::new(5);
    let (mut trees, mut crossing) = (0, 0);
    let mut crowns = HashSet::new();
    for tree_z in 300..428 {
        for tree_x in 300..428 {
            let ground = world.ground(tree_x, tree_z);
            if world.block(tree_x, ground + 1, tree_z) != "log" {
                continue;
            }
            let trunk = (1..).take_while(|i| world.block(tree_x, ground + i, tree_z) == "log");
            let trunk = trunk.count() as u32;
            assert!(
                (4..=6).contains(&trunk),
                "trunk of {trunk} at {tree_x}, {tree_z}"
            );

            // Every tree has all leaves of one crown, turned in some way.
            let top = ground + trunk;
            let mut leaves = |[x, y, z]: [i32; 3]| {
                let [x, z] = [(tree_x, x), (tree_z, z)].map(|(at, by)| at.wrapping_add_signed(by));
                ["log", "leaves"].contains(&world.block(x, top.wrapping_add_signed(y), z))
            };
            let whole = CROWNS.iter().position(|crown| {
                (0..8).any(|turn| {
                    crown.iter().all(|&(y, middle, radius_squared)| {
                        layer(turned(middle, turn), radius_squared).all(|[x, z]| leaves([x, y, z]))
                    })
                })
            });
            let Some(crown) = whole else {
                panic!("the tree at {tree_x}, {tree_z} has no whole crown");
            };
            crowns.insert(crown);
            trees += 1;
            let crosses = |at: u32| at % 32 < 3 || at % 32 >= 29;
            crossing += u32::from(crosses(tree_x) || crosses(tree_z));
        }
    }
    assert!(
        trees > 20 && crossing > 5,
        "{trees} trees, {crossing} crossing"
    );
    assert_eq!(crowns.len(), CROWNS.len(), "only {crowns:?}");
}

#[test]
fn leaves_stay_close_to_a_trunk() {
    let mut world = World::new(5);
    let mut leaves = 0;
    for z in 300..364 {
        for x in 300..364 {
            for y in 32..100 {
                if world.block(x, y, z) != "leaves" {
                    continue;
                }
                leaves += 1;
                // The top of a trunk at most 3 away sideways, 1 above and 2 below.
                let is_top = |world: &mut World, x, y, z| {
                    world.block(x, y, z) == "log" && world.block(x, y + 1, z) != "log"
                };
                let near = (z - 3..=z + 3)
                    .flat_map(|z| (x - 3..=x + 3).map(move |x| (x, z)))
                    .any(|(x, z)| (y - 2..=y + 1).any(|y| is_top(&mut world, x, y, z)));
                assert!(near, "leaves at {x}, {y}, {z} have no trunk");
            }
        }
    }
    assert!(leaves > 200, "{leaves}");
}

#[test]
fn no_quarter_of_the_world_is_rich_in_every_resource() {
    let numbers = numbers();
    for seed in 0..300 {
        let generator = generator(seed);
        let spawn = generator.spawn();
        let mut counts: HashMap<(&str, u32), u32> = HashMap::new();
        let mut plots = HashSet::new();
        for deposit in generator.deposits() {
            let plot = deposit.plot();
            assert!(plots.insert(plot), "seed {seed}: two deposits in {plot:?}");
            let quadrant = plot.x() / 32 + plot.z() / 32 * 2;
            let id = numbers.id(deposit.block()).unwrap();
            *counts.entry((id, quadrant)).or_default() += 1;

            for z in plot.z() * 32..plot.z() * 32 + 32 {
                for x in plot.x() * 32..plot.x() * 32 + 32 {
                    let distance_squared =
                        x.abs_diff(spawn.x()).pow(2) + z.abs_diff(spawn.z()).pow(2);
                    assert!(!deposit.covers(x, z) || distance_squared >= 64 * 64);
                }
            }
        }
        let count = |id, quadrant| counts.get(&(id, quadrant)).copied().unwrap_or(0);
        for id in DEPOSITS {
            let total: u32 = (0..4).map(|quadrant| count(id, quadrant)).sum();
            assert_eq!(total, 12, "seed {seed}: {id}");
        }
        for quadrant in 0..4 {
            assert!(
                DEPOSITS.iter().any(|id| count(id, quadrant) <= 1),
                "seed {seed}: quadrant {quadrant} has everything"
            );
        }
    }
}

#[test]
fn deposits_are_visible_patches_inside_one_plot() {
    let mut world = World::new(9);
    for deposit in world.generator.deposits().to_vec() {
        let id = world.numbers.id(deposit.block()).unwrap().to_owned();
        let (start_x, start_z) = (deposit.plot().x() * 32, deposit.plot().z() * 32);
        let mut columns = Vec::new();
        // The neighboring plots too, to see that the patch does not leave its plot.
        for z in start_z.saturating_sub(32)..(start_z + 64).min(2048) {
            for x in start_x.saturating_sub(32)..(start_x + 64).min(2048) {
                let ground = world.ground(x, z);
                let depth = (0..=ground)
                    .rev()
                    .take_while(|&y| world.block(x, y, z) == id)
                    .count();
                let in_plot = x / 32 == start_x / 32 && z / 32 == start_z / 32;
                if depth > 0 && in_plot {
                    assert_eq!(depth, 3);
                    assert_eq!(world.block(x, ground + 1, z), "", "covered at {x}, {z}");
                    columns.push((x, z));
                }
                assert_eq!(in_plot && depth > 0, deposit.covers(x, z));
            }
        }
        let width = |values: Vec<u32>| values.iter().max().unwrap() - values.iter().min().unwrap();
        assert_eq!(width(columns.iter().map(|c| c.0).collect()), 7);
        assert_eq!(width(columns.iter().map(|c| c.1).collect()), 7);
    }
}

#[test]
fn spawn_is_on_solid_open_ground() {
    let catalog = catalog();
    for seed in 0..20 {
        let mut world = World::new(seed);
        let spawn = world.generator.spawn();
        let (x, y, z) = (spawn.x(), spawn.y(), spawn.z());
        let below = world.block(x, y - 1, z).to_owned();
        let block = catalog.item(&below).unwrap().block.as_ref();
        assert!(block.unwrap().solid, "seed {seed}: standing on {below}");
        for z in z - 2..=z + 2 {
            for x in x - 2..=x + 2 {
                assert!(world.ground(x, z).abs_diff(y - 1) <= 1, "seed {seed}");
                for y in y + 1..128 {
                    assert_eq!(world.block(x, y, z), "", "seed {seed}");
                }
            }
        }
        assert_eq!(world.block(x, y, z), "", "seed {seed}");
    }
}

fn parse_with(from: &str, to: &str) -> SettingsError {
    assert!(WORLDGEN.contains(from), "\"{from}\" is not in the file");
    Settings::parse(&WORLDGEN.replacen(from, to, 1), &catalog()).unwrap_err()
}

#[test]
fn rejects_settings_with_wrong_blocks() {
    let error = parse_with("rock = \"rock\"", "rock = \"cheese\"");
    assert!(matches!(error, SettingsError::NotABlock(id) if id == "cheese"));
    // An item, but not one that can be placed.
    let error = parse_with("\"coal_seam\"", "\"coal\"");
    assert!(matches!(error, SettingsError::NotABlock(id) if id == "coal"));
    let error = parse_with("\"grass\"", "\"fiber_plant\"");
    assert!(matches!(error, SettingsError::GroundNotSolid(id) if id == "fiber_plant"));
    let error = parse_with("\"bedrock\"", "\"fiber_plant\"");
    assert!(matches!(error, SettingsError::GroundNotSolid(id) if id == "fiber_plant"));
    let error = parse_with("\"ore_deposit\"", "\"wood_deposit\"");
    assert!(matches!(error, SettingsError::DuplicateDeposit(id) if id == "wood_deposit"));
}

#[test]
fn rejects_settings_out_of_range() {
    let cases = [
        ("base_height = 30", "base_height = 3"),
        ("base_height = 30", "base_height = 100"),
        ("size = 16", "size = 0"),
        ("percent = 2\n", "percent = 101\n"),
        ("spacing = 12", "spacing = 0"),
        ("spacing = 8", "spacing = 0"),
        ("radius = 2", "radius = 0"),
        ("width = 8", "width = 33"),
        ("width = 8", "width = 0"),
        ("count = 12", "count = 255"),
    ];
    for (from, to) in cases {
        let error = parse_with(from, to);
        assert!(
            matches!(error, SettingsError::OutOfRange(_)),
            "{to}: {error}"
        );
    }
    let error = parse_with("depth = 3\n", "depth = 3\nshape = \"round\"\n");
    assert!(matches!(error, SettingsError::Syntax(_)));
}

/// Only meaningful in a release build:
/// `cargo test -p game-core --release --test worldgen -- --ignored --nocapture`
#[test]
#[ignore = "measures speed, so it needs a release build and an idle machine"]
fn generation_is_fast() {
    let start = Instant::now();
    let generator = generator(1);
    let setup = start.elapsed();

    let (mut total, mut slowest) = (Duration::ZERO, Duration::ZERO);
    let chunks = (0..4096).map(|i| ChunkPos::new(i % 32 * 2, i / 1024, i / 32 % 32 * 2).unwrap());
    for pos in chunks {
        let start = Instant::now();
        std::hint::black_box(generator.chunk(pos));
        let elapsed = start.elapsed();
        total += elapsed;
        slowest = slowest.max(elapsed);
    }
    let average = total / 4096;
    println!("setup {setup:?}, chunk average {average:?}, slowest {slowest:?}");
    assert!(setup < Duration::from_secs(1));
    assert!(average < Duration::from_millis(5));
}
