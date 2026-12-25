//! Generates the world from a seed and the text of `data/worldgen.toml`.
//!
//! The result must be the same on every platform, so this uses only integers and basic
//! float arithmetic. Functions such as `sin` can differ between platforms.

use std::fmt;

use serde::Deserialize;

use crate::catalog::{AIR, Catalog, ItemNumbers};
use crate::chunk::{self, Chunk};
use crate::position::{BlockPos, ChunkPos, LocalPos, PlotPos};
use crate::{CHUNK_SIZE, PLOT_SIZE, WORLD_HEIGHT, WORLD_SIZE};

/// Trunk heights, shortest and tallest.
const TRUNK_HEIGHT: (u32, u32) = (4, 6);
/// How far leaves reach sideways from the trunk, and up from its top.
const LEAF_REACH: u32 = 3;
const LEAF_TOP: u32 = 2;

/// The shape of a tree top, in layers of leaves: how far above the top of the trunk, where the
/// middle is from the trunk along x and z, and the square of the radius.
type Crown = &'static [(i32, [i32; 2], i32)];

/// Each tree has one of these, turned and mirrored at random.
const CROWNS: [Crown; 5] = [ROUND, TALL, BROAD, LEANING, SMALL];
const ROUND: Crown = &[(-1, [0, 0], 5), (0, [0, 0], 5), (1, [1, 0], 2)];
const TALL: Crown = &[
    (-1, [0, 0], 2),
    (0, [0, 0], 5),
    (1, [0, 0], 4),
    (2, [1, 0], 1),
];
const BROAD: Crown = &[(-1, [0, 0], 2), (0, [0, 0], 10), (1, [1, 0], 4)];
const LEANING: Crown = &[
    (-1, [1, 0], 4),
    (0, [1, 0], 5),
    (1, [1, 0], 2),
    (1, [0, 1], 1),
];
const SMALL: Crown = &[(-1, [0, 0], 2), (0, [0, 0], 4), (1, [0, 0], 1)];

/// No trees or plants grow this close to spawn.
const SPAWN_CLEARING: u32 = 8;
/// How far from the center of the world spawn can be, along each axis.
const SPAWN_SEARCH: u32 = 64;

/// The world is split into this many quadrants, and each lacks a kind of deposit.
const QUADRANTS: usize = 4;
/// Width of a quadrant in plots.
const QUADRANT_PLOTS: u32 = WORLD_SIZE / PLOT_SIZE / 2;

/// The settings in `data/worldgen.toml`, checked against the catalog. `B` is how blocks are
/// named: text IDs in the file, or one world's block numbers.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings<B = String> {
    surface: B,
    soil: B,
    soil_depth: u8,
    rock: B,
    /// The lowest layer of the world.
    bottom: B,
    base_height: u8,
    hills: Vec<Hills>,
    #[serde(rename = "seam")]
    seams: Vec<Seam<B>>,
    trees: Trees<B>,
    plants: Plants<B>,
    deposits: Deposits<B>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Hills {
    size: u16,
    height: u8,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Seam<B> {
    block: B,
    spacing: u8,
    percent: u8,
    radius: u8,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Trees<B> {
    trunk: B,
    leaves: B,
    spacing: u8,
    percent: u8,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Plants<B> {
    block: B,
    percent: u8,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Deposits<B> {
    width: u8,
    depth: u8,
    spawn_distance: u8,
    kinds: Vec<DepositKind<B>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct DepositKind<B> {
    block: B,
    count: u8,
}

impl Settings {
    /// Parses the text of `worldgen.toml` and checks it against the catalog.
    pub fn parse(text: &str, catalog: &Catalog) -> Result<Self, SettingsError> {
        let settings: Self = toml::from_str(text).map_err(SettingsError::Syntax)?;
        settings.check_blocks(catalog)?;
        settings.check_ranges()?;
        Ok(settings)
    }

    fn check_blocks(&self, catalog: &Catalog) -> Result<(), SettingsError> {
        self.map_blocks(|id| match catalog.item(id).map(|item| &item.block) {
            Some(Some(_)) => Ok(()),
            _ => Err(SettingsError::NotABlock(id.clone())),
        })?;

        let ground = [&self.surface, &self.soil, &self.rock, &self.bottom]
            .into_iter()
            .chain(self.seams.iter().map(|seam| &seam.block))
            .chain(self.deposits.kinds.iter().map(|kind| &kind.block));
        for id in ground {
            let block = catalog.item(id).and_then(|item| item.block.as_ref());
            if !block.is_some_and(|block| block.solid) {
                return Err(SettingsError::GroundNotSolid(id.clone()));
            }
        }

        let kinds = &self.deposits.kinds;
        for (position, kind) in kinds.iter().enumerate() {
            if kinds[..position].iter().any(|k| k.block == kind.block) {
                return Err(SettingsError::DuplicateDeposit(kind.block.clone()));
            }
        }
        Ok(())
    }

    /// Keeps generation fast and everything it places inside the world.
    fn check_ranges(&self) -> Result<(), SettingsError> {
        let check = |ok, rule| {
            if ok {
                Ok(())
            } else {
                Err(SettingsError::OutOfRange(rule))
            }
        };
        let percents = (self.seams.iter().map(|seam| seam.percent))
            .chain([self.trees.percent, self.plants.percent]);
        let deposits = &self.deposits;
        let highest_ground = u32::from(self.base_height)
            + (self.hills.iter())
                .map(|hills| u32::from(hills.height))
                .sum::<u32>();
        let highest_block = highest_ground + TRUNK_HEIGHT.1 + LEAF_TOP;

        check(
            self.base_height > self.soil_depth.max(deposits.depth),
            "base_height must be greater than soil_depth and the deposit depth",
        )?;
        check(
            highest_block < WORLD_HEIGHT,
            "the highest hills and a tree on top must fit in the world",
        )?;
        check(
            self.hills.iter().all(|hills| hills.size > 0),
            "hill size must be at least 1",
        )?;
        check(
            percents.into_iter().all(|percent| percent <= 100),
            "percent must be at most 100",
        )?;
        check(
            (self.seams.iter()).all(|s| s.spacing >= 8 && (1..=8).contains(&s.radius)),
            "seam spacing must be at least 8 and radius from 1 to 8",
        )?;
        check(self.trees.spacing >= 4, "tree spacing must be at least 4")?;
        check(
            (1..=PLOT_SIZE).contains(&deposits.width.into()) && deposits.depth > 0,
            "deposit width must be from 1 to the plot size and depth at least 1",
        )?;
        check(
            deposits.kinds.len() >= QUADRANTS,
            "there must be at least 4 kinds of deposit, so each quadrant can lack one",
        )?;
        // Leaves plenty of free plots in every quadrant, even with spawn next to it.
        check(
            (deposits.kinds.iter())
                .map(|kind| u32::from(kind.count))
                .sum::<u32>()
                <= 256,
            "there must be at most 256 deposits",
        )
    }
}

impl<B> Settings<B> {
    /// The same settings with every block replaced by `f` of it.
    fn map_blocks<C, E>(&self, mut f: impl FnMut(&B) -> Result<C, E>) -> Result<Settings<C>, E> {
        Ok(Settings {
            surface: f(&self.surface)?,
            soil: f(&self.soil)?,
            soil_depth: self.soil_depth,
            rock: f(&self.rock)?,
            bottom: f(&self.bottom)?,
            base_height: self.base_height,
            hills: self.hills.clone(),
            seams: (self.seams.iter())
                .map(|seam| {
                    Ok(Seam {
                        block: f(&seam.block)?,
                        spacing: seam.spacing,
                        percent: seam.percent,
                        radius: seam.radius,
                    })
                })
                .collect::<Result<_, _>>()?,
            trees: Trees {
                trunk: f(&self.trees.trunk)?,
                leaves: f(&self.trees.leaves)?,
                spacing: self.trees.spacing,
                percent: self.trees.percent,
            },
            plants: Plants {
                block: f(&self.plants.block)?,
                percent: self.plants.percent,
            },
            deposits: Deposits {
                width: self.deposits.width,
                depth: self.deposits.depth,
                spawn_distance: self.deposits.spawn_distance,
                kinds: (self.deposits.kinds.iter())
                    .map(|kind| {
                        Ok(DepositKind {
                            block: f(&kind.block)?,
                            count: kind.count,
                        })
                    })
                    .collect::<Result<_, _>>()?,
            },
        })
    }
}

#[derive(Debug)]
pub enum SettingsError {
    /// The text is not valid TOML or has wrong, missing or unknown fields.
    Syntax(toml::de::Error),
    /// The ID is not in the catalog, or the item has no `block` behavior.
    NotABlock(String),
    GroundNotSolid(String),
    DuplicateDeposit(String),
    /// A number breaks the given rule.
    OutOfRange(&'static str),
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Syntax(error) => write!(f, "invalid world generation settings: {error}"),
            Self::NotABlock(id) => write!(f, "world generation uses \"{id}\", which is no block"),
            Self::GroundNotSolid(id) => {
                write!(
                    f,
                    "world generation uses \"{id}\" as ground, but it is not solid"
                )
            }
            Self::DuplicateDeposit(id) => write!(f, "deposit \"{id}\" is listed twice"),
            Self::OutOfRange(rule) => write!(f, "invalid world generation settings: {rule}"),
        }
    }
}

impl std::error::Error for SettingsError {}

/// A block used by world generation has no number in this world.
#[derive(Debug, PartialEq, Eq)]
pub struct MissingNumber(pub String);

impl fmt::Display for MissingNumber {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "block \"{}\" has no item number in this world", self.0)
    }
}

impl std::error::Error for MissingNumber {}

/// A round patch of one deposit block at the surface, entirely inside one plot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deposit {
    block: u16,
    plot: PlotPos,
    /// The corner of the patch with the lowest coordinates.
    x: u32,
    z: u32,
    width: u32,
}

impl Deposit {
    /// The number of the deposit block.
    pub fn block(&self) -> u16 {
        self.block
    }

    pub fn plot(&self) -> PlotPos {
        self.plot
    }

    /// Whether the patch includes the column at `x`, `z`.
    pub fn covers(&self, x: u32, z: u32) -> bool {
        // Twice the distance from the middle of the patch to the middle of the column.
        let from_middle = |at: u32, corner: u32| {
            (2 * i64::from(at) + 1) - (2 * i64::from(corner) + i64::from(self.width))
        };
        from_middle(x, self.x).pow(2) + from_middle(z, self.z).pow(2)
            <= i64::from(self.width).pow(2)
    }

    /// Whether the column is in the patch's square or up to `margin` blocks from it.
    fn is_near(&self, x: u32, z: u32, margin: u32) -> bool {
        let near = |at, corner| at + margin >= corner && at < corner + self.width + margin;
        near(x, self.x) && near(z, self.z)
    }
}

struct Tree {
    x: u32,
    z: u32,
    /// Height of the ground below the trunk.
    ground: u32,
    trunk: u32,
    crown: Crown,
    /// Whether x and z of the crown are swapped, and whether each is mirrored after that.
    turn: [bool; 3],
}

impl Tree {
    /// The middle of a layer of the crown, from the trunk.
    fn turned(&self, [x, z]: [i32; 2]) -> [i32; 2] {
        let [swap, mirror_x, mirror_z] = self.turn;
        let [x, z] = if swap { [z, x] } else { [x, z] };
        [if mirror_x { -x } else { x }, if mirror_z { -z } else { z }]
    }
}

/// Generates the chunks of one world.
#[derive(Debug, Clone)]
pub struct WorldGenerator {
    seed: u64,
    settings: Settings<u16>,
    spawn: BlockPos,
    deposits: Vec<Deposit>,
}

impl WorldGenerator {
    pub fn new(
        seed: u64,
        settings: &Settings,
        numbers: &ItemNumbers,
    ) -> Result<Self, MissingNumber> {
        let settings = settings
            .map_blocks(|id| numbers.number(id).ok_or_else(|| MissingNumber(id.clone())))?;
        let spawn = find_spawn(seed, &settings);
        let deposits = place_deposits(seed, &settings.deposits, spawn);
        Ok(Self {
            seed,
            settings,
            spawn,
            deposits,
        })
    }

    /// Where new players stand: the empty block above open, level ground.
    pub fn spawn(&self) -> BlockPos {
        self.spawn
    }

    pub fn deposits(&self) -> &[Deposit] {
        &self.deposits
    }

    /// Generates one chunk. The result depends only on the position and this generator.
    pub fn chunk(&self, pos: ChunkPos) -> Chunk {
        let mut area = Area::new(pos);
        // Later steps replace blocks of earlier ones, so the order matters. Each step
        // covers everything that reaches into the chunk, wherever it starts.
        self.add_ground(&mut area);
        self.add_seams(&mut area);
        self.add_bottom(&mut area);
        self.add_deposits_and_plants(&mut area);
        self.add_trees(&mut area);
        Chunk::from_numbers(area.blocks)
    }

    fn add_ground(&self, area: &mut Area) {
        let settings = &self.settings;
        for (x, z) in area.columns() {
            let ground = ground_height(self.seed, settings, x, z);
            area.ground.push(ground);
            for y in area.y..(area.y + CHUNK_SIZE).min(ground + 1) {
                let block = if y == ground {
                    settings.surface
                } else if y + u32::from(settings.soil_depth) >= ground {
                    settings.soil
                } else {
                    settings.rock
                };
                area.set(x, y, z, block);
            }
        }
    }

    fn add_seams(&self, area: &mut Area) {
        for (kind, seam) in (0..).zip(&self.settings.seams) {
            let spacing = u32::from(seam.spacing);
            let radius = u32::from(seam.radius);
            for cell_y in cells(area.y, radius, spacing) {
                for cell_z in cells(area.z, radius, spacing) {
                    for cell_x in cells(area.x, radius, spacing) {
                        let cell = [kind, cell_x, cell_y, cell_z];
                        let mut random = Random::new(self.seed, Purpose::Seam, cell);
                        if random.percent(seam.percent) {
                            let x = cell_x * spacing + random.below(spacing);
                            let y = cell_y * spacing + random.below(spacing);
                            let z = cell_z * spacing + random.below(spacing);
                            self.add_pocket(area, seam.block, radius, [x, y, z]);
                        }
                    }
                }
            }
        }
    }

    /// Replaces the rock in a ball with `block`.
    fn add_pocket(&self, area: &mut Area, block: u16, radius: u32, center: [u32; 3]) {
        let [cx, cy, cz] = center;
        for y in overlap(area.y, cy, radius) {
            for z in overlap(area.z, cz, radius) {
                for x in overlap(area.x, cx, radius) {
                    let distance_squared =
                        x.abs_diff(cx).pow(2) + y.abs_diff(cy).pow(2) + z.abs_diff(cz).pow(2);
                    let rock_top = area.ground(x, z) - u32::from(self.settings.soil_depth);
                    if distance_squared <= radius.pow(2) && y < rock_top {
                        area.set(x, y, z, block);
                    }
                }
            }
        }
    }

    fn add_bottom(&self, area: &mut Area) {
        for (x, z) in area.columns() {
            area.set(x, 0, z, self.settings.bottom);
        }
    }

    fn add_deposits_and_plants(&self, area: &mut Area) {
        let plants = &self.settings.plants;
        let depth = u32::from(self.settings.deposits.depth);
        for (x, z) in area.columns() {
            let ground = area.ground(x, z);
            if let Some(deposit) = self.deposits.iter().find(|d| d.covers(x, z)) {
                for y in ground + 1 - depth..=ground {
                    area.set(x, y, z, deposit.block);
                }
            } else if !self.in_spawn_clearing(x, z)
                && Random::new(self.seed, Purpose::Plant, [x, z, 0, 0]).percent(plants.percent)
            {
                area.set(x, ground + 1, z, plants.block);
            }
        }
    }

    fn add_trees(&self, area: &mut Area) {
        let spacing = u32::from(self.settings.trees.spacing);
        let trees: Vec<_> = cells(area.z, LEAF_REACH, spacing)
            .flat_map(|cell_z| {
                cells(area.x, LEAF_REACH, spacing).map(move |cell_x| (cell_x, cell_z))
            })
            .filter_map(|(cell_x, cell_z)| self.tree(cell_x, cell_z))
            .collect();

        // All leaves come before all trunks, so trees that touch keep their trunks.
        for tree in &trees {
            let top = tree.ground + tree.trunk;
            for &(up, middle, radius_squared) in tree.crown {
                let y = top.saturating_add_signed(up);
                let [middle_x, middle_z] = tree.turned(middle);
                for z in overlap(area.z, tree.z, LEAF_REACH) {
                    for x in overlap(area.x, tree.x, LEAF_REACH) {
                        let from_x = x as i32 - tree.x as i32 - middle_x;
                        let from_z = z as i32 - tree.z as i32 - middle_z;
                        let inside = from_x.pow(2) + from_z.pow(2) <= radius_squared;
                        if inside && y > area.ground(x, z) {
                            area.set(x, y, z, self.settings.trees.leaves);
                        }
                    }
                }
            }
        }
        for tree in &trees {
            for y in tree.ground + 1..=tree.ground + tree.trunk {
                area.set(tree.x, y, tree.z, self.settings.trees.trunk);
            }
        }
    }

    /// The tree in one square of the tree grid, if it has one.
    fn tree(&self, cell_x: u32, cell_z: u32) -> Option<Tree> {
        let spacing = u32::from(self.settings.trees.spacing);
        let mut random = Random::new(self.seed, Purpose::Tree, [cell_x, cell_z, 0, 0]);
        if !random.percent(self.settings.trees.percent) {
            return None;
        }
        let x = cell_x * spacing + random.below(spacing);
        let z = cell_z * spacing + random.below(spacing);
        let trunk = TRUNK_HEIGHT.0 + random.below(TRUNK_HEIGHT.1 - TRUNK_HEIGHT.0 + 1);
        let crown = CROWNS[random.below(CROWNS.len() as u32) as usize];
        let turn = [0; 3].map(|_| random.below(2) == 1);

        // Whole trees only, and none that hide a deposit.
        let inside = LEAF_REACH..WORLD_SIZE - LEAF_REACH;
        let blocked = !inside.contains(&x)
            || !inside.contains(&z)
            || self.in_spawn_clearing(x, z)
            || (self.deposits.iter()).any(|deposit| deposit.is_near(x, z, LEAF_REACH));
        (!blocked).then(|| Tree {
            x,
            z,
            ground: ground_height(self.seed, &self.settings, x, z),
            trunk,
            crown,
            turn,
        })
    }

    fn in_spawn_clearing(&self, x: u32, z: u32) -> bool {
        x.abs_diff(self.spawn.x()) <= SPAWN_CLEARING && z.abs_diff(self.spawn.z()) <= SPAWN_CLEARING
    }
}

/// The chunk being generated. Its methods take world coordinates.
struct Area {
    /// The lowest block of the chunk.
    x: u32,
    y: u32,
    z: u32,
    /// In the order of [`LocalPos::index`].
    blocks: Vec<u16>,
    /// Height of the highest ground block of each column, in the order of `columns`.
    ground: Vec<u32>,
}

impl Area {
    fn new(pos: ChunkPos) -> Self {
        Self {
            x: pos.x() * CHUNK_SIZE,
            y: pos.y() * CHUNK_SIZE,
            z: pos.z() * CHUNK_SIZE,
            blocks: vec![AIR; chunk::VOLUME],
            ground: Vec::with_capacity((CHUNK_SIZE * CHUNK_SIZE) as usize),
        }
    }

    fn columns(&self) -> impl Iterator<Item = (u32, u32)> + use<> {
        let (start_x, start_z) = (self.x, self.z);
        (start_z..start_z + CHUNK_SIZE)
            .flat_map(move |z| (start_x..start_x + CHUNK_SIZE).map(move |x| (x, z)))
    }

    /// Only for columns inside the chunk.
    fn ground(&self, x: u32, z: u32) -> u32 {
        self.ground[((z - self.z) * CHUNK_SIZE + (x - self.x)) as usize]
    }

    /// Does nothing outside the chunk.
    fn set(&mut self, x: u32, y: u32, z: u32, block: u16) {
        let local = |at: u32, start: u32| at as i32 - start as i32;
        if let Some(pos) = LocalPos::new(local(x, self.x), local(y, self.y), local(z, self.z)) {
            self.blocks[pos.index()] = block;
        }
    }
}

/// The part of a chunk's side, starting at `start`, within `reach` of `center`.
fn overlap(start: u32, center: u32, reach: u32) -> impl Iterator<Item = u32> + Clone {
    start.max(center.saturating_sub(reach))..(start + CHUNK_SIZE).min(center + reach + 1)
}

/// The grid cells of size `spacing` that hold any point within `reach` of a chunk's side.
fn cells(start: u32, reach: u32, spacing: u32) -> impl Iterator<Item = u32> + Clone {
    start.saturating_sub(reach) / spacing..=(start + CHUNK_SIZE - 1 + reach) / spacing
}

/// Height of the highest ground block at `x`, `z`.
fn ground_height<B>(seed: u64, settings: &Settings<B>, x: u32, z: u32) -> u32 {
    let hills: f64 = (0..)
        .zip(&settings.hills)
        .map(|(layer, hills)| {
            f64::from(hills.height) * noise(seed, layer, u32::from(hills.size), x, z)
        })
        .sum();
    u32::from(settings.base_height) + hills as u32
}

/// Smooth noise from 0 to 1: random values at grid points `size` apart, blended between.
fn noise(seed: u64, layer: u32, size: u32, x: u32, z: u32) -> f64 {
    let value = |x, z| Random::new(seed, Purpose::Hills, [layer, x, z, 0]).fraction();
    let blend = |a: f64, b: f64, at: u32| {
        let t = f64::from(at) / f64::from(size);
        a + (b - a) * (t * t * (3.0 - 2.0 * t))
    };
    let (cell_x, cell_z) = (x / size, z / size);
    let row = |z| blend(value(cell_x, z), value(cell_x + 1, z), x % size);
    blend(row(cell_z), row(cell_z + 1), z % size)
}

/// Picks the most level place near the center of the world.
fn find_spawn<B>(seed: u64, settings: &Settings<B>) -> BlockPos {
    let center = WORLD_SIZE / 2;
    let candidates = || (center - SPAWN_SEARCH..=center + SPAWN_SEARCH).step_by(8);
    let height = |x, z| ground_height(seed, settings, x, z);
    let unevenness = |x: u32, z: u32| -> u32 {
        let middle = height(x, z);
        (z - 2..=z + 2)
            .flat_map(|z| (x - 2..=x + 2).map(move |x| (x, z)))
            .map(|(x, z)| height(x, z).abs_diff(middle))
            .sum()
    };
    let (x, z) = candidates()
        .flat_map(|z| candidates().map(move |x| (x, z)))
        .min_by_key(|&(x, z)| {
            let distance_squared = x.abs_diff(center).pow(2) + z.abs_diff(center).pow(2);
            (unevenness(x, z), distance_squared)
        })
        .expect("the search area is not empty");
    BlockPos::new(x as i32, height(x, z) as i32 + 1, z as i32)
        .expect("settings keep the ground below the top of the world")
}

/// Places every deposit so that no quadrant has all kinds.
///
/// Each kind skips one quadrant and forms one cluster in each of the others. There are at
/// least as many kinds as quadrants, so every quadrant is skipped by some kind.
fn place_deposits(seed: u64, settings: &Deposits<u16>, spawn: BlockPos) -> Vec<Deposit> {
    let mut random = Random::new(seed, Purpose::Deposits, [0; 4]);
    let mut kinds: Vec<_> = settings.kinds.iter().collect();
    random.shuffle(&mut kinds);
    let mut quadrants = [0, 1, 2, 3];
    random.shuffle(&mut quadrants);

    let mut deposits = Vec::new();
    for (position, kind) in kinds.into_iter().enumerate() {
        let skipped = quadrants[position % QUADRANTS];
        let mut remaining = usize::from(kind.count);
        let used = (0..QUADRANTS as u32).filter(|&quadrant| quadrant != skipped);
        for (clusters_left, quadrant) in (1..QUADRANTS).rev().zip(used) {
            let size = remaining.div_ceil(clusters_left);
            remaining -= size;
            for plot in cluster(&mut random, quadrant, size, settings, spawn, &deposits) {
                let width = u32::from(settings.width);
                deposits.push(Deposit {
                    block: kind.block,
                    plot,
                    x: plot.x() * PLOT_SIZE + random.below(PLOT_SIZE - width + 1),
                    z: plot.z() * PLOT_SIZE + random.below(PLOT_SIZE - width + 1),
                    width,
                });
            }
        }
    }
    deposits
}

/// Picks `size` free plots close to a random place in the quadrant.
fn cluster(
    random: &mut Random,
    quadrant: u32,
    size: usize,
    settings: &Deposits<u16>,
    spawn: BlockPos,
    deposits: &[Deposit],
) -> Vec<PlotPos> {
    let start_x = quadrant % 2 * QUADRANT_PLOTS;
    let start_z = quadrant / 2 * QUADRANT_PLOTS;
    let center_x = start_x + random.below(QUADRANT_PLOTS);
    let center_z = start_z + random.below(QUADRANT_PLOTS);

    let mut plots: Vec<_> = (start_z..start_z + QUADRANT_PLOTS)
        .flat_map(|z| (start_x..start_x + QUADRANT_PLOTS).map(move |x| (x, z)))
        .filter_map(|(x, z)| PlotPos::new(x as i32, z as i32))
        .filter(|&plot| {
            plot_distance_squared(plot, spawn) > u32::from(settings.spawn_distance).pow(2)
                && deposits.iter().all(|deposit| deposit.plot != plot)
        })
        .map(|plot| {
            let distance_squared =
                plot.x().abs_diff(center_x).pow(2) + plot.z().abs_diff(center_z).pow(2);
            // The random factor leaves gaps, so a cluster is not one solid block of plots.
            (distance_squared * (1 + random.below(8)), plot)
        })
        .collect();
    plots.sort_unstable();
    plots.into_iter().take(size).map(|(_, plot)| plot).collect()
}

/// Horizontal distance from a position to the closest block of a plot, squared.
fn plot_distance_squared(plot: PlotPos, pos: BlockPos) -> u32 {
    let distance = |plot: u32, at: u32| {
        let start = plot * PLOT_SIZE;
        at.abs_diff(at.clamp(start, start + PLOT_SIZE - 1))
    };
    distance(plot.x(), pos.x()).pow(2) + distance(plot.z(), pos.z()).pow(2)
}

/// What a random sequence is for, so that sequences for the same place are unrelated.
#[derive(Clone, Copy)]
enum Purpose {
    Hills,
    Seam,
    Plant,
    Tree,
    Deposits,
}

/// Random numbers that depend only on the seed, purpose and place.
struct Random(u64);

impl Random {
    fn new(seed: u64, purpose: Purpose, place: [u32; 4]) -> Self {
        let [a, b, c, d] = place.map(u64::from);
        let state = mix(seed ^ mix(purpose as u64 + 1));
        let state = mix(state ^ (a << 32 | b));
        Self(mix(state ^ (c << 32 | d)))
    }

    /// The next number, by the SplitMix64 method.
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        mix(self.0)
    }

    /// From 0 up to but not including `limit`.
    fn below(&mut self, limit: u32) -> u32 {
        (((self.next() >> 32) * u64::from(limit)) >> 32) as u32
    }

    /// True for the given share of calls.
    fn percent(&mut self, percent: u8) -> bool {
        self.below(100) < percent.into()
    }

    /// From 0 up to but not including 1.
    fn fraction(&mut self) -> f64 {
        f64::from((self.next() >> 32) as u32) / 4_294_967_296.0
    }

    fn shuffle<T>(&mut self, values: &mut [T]) {
        for last in (1..values.len()).rev() {
            values.swap(last, self.below(last as u32 + 1) as usize);
        }
    }
}

/// Scrambles a number so that nearby inputs give unrelated outputs.
fn mix(mut value: u64) -> u64 {
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}
