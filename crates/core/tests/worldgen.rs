use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use game_core::block::{BlockState, Facing};
use game_core::catalog::{AIR, Catalog, ITEMS, ItemNumbers};
use game_core::chunk::Chunk;
use game_core::position::{BlockPos, ChunkPos, LocalPos, PlotPos};
use game_core::worldgen::{Forest, MissingNumber, Settings, SettingsError, WorldGenerator};

const WORLDGEN: &str = include_str!("../../../data/worldgen.toml");

const DEPOSITS: [&str; 2] = ["ore_deposit", "coal_deposit"];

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

    fn value(&mut self, pos: BlockPos) -> u16 {
        let chunk =
            (self.chunks.entry(pos.chunk())).or_insert_with(|| self.generator.chunk(pos.chunk()));
        chunk.get(pos.local())
    }

    /// The block's ID, or "" for air.
    fn block(&mut self, x: u32, y: u32, z: u32) -> &str {
        match self.value(at(x, y, z)) {
            AIR => "",
            value => self.numbers.id(BlockState::of(value).number).unwrap(),
        }
    }

    /// The way that a branch at this place grows, if there is one.
    fn branch(&mut self, pos: BlockPos) -> Option<Facing> {
        let is_wood = self.block(pos.x(), pos.y(), pos.z()) == "log";
        let state = BlockState::of(self.value(pos));
        (is_wood && state.open).then_some(state.facing)
    }

    /// How many blocks of a trunk are above each other from here.
    fn trunk_height(&mut self, [x, y, z]: [u32; 3]) -> u32 {
        let is_trunk =
            |y: &u32| self.block(x, *y, z) == "log" && self.branch(at(x, *y, z)).is_none();
        (y..).take_while(is_trunk).count() as u32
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
    let forests = generator.forests().iter().flat_map(plots_of);
    let herds = generator.herds().iter().copied();
    let resource_chunks = (deposits.chain(herds).chain(forests))
        .map(|plot| ChunkPos::new(plot.x() as i32, 1, plot.z() as i32).unwrap());
    // FNV-1a over the compact form of all chunks.
    let checksum = sample_chunks()
        .into_iter()
        .chain(resource_chunks)
        .flat_map(|pos| generator.chunk(pos).encode())
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    assert_eq!(checksum, 1_765_948_055_606_865_670);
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
    let id = |numbers: &ItemNumbers, block| {
        let state = BlockState::of(block);
        let id = numbers.id(state.number).map(str::to_owned);
        (id, state.facing, state.open)
    };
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
        let count = counts[seam] + counts[&format!("rich_{seam}")];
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

/// Every plot that a forest is on.
fn plots_of(forest: &Forest) -> Vec<PlotPos> {
    let [x, z] = forest.middle();
    let around = |at: u32| (at - forest.reach()) / 32..=(at + forest.reach()) / 32;
    let plots = around(z).flat_map(|z| around(x).map(move |x| (x, z)));
    let is_on = |&(x, z): &(u32, u32)| {
        (0..32 * 32).any(|i| forest.covers(x * 32 + i % 32, z * 32 + i / 32))
    };
    let plots = plots.filter(is_on);
    plots
        .map(|(x, z)| PlotPos::new(x as i32, z as i32).unwrap())
        .collect()
}

/// Every plot of the first forest, or some land with only single trees.
fn plots_with_trees(world: &World, in_forest: bool) -> Vec<PlotPos> {
    let forests = world.generator.forests();
    if in_forest {
        return plots_of(&forests[0]);
    }
    let of_forests: HashSet<_> = forests.iter().flat_map(plots_of).collect();
    let plots = (0..64).map(|i| PlotPos::new(8 + i % 8, 8 + i / 8).unwrap());
    plots.filter(|plot| !of_forests.contains(plot)).collect()
}

#[test]
fn trees_have_many_sizes_and_are_smaller_outside_of_forests() {
    let mut world = World::new(5);
    let shares = [false, true].map(|in_forest| {
        let plots = plots_with_trees(&world, in_forest);
        let trees = trunks(&mut world, plots.into_iter());
        let heights = trees.iter().map(|&tree| world.trunk_height(tree));
        let heights: Vec<_> = heights.collect();
        assert!(heights.iter().all(|height| (4..=20).contains(height)));
        let share = |low, high| {
            let sizes = heights.iter().filter(|h| (low..=high).contains(*h));
            sizes.count() as f64 / heights.len() as f64
        };
        [share(0, 6), share(7, 11), share(12, 20)]
    });
    for sizes in shares {
        assert!(sizes.iter().all(|share| *share > 0.01), "{shares:?}");
        assert!(sizes[2] < 0.15, "{shares:?}");
    }
    assert!(shares[0][0] > shares[1][0] + 0.1, "{shares:?}");
}

/// Follows a branch back to its trunk. Returns the place there and how many chunk borders are
/// between.
fn trunk_of_branch(world: &mut World, end: BlockPos) -> (BlockPos, u32) {
    let mut pos = end;
    let mut borders = 0;
    for _ in 0..12 {
        let Some(facing) = world.branch(pos) else {
            return (pos, borders);
        };
        let [x, _, z] = facing.direction();
        let before = [-1, 0].map(|up| beside(pos, -x, up, -z));
        let mut before = before.into_iter();
        let before = before.find(|at| world.block(at.x(), at.y(), at.z()) == "log");
        let before = before.unwrap_or_else(|| panic!("nothing holds the branch at {end:?}"));
        borders += u32::from(before.chunk() != pos.chunk());
        pos = before;
    }
    panic!("the branch at {end:?} is too long");
}

#[test]
fn branches_grow_out_of_trunks_and_carry_leaves() {
    let mut world = World::new(5);
    for in_forest in [false, true] {
        let (mut ends, mut low, mut borders) = (0, 0, 0);
        for plot in plots_with_trees(&world, in_forest) {
            let places = (0..32).flat_map(|z| (0..32).map(move |x| (x, z)));
            for (x, z) in places.map(|(x, z)| (plot.x() * 32 + x, plot.z() * 32 + z)) {
                let ground = world.ground(x, z);
                for end in (ground + 1..ground + 24).map(|y| at(x, y, z)) {
                    if world.branch(end).is_none() {
                        continue;
                    }
                    let (start, crossed) = trunk_of_branch(&mut world, end);
                    borders += crossed;
                    let up = start.y() - world.ground(start.x(), start.z());
                    assert!(up >= 3, "{end:?} starts {up} above the ground");
                    let above = world.trunk_height([start.x(), start.y(), start.z()]);
                    low += u32::from(up < above);

                    let goes_on = Facing::ALL.iter().any(|&next| {
                        let [x, _, z] = next.direction();
                        [0, 1]
                            .iter()
                            .any(|&up| world.branch(beside(end, x, up, z)) == Some(next))
                    });
                    if goes_on {
                        continue;
                    }
                    ends += 1;
                    for [x, y, z] in [[1, 0, 0], [-1, 0, 0], [0, 0, 1], [0, 0, -1], [0, 1, 0]] {
                        let there = beside(end, x, y, z);
                        let block = world.block(there.x(), there.y(), there.z());
                        let is_covered = ["log", "leaves"].contains(&block);
                        assert!(is_covered || there.y() <= world.ground(there.x(), there.z()));
                    }
                }
            }
        }
        assert!(ends > 40 && low > 20, "{ends} branches, {low} low");
        assert!(borders > 5, "{borders}");
    }
}

#[test]
fn leaves_stay_close_to_wood() {
    let mut world = World::new(5);
    let mut leaves = 0;
    for (z, x) in (300..364).flat_map(|z| (300..364).map(move |x| (z, x))) {
        for y in 32..110 {
            if world.block(x, y, z) != "leaves" {
                continue;
            }
            leaves += 1;
            let mut near =
                (-3..=3).flat_map(|y| (-5..=5).flat_map(move |z| (-5..=5).map(move |x| [x, y, z])));
            let near = near.any(|[by_x, by_y, by_z]| {
                let there = beside(at(x, y, z), by_x, by_y, by_z);
                world.block(there.x(), there.y(), there.z()) == "log"
            });
            assert!(near, "leaves at {x}, {y}, {z} have no wood");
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
        for (i, plot) in generator.herds().iter().enumerate() {
            assert!(plots.insert(*plot), "seed {seed}: a herd at a deposit");
            let quadrant = plot.x() / 32 + plot.z() / 32 * 2;
            // The one near spawn can be anywhere.
            if i > 0 {
                *counts.entry(("herd", quadrant)).or_default() += 1;
            }
            let [x, z] = [plot.x(), plot.z()].map(|plot| plot * 32);
            let columns = (0..32 * 32).map(|i| (x + i % 32, z + i / 32));
            let in_forest = columns.filter(|&(x, z)| {
                let mut forests = generator.forests().iter();
                forests.any(|forest| forest.covers(x, z))
            });
            let in_forest = in_forest.count();
            assert!(
                in_forest < 100,
                "seed {seed}: {in_forest} blocks in a forest"
            );
        }
        for (i, forest) in generator.forests().iter().enumerate() {
            let ([x, z], reach) = (forest.middle(), forest.reach());
            let quadrant = x / 1024 + z / 1024 * 2;
            // The one near spawn can be anywhere.
            if i > 0 {
                *counts.entry(("forest", quadrant)).or_default() += 1;
                for (x, z) in [(x - reach, z - reach), (x + reach, z + reach)] {
                    assert_eq!(x / 1024 + z / 1024 * 2, quadrant, "seed {seed}");
                }
            }
            let distance = f64::from(x.abs_diff(spawn.x())).hypot(z.abs_diff(spawn.z()).into());
            assert!(distance >= f64::from(64 + reach), "seed {seed}: {distance}");
            for deposit in generator.deposits() {
                let [x, z] = [deposit.plot().x(), deposit.plot().z()].map(|plot| plot * 32);
                let mut columns = (0..32 * 32).map(|i| (x + i % 32, z + i / 32));
                let hidden = columns.find(|&(x, z)| deposit.covers(x, z) && forest.covers(x, z));
                assert!(hidden.is_none(), "seed {seed}: a deposit in a forest");
            }
        }
        let count = |id, quadrant| counts.get(&(id, quadrant)).copied().unwrap_or(0);
        let resources = || DEPOSITS.into_iter().chain(["herd", "forest"]);
        assert_eq!(generator.herds().len(), 12, "seed {seed}");
        for id in DEPOSITS {
            let total: u32 = (0..4).map(|quadrant| count(id, quadrant)).sum();
            assert_eq!(total, 12, "seed {seed}: {id}");
        }
        for id in ["herd", "forest"] {
            let empty = (0..4).filter(|&quadrant| count(id, quadrant) == 0);
            assert_eq!(empty.count(), 1, "seed {seed}: quarters without a {id}");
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
fn a_forest_is_near_spawn_and_others_are_never_far() {
    for seed in 0..100 {
        let generator = generator(seed);
        let forests = generator.forests();
        assert_eq!(forests.len(), 30, "seed {seed}");
        let middles: Vec<_> = forests.iter().map(Forest::middle).collect();
        let distance = |[x, z]: [u32; 2], [other_x, other_z]: [u32; 2]| {
            f64::from(x.abs_diff(other_x)).hypot(f64::from(z.abs_diff(other_z)))
        };

        let spawn = [generator.spawn().x(), generator.spawn().z()];
        let is_near = |&middle: &[u32; 2]| (100.0..=200.0).contains(&distance(spawn, middle));
        assert!(middles.iter().any(is_near), "seed {seed}");

        for (i, &middle) in middles.iter().enumerate() {
            let mut others = middles[..i].iter();
            let apart = others.all(|&other| distance(middle, other) > 128.0);
            assert!(apart, "seed {seed}: two forests at {middle:?}");
        }

        // Places all over the quarters with forests.
        let quarter = |[x, z]: [u32; 2]| (x / 1024, z / 1024);
        let with_forests: HashSet<_> = middles[1..].iter().copied().map(quarter).collect();
        let places = (0..32 * 32).map(|i| [i % 32 * 64 + 32, i / 32 * 64 + 32]);
        let places: Vec<_> = (places.filter(|&at| with_forests.contains(&quarter(at)))).collect();
        let is_near = |&&at: &&[u32; 2]| middles.iter().any(|&m| distance(at, m) <= 250.0);
        let near = places.iter().filter(is_near).count();
        assert!(near * 100 >= places.len() * 85, "seed {seed}: {near}");

        // How much land each covers, as a part of the rectangle around it, and in plots.
        let mut parts = Vec::new();
        let sizes = forests.iter().map(|forest| {
            let ([x, z], reach) = (forest.middle(), forest.reach());
            let places = (z - reach..z + reach).step_by(4);
            let places =
                places.flat_map(|z| (x - reach..x + reach).step_by(4).map(move |x| (x, z)));
            let covered: Vec<_> = places.filter(|&(x, z)| forest.covers(x, z)).collect();
            let width =
                |values: Vec<u32>| values.iter().max().unwrap() - values.iter().min().unwrap() + 4;
            let width_x = width(covered.iter().map(|&(x, _)| x).collect());
            let width_z = width(covered.iter().map(|&(_, z)| z).collect());
            let area = covered.len() as f64 * 16.0;
            parts.push(area / f64::from(width_x * width_z));
            area / 1024.0
        });
        let sizes: Vec<_> = sizes.collect();
        // A square would fill it.
        let part = parts.iter().sum::<f64>() / 30.0;
        assert!(part < 0.75, "seed {seed}: {part}");
        assert!(
            sizes.iter().all(|size| (2.0..15.0).contains(size)),
            "{sizes:?}"
        );
        let large = sizes.iter().filter(|&&size| size > 6.5).count();
        assert!((3..=8).contains(&large), "seed {seed}: {sizes:?}");
    }
}

#[test]
fn a_herd_is_near_spawn_and_the_others_are_spread() {
    for seed in 0..100 {
        let generator = generator(seed);
        let spawn = [generator.spawn().x(), generator.spawn().z()];
        let distance = |[x, z]: [u32; 2], [other_x, other_z]: [u32; 2]| {
            f64::from(x.abs_diff(other_x)).hypot(f64::from(z.abs_diff(other_z)))
        };
        let herds = generator.herds().iter();
        let herds: Vec<_> = (herds.map(|plot| [plot.x() * 32 + 16, plot.z() * 32 + 16])).collect();
        let mut from_spawn: Vec<_> = herds.iter().map(|&herd| distance(herd, spawn)).collect();
        from_spawn.sort_by(f64::total_cmp);
        let near = from_spawn
            .iter()
            .filter(|away| (100.0..=200.0).contains(*away));
        assert!(near.count() >= 1, "seed {seed}: {from_spawn:?}");
        for (i, &herd) in herds.iter().enumerate() {
            let mut others = herds[..i].iter();
            let apart = others.all(|&other| distance(herd, other) > 200.0);
            assert!(apart, "seed {seed}: two herds at {herd:?}");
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
            // A thick trunk counts once.
            let mut is_trunk = |x, z| world.trunk_height([x, above + 1, z]) > 0;
            if is_trunk(x, z) && !is_trunk(x - 1, z) && !is_trunk(x, z - 1) {
                trunks.push([x, above, z]);
            }
        }
    }
    trunks
}

#[test]
fn a_forest_has_many_trees_and_other_land_has_few() {
    let mut world = World::new(9);
    let forests = world.generator.forests().to_vec();
    let of_forests: HashSet<_> = forests.iter().flat_map(plots_of).collect();
    for forest in &forests {
        let plots = plots_of(forest);
        let columns = |plot: &PlotPos| {
            let (x, z) = (plot.x() * 32, plot.z() * 32);
            let columns = (0..32 * 32).map(move |i| (x + i % 32, z + i / 32));
            columns.filter(|&(x, z)| forest.covers(x, z)).count()
        };
        let size = plots.iter().map(columns).sum::<usize>() as f64 / 1024.0;
        let trees = trunks(&mut world, plots.into_iter());
        let mut count = 0.0;
        for [x, y, z] in trees {
            let Some(tree) = world.generator.forest_tree(at(x, y, z)) else {
                continue;
            };
            count += 1.0;
            assert!(forest.covers(x, z));
            assert_eq!(tree.trunk()[0], at(x, y, z));
            let mut trunk = tree.trunk().iter();
            assert!(trunk.all(|pos| world.block(pos.x(), pos.y(), pos.z()) == "log"));
        }
        let trees = count / size;
        assert!((25.0..55.0).contains(&trees), "{trees} trees on a plot");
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
        let plots = plots_of(&forest);
        for plot in &plots {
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
        let all = plots.iter().flat_map(|plot| {
            let (x, z) = (plot.x() * 32, plot.z() * 32);
            (0..32 * 32).map(move |i| (x + i % 32, z + i / 32))
        });
        let size = all.filter(|&(x, z)| forest.covers(x, z)).count();
        let mut reached = 0;
        // From outside of the trees.
        let is_outside = |&&(x, z): &&(u32, u32)| !forest.covers(x, z);
        let mut next = vec![*open.keys().filter(is_outside).min().unwrap()];
        let mut left = open.clone();
        left.remove(&next[0]);
        while let Some((x, z)) = next.pop() {
            reached += usize::from(forest.covers(x, z));
            let (ground, can_jump) = open[&(x, z)];
            // The plots can be at the edge of the world.
            let (west, north) = (x.wrapping_sub(1), z.wrapping_sub(1));
            for at in [(x + 1, z), (west, z), (x, z + 1), (x, north)] {
                let can_go = |&(there, _): &(u32, bool)| there <= ground + u32::from(can_jump);
                if left.get(&at).is_some_and(can_go) {
                    left.remove(&at);
                    next.push(at);
                }
            }
        }
        assert!(reached * 100 > size * 90, "{reached} of {size}");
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
        self.world.value(pos)
    }

    /// Lets the tree grow whose trunk starts at `first`, and returns whether it did.
    fn grow(&mut self, first: BlockPos) -> bool {
        let generator = generator(9);
        let tree = generator.forest_tree(first).unwrap();
        let land = RefCell::new(&mut *self);
        let grown = generator.regrow(&tree, |pos| Some(land.borrow_mut().block(pos)));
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

/// The lowest place of each tree in the first forest, and all its blocks.
fn trees_of_forest(cut: &mut Cut) -> Vec<(BlockPos, HashMap<BlockPos, u16>)> {
    let forest = cut.world.generator.forests()[0].clone();
    let trees = trunks(&mut cut.world, plots_of(&forest).into_iter());
    let blocks_of = |[x, y, z]: [u32; 3]| {
        let first = at(x, y, z);
        // Single trees stand around it.
        let tree = cut.world.generator.forest_tree(first)?;
        cut.remove(tree.trunk());
        assert!(cut.grow(first));
        Some((first, std::mem::take(&mut cut.changed)))
    };
    trees.into_iter().filter_map(blocks_of).collect()
}

#[test]
fn a_cut_forest_grows_back_as_it_was_in_any_order() {
    let mut cut = Cut {
        world: World::new(9),
        changed: HashMap::new(),
    };
    let trees = trees_of_forest(&mut cut);
    for backwards in [false, true] {
        cut.changed.clear();
        // Some leaves and parts of branches are left over, which stay where they are.
        let all = trees.iter().flat_map(|(_, blocks)| blocks);
        let is_left = |pos: BlockPos, block| pos.x() % 5 == 0 && BlockState::of(block).open;
        let gone = all.filter(|&(&pos, &block)| !is_left(pos, block));
        let gone: Vec<_> = gone.map(|(&pos, _)| pos).collect();
        cut.remove(&gone);
        assert!(!cut.is_whole_but(&[]));
        let mut order: Vec<_> = trees.iter().map(|(first, _)| *first).collect();
        if backwards {
            order.reverse();
        }
        for first in order {
            assert!(cut.grow(first), "{first:?}");
        }
        assert!(cut.is_whole_but(&[]));
    }
}

#[test]
fn trees_of_a_forest_share_no_wood_and_each_has_leaves_of_one_kind() {
    let mut cut = Cut {
        world: World::new(9),
        changed: HashMap::new(),
    };
    let trees = trees_of_forest(&mut cut);
    let log = cut.world.numbers.number("log").unwrap();
    let (mut wood, mut kinds, mut most) = (HashSet::new(), HashSet::new(), 0);
    for (first, blocks) in trees {
        let mut own_wood = 0;
        let mut own_kinds = HashSet::new();
        for (pos, state) in (blocks.iter()).map(|(pos, &block)| (*pos, BlockState::of(block))) {
            if state.number == log {
                own_wood += 1;
                assert!(wood.insert(pos), "{first:?} shares {pos:?}");
            } else {
                own_kinds.insert(state);
            }
        }
        assert!(own_kinds.len() <= 1, "{first:?}: {own_kinds:?}");
        kinds.extend(own_kinds);
        most = most.max(own_wood);
    }
    assert!(kinds.len() > 1);
    // The thick trunk of an old tree and its branches.
    assert!(most > 65, "{most}");
}

#[test]
fn a_tree_grows_only_where_nothing_was_built() {
    let mut cut = Cut {
        world: World::new(9),
        changed: HashMap::new(),
    };
    let forest = cut.world.generator.forests()[0].clone();
    let trees = trunks(&mut cut.world, plots_of(&forest).into_iter());
    let [stone, log, dirt] =
        ["stone_brick", "log", "dirt"].map(|id| cut.world.numbers.number(id).unwrap());
    // One with a thin trunk.
    let mut trees = trees.into_iter();
    let [x, y, z] = trees
        .find(|&tree| cut.world.trunk_height(tree) == 6)
        .unwrap();
    let first = at(x, y, z);
    let tree = cut.world.generator.forest_tree(first).unwrap();
    let trunk = tree.trunk().to_vec();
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
        ("autumn_percent = 20", "autumn_percent = 101"),
        ("plots = [2,", "plots = [0,"),
        ("plots = [2,", "plots = [3,"),
        ("3]", "5]"),
        ("plots = [2, 2, 2, 2, 2, 3]", "plots = []"),
        ("count = 30", "count = 60"),
        ("    { block = \"ore_deposit\", count = 12 },\n", ""),
        ("radius = 2.0", "radius = 0.5"),
        ("depth = 0,", "depth = 1,"),
        ("depth = 14", "depth = 28"),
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

#[test]
fn seams_are_denser_and_richer_the_deeper_they_are() {
    let mut world = World::new(5);
    // How many of a thousand blocks are coal and ore, and how many of those are rich.
    let shares = [5..14, 17..25, 31..40].map(|depths| {
        let (mut all, mut found, mut rich) = (0, [0, 0], 0);
        for (x, z) in (200..328).flat_map(|z| (200..328).map(move |x| (x, z))) {
            let ground = world.ground(x, z);
            for y in depths.clone().filter_map(|depth| ground.checked_sub(depth)) {
                let id = world.block(x, y, z);
                all += 1;
                for (count, seam) in found.iter_mut().zip(["coal_seam", "ore_vein"]) {
                    *count += u32::from(id.ends_with(seam));
                }
                rich += u32::from(id.starts_with("rich_"));
            }
        }
        (found.map(|count| count * 1000 / all), rich)
    });
    for seam in 0..2 {
        let [near, middle, deep] = [0, 1, 2].map(|level| shares[level].0[seam]);
        assert!(near < middle && middle < deep, "{shares:?}");
    }
    assert!(shares[0].1 == 0 && shares[2].1 > 0, "{shares:?}");
}

/// What a player finds in a minute with bare hands, in tunnels that stay `depth` blocks below the
/// ground: ore, coal and stone. They dig all ore and coal that shows, and whatever is behind it.
fn mined_in_a_minute(world: &mut World, depth: u32) -> [f64; 3] {
    let catalog = catalog();
    let is_found = |id: &str| id.ends_with("ore_vein") || id.ends_with("coal_seam");
    let mut gained: HashMap<String, u32> = HashMap::new();
    let mut seconds = 0.0;
    for z in (60..2000).step_by(120) {
        let mut dug = HashSet::new();
        for x in 100..400 {
            let ground = world.ground(x, z);
            if ground < depth + 3 {
                continue;
            }
            let feet = at(x, ground - depth, z);
            let mut next = vec![(feet, true), (beside(feet, 0, 1, 0), true)];
            while let Some((pos, in_the_way)) = next.pop() {
                let id = world.block(pos.x(), pos.y(), pos.z()).to_owned();
                if id == "bedrock" || !(in_the_way || is_found(&id)) || !dug.insert(pos) {
                    continue;
                }
                let block = catalog.item(&id).and_then(|item| item.block.as_ref());
                if let Some(dig) = block.and_then(|block| block.dig.as_ref()) {
                    seconds += dig.seconds;
                    for (item, count) in &dig.gives {
                        *gained.entry(item.clone()).or_default() += count.get();
                    }
                }
                for [x, y, z] in [
                    [1, 0, 0],
                    [-1, 0, 0],
                    [0, 1, 0],
                    [0, -1, 0],
                    [0, 0, 1],
                    [0, 0, -1],
                ] {
                    next.push((beside(pos, x, y, z), false));
                }
            }
        }
    }
    ["ore", "coal", "stone"].map(|id| f64::from(gained[id]) * 60.0 / seconds)
}

#[test]
fn a_minute_of_digging_gives_more_the_deeper_it_is() {
    let mut world = World::new(5);
    let minutes = [6, 20, 34].map(|depth| mined_in_a_minute(&mut world, depth));
    for resource in 0..2 {
        let [near, middle, deep] = minutes.map(|minute| minute[resource]);
        assert!(middle > near * 1.5 && deep > middle * 1.3, "{minutes:.1?}");
        // Near the surface it is still worth it.
        assert!(near > 2.5 && deep < near * 6.0, "{minutes:.1?}");
    }
    // And there is more stone.
    assert!(minutes[0][2] > minutes[2][2], "{minutes:.1?}");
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
