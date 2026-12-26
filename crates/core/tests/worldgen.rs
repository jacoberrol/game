use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use game_core::catalog::{AIR, Catalog, ITEMS, ItemNumbers};
use game_core::chunk::Chunk;
use game_core::position::{BlockPos, ChunkPos, LocalPos, PlotPos};
use game_core::worldgen::{Forest, MissingNumber, Settings, SettingsError, WorldGenerator};

const WORLDGEN: &str = include_str!("../../../data/worldgen.toml");

const DEPOSITS: [&str; 3] = ["ore_deposit", "fiber_deposit", "coal_deposit"];

fn catalog() -> Catalog {
    Catalog::parse(&ITEMS).unwrap()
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
    let deposits = generator.deposits().iter().map(|deposit| deposit.plot());
    let forests = generator.forests().iter().flat_map(Forest::plots);
    let resource_chunks = (deposits.chain(forests))
        .map(|plot| ChunkPos::new(plot.x() as i32, 1, plot.z() as i32).unwrap());
    // FNV-1a over the compact form of all chunks.
    let checksum = sample_chunks()
        .into_iter()
        .chain(resource_chunks)
        .flat_map(|pos| generator.chunk(pos).encode())
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    assert_eq!(checksum, 461_273_016_261_322_121);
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
        for forest in generator.forests() {
            assert_eq!(forest.plots().count(), 4);
            let first = forest.plots().next().unwrap();
            let quadrant = first.x() / 32 + first.z() / 32 * 2;
            *counts.entry(("forest", quadrant)).or_default() += 1;
            for plot in forest.plots() {
                assert!(plots.insert(plot), "seed {seed}: two resources in {plot:?}");
                assert_eq!(plot.x() / 32 + plot.z() / 32 * 2, quadrant);
                let away =
                    |plot: u32, at: u32| at.abs_diff(at.clamp(plot * 32, plot * 32 + 31)).pow(2);
                assert!(away(plot.x(), spawn.x()) + away(plot.z(), spawn.z()) >= 64 * 64);
            }
        }
        let count = |id, quadrant| counts.get(&(id, quadrant)).copied().unwrap_or(0);
        let resources = || DEPOSITS.into_iter().chain(["forest"]);
        for id in resources() {
            let total: u32 = (0..4).map(|quadrant| count(id, quadrant)).sum();
            assert_eq!(total, 12, "seed {seed}: {id}");
        }
        for quadrant in 0..4 {
            assert!(
                resources().any(|id| count(id, quadrant) == 0),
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

fn at(x: u32, y: u32, z: u32) -> BlockPos {
    BlockPos::new(x as i32, y as i32, z as i32).unwrap()
}

/// Every trunk in some plots, by the place of its lowest block.
fn trunks(world: &mut World, plots: impl Iterator<Item = PlotPos>) -> Vec<[u32; 3]> {
    let mut trunks = Vec::new();
    for plot in plots {
        for (x, z) in (0..32).flat_map(|z| (0..32).map(move |x| (x, z))) {
            let (x, z) = (plot.x() * 32 + x, plot.z() * 32 + z);
            let above = world.ground(x, z) + 1;
            if world.block(x, above, z) == "log" {
                trunks.push([x, above, z]);
            }
        }
    }
    trunks
}

#[test]
fn every_plot_of_a_forest_has_many_trees_and_other_land_has_few() {
    let mut world = World::new(9);
    let forests = world.generator.forests().to_vec();
    let of_forests: HashSet<_> = forests.iter().flat_map(Forest::plots).collect();
    for forest in &forests {
        for plot in forest.plots() {
            let trees = trunks(&mut world, [plot].into_iter());
            assert!(
                (20..=50).contains(&trees.len()),
                "{plot:?}: {}",
                trees.len()
            );
            for [x, y, z] in trees {
                let tree = world.generator.forest_tree(at(x, y, z)).unwrap();
                let first = tree.logs().next().unwrap();
                assert_eq!([first.x(), first.y(), first.z()], [x, y, z]);
                assert!(tree.logs().all(|pos| world.block(x, pos.y(), z) == "log"));
            }
        }
    }
    let others = (0..64).map(|i| PlotPos::new(20 + i % 8, 20 + i / 8).unwrap());
    let others: Vec<_> = others.filter(|plot| !of_forests.contains(plot)).collect();
    let trees = trunks(&mut world, others.iter().copied());
    let average = trees.len() as f64 / others.len() as f64;
    assert!((2.0..6.0).contains(&average), "{average}");
    let of_forest = |&[x, y, z]: &[u32; 3]| world.generator.forest_tree(at(x, y, z)).is_some();
    assert!(!trees.iter().any(of_forest));
}

#[test]
fn players_can_walk_through_a_forest() {
    let mut world = World::new(9);
    for forest in world.generator.forests().to_vec() {
        // Where someone can stand, and how high.
        let mut open = HashMap::new();
        for plot in forest.plots() {
            for (x, z) in (0..32).flat_map(|z| (0..32).map(move |x| (x, z))) {
                let (x, z) = (plot.x() * 32 + x, plot.z() * 32 + z);
                let ground = world.ground(x, z);
                let room = |world: &mut World, up| {
                    ["", "fiber_plant"].contains(&world.block(x, ground + up, z))
                };
                if room(&mut world, 1) && room(&mut world, 2) {
                    open.insert((x, z), (ground, room(&mut world, 3)));
                }
            }
        }
        let columns = open.len();
        let mut reached = 0;
        let start = forest.plots().next().unwrap();
        let mut next = vec![(start.x() * 32, start.z() * 32)];
        let mut left = open.clone();
        left.remove(&next[0]);
        while let Some((x, z)) = next.pop() {
            reached += 1;
            let (ground, can_jump) = open[&(x, z)];
            for at in [(x + 1, z), (x - 1, z), (x, z + 1), (x, z - 1)] {
                let can_go = |&(there, _): &(u32, bool)| there <= ground + u32::from(can_jump);
                if left.get(&at).is_some_and(can_go) {
                    left.remove(&at);
                    next.push(at);
                }
            }
        }
        assert!(reached * 100 > 64 * 64 * 90, "{reached} of {columns}");
    }
}

/// A forest of which a part was cut, and the blocks there.
struct Cut {
    world: World,
    /// What differs from the generated world.
    changed: HashMap<BlockPos, u16>,
}

impl Cut {
    fn block(&mut self, pos: BlockPos) -> u16 {
        if let Some(&block) = self.changed.get(&pos) {
            return block;
        }
        let id = self.world.block(pos.x(), pos.y(), pos.z()).to_owned();
        self.world.numbers.number(&id).unwrap_or(AIR)
    }

    /// Lets the tree grow whose trunk starts at `first`, and returns whether it did.
    fn grow(&mut self, first: BlockPos) -> bool {
        let tree = self.world.generator.forest_tree(first).unwrap();
        let (x, z) = (first.x(), first.z());
        let around = |at: u32| at as i32 - 8..=at as i32 + 8;
        let mut blocks = HashMap::new();
        for y in first.y() as i32 - 3..first.y() as i32 + 12 {
            for (x, z) in around(z).flat_map(|z| around(x).map(move |x| (x, z))) {
                if let Some(pos) = BlockPos::new(x, y, z) {
                    blocks.insert(pos, self.block(pos));
                }
            }
        }
        let grown = (self.world.generator).regrow(&tree, |pos| blocks.get(&pos).copied());
        let grows = grown.is_some();
        self.changed.extend(grown.into_iter().flatten());
        grows
    }

    fn remove(&mut self, blocks: &[BlockPos]) {
        self.changed.extend(blocks.iter().map(|&pos| (pos, AIR)));
    }

    /// Whether everything is again as it was generated, apart from `but`.
    fn is_whole_but(&mut self, but: &[BlockPos]) -> bool {
        let changed = self.changed.clone();
        self.changed.clear();
        let same =
            (changed.iter()).all(|(pos, &block)| but.contains(pos) || self.block(*pos) == block);
        self.changed = changed;
        same
    }
}

fn beside(pos: BlockPos, x: i32, y: i32, z: i32) -> BlockPos {
    let [at_x, at_y, at_z] = [pos.x(), pos.y(), pos.z()].map(|at| at as i32);
    BlockPos::new(at_x + x, at_y + y, at_z + z).unwrap()
}

/// All places with logs or leaves around a tree.
fn wood_around(cut: &mut Cut, first: BlockPos, reach: i32) -> Vec<BlockPos> {
    let sides = (-reach..=reach).flat_map(|z| (-reach..=reach).map(move |x| (x, z)));
    let places = sides.flat_map(|(x, z)| (-2..10).map(move |y| beside(first, x, y, z)));
    places
        .filter(|pos| ["log", "leaves"].contains(&cut.world.block(pos.x(), pos.y(), pos.z())))
        .collect()
}

#[test]
fn a_cut_forest_grows_back_as_it_was_in_any_order() {
    let mut cut = Cut {
        world: World::new(9),
        changed: HashMap::new(),
    };
    let forest = cut.world.generator.forests()[0].clone();
    let trees = trunks(&mut cut.world, forest.plots());
    for backwards in [false, true] {
        let mut all = Vec::new();
        for &[x, y, z] in &trees {
            let first = at(x, y, z);
            all.extend(wood_around(&mut cut, first, 3));
        }
        // Some leaves are left over, which stay where they are.
        all.retain(|pos| pos.x() % 5 > 0 || cut.world.block(pos.x(), pos.y(), pos.z()) == "log");
        cut.remove(&all);
        assert!(!cut.is_whole_but(&[]));
        let mut order = trees.clone();
        if backwards {
            order.reverse();
        }
        for [x, y, z] in order {
            assert!(cut.grow(at(x, y, z)), "{x}, {z}");
        }
        assert!(cut.is_whole_but(&[]));
    }
}

#[test]
fn a_tree_grows_only_where_nothing_was_built() {
    let mut cut = Cut {
        world: World::new(9),
        changed: HashMap::new(),
    };
    let forest = cut.world.generator.forests()[0].clone();
    let trees = trunks(&mut cut.world, forest.plots());
    let [stone, log, dirt] =
        ["stone_brick", "log", "dirt"].map(|id| cut.world.numbers.number(id).unwrap());
    let [x, y, z] = trees[trees.len() / 2];
    let first = at(x, y, z);
    let tree = cut.world.generator.forest_tree(first).unwrap();
    let trunk: Vec<_> = tree.logs().collect();
    let top = trunk[trunk.len() - 1];
    // Every crown has leaves on all four sides of the top.
    let (leaf, beyond) = (beside(top, 1, 0, 0), beside(top, 0, 4, 0));

    for (place, block, grows) in [
        // Nothing but the trunk is gone.
        (first, AIR, true),
        // In the trunk, in the leaves, beside the trunk, and in the ground beside it.
        (first, stone, false),
        (top, log, false),
        (leaf, stone, false),
        (beside(first, 1, 0, 1), stone, false),
        (beside(first, 1, -1, 0), stone, false),
        // The ground below the trunk is gone, or was filled up.
        (beside(first, 0, -1, 0), AIR, false),
        (beside(first, 0, -1, 0), dirt, false),
        // The ground beside it is gone, which is no building.
        (beside(first, 1, -1, 0), AIR, true),
        // Far enough above.
        (beyond, stone, true),
    ] {
        cut.changed.clear();
        cut.remove(&trunk);
        cut.changed.insert(place, block);
        let before = cut.changed.clone();
        assert_eq!(cut.grow(first), grows, "{block} at {place:?}");
        if grows {
            let but = if trunk.contains(&place) {
                vec![]
            } else {
                vec![place]
            };
            assert!(cut.is_whole_but(&but));
            assert!(but.iter().all(|pos| cut.changed[pos] == block));
        } else {
            assert_eq!(cut.changed, before);
        }
    }
    // The trunk is still there, or the land is not loaded.
    cut.changed.clear();
    assert!(!cut.grow(first));
    assert!(cut.world.generator.regrow(&tree, |_| None).is_none());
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
    let error = parse_with("\"ore_deposit\"", "\"coal_deposit\"");
    assert!(matches!(error, SettingsError::DuplicateDeposit(id) if id == "coal_deposit"));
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
        ("spacing = 4", "spacing = 3"),
        ("percent = 62", "percent = 101"),
        ("plots = 2", "plots = 0"),
        ("plots = 2", "plots = 5"),
        ("count = 12", "count = 60"),
        ("    { block = \"ore_deposit\", count = 12 },\n", ""),
        ("radius = 2", "radius = 0"),
        ("width = 8", "width = 33"),
        ("width = 8", "width = 0"),
        ("\", count = 12", "\", count = 255"),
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
