//! Generates the world from a seed and the text of `data/worldgen.toml`.
//!
//! The result must be the same on every platform, so this uses only integers and basic
//! float arithmetic. Functions such as `sin` can differ between platforms.

use std::collections::HashSet;
use std::fmt;

use serde::Deserialize;

use crate::block::{BlockState, Facing};
use crate::catalog::{AIR, Catalog, ItemNumbers};
use crate::chunk::{self, Chunk};
use crate::position::{BlockPos, ChunkPos, LocalPos, PlotPos};
use crate::{CHUNK_SIZE, PLOT_SIZE, WORLD_HEIGHT, WORLD_SIZE};

/// How far the leaves of the largest tree reach sideways from its trunk, and how high above the
/// ground.
const LEAF_REACH: u32 = 8;
const TREE_HEIGHT: u32 = 21;
/// How far from its trunk, sideways, a tree needs room to grow back.
pub const TREE_ROOM: u32 = LEAF_REACH + 1;
/// The same for its branches, and how near another trunk can be in their way.
const BRANCH_REACH: u32 = 6;
const RIVAL_REACH: u32 = 2 * BRANCH_REACH;
/// The lowest branch grows out of the trunk this far above the ground, so that players can walk
/// below its leaves.
const LOWEST_BRANCH: u32 = 4;

/// Leaves around the end of some wood, in layers: how far above it, where the middle is from
/// there along x and z, and the square of the radius.
type Crown = &'static [(i32, [i32; 2], i32)];

/// The tops of trees by [`Size`]. Each is turned and mirrored at random.
const SMALL_CROWNS: &[Crown] = &[ROUND, TALL, BROAD, LEANING, TINY];
const MIDDLE_CROWNS: &[Crown] = &[HIGH, WIDE, SLANTED];
const OLD_CROWNS: &[Crown] = &[DOME, TOWER];
/// The leaves at the ends of branches of middle and of old trees.
const MIDDLE_TUFTS: &[Crown] = &[TINY, FLAT];
const OLD_TUFTS: &[Crown] = &[ROUND, CLOUD, FLAT];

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
const TINY: Crown = &[(-1, [0, 0], 2), (0, [0, 0], 4), (1, [0, 0], 1)];
const FLAT: Crown = &[(0, [0, 0], 5), (1, [0, 0], 2)];
const CLOUD: Crown = &[(-1, [0, 0], 2), (0, [0, 0], 8), (1, [0, 0], 5)];
const HIGH: Crown = &[
    (-2, [0, 0], 4),
    (-1, [0, 0], 8),
    (0, [0, 0], 8),
    (1, [0, 0], 5),
    (2, [0, 0], 2),
];
const WIDE: Crown = &[
    (-1, [0, 0], 5),
    (0, [0, 0], 13),
    (1, [0, 0], 8),
    (2, [1, 0], 2),
];
const SLANTED: Crown = &[
    (-2, [1, 0], 4),
    (-1, [1, 0], 9),
    (0, [1, 0], 8),
    (1, [0, 0], 5),
    (2, [0, 1], 1),
];
const DOME: Crown = &[
    (-2, [0, 0], 8),
    (-1, [0, 0], 18),
    (0, [0, 0], 20),
    (1, [0, 0], 13),
    (2, [0, 0], 8),
    (3, [0, 0], 2),
];
const TOWER: Crown = &[
    (-3, [0, 0], 8),
    (-2, [0, 0], 13),
    (-1, [0, 0], 13),
    (0, [0, 0], 13),
    (1, [0, 0], 10),
    (2, [0, 0], 5),
    (3, [0, 0], 1),
];

/// No trees or plants grow this close to spawn.
const SPAWN_CLEARING: u32 = 8;
/// How far from the center of the world spawn can be, along each axis.
const SPAWN_SEARCH: u32 = 64;

/// How far the outline of a forest wanders in and out, as a part of its radius, and how wide its
/// bays are in blocks.
const FOREST_EDGE: f64 = 0.4;
const FOREST_BAYS: u32 = 24;
/// The longest forests are this many times as long as wide.
const FOREST_STRETCH: f64 = 2.2;
/// How far from spawn the first forest and the first herd are, in blocks: the edge at least and the
/// middle at most.
const FIRST: [u32; 2] = [100, 200];
/// The first forest and herd get the first of these random places that is good, and the others the
/// best.
const FIRST_TRIES: usize = 1000;
const TRIES: usize = 50;

/// The world is split into this many quadrants, and each lacks a kind of resource: a deposit,
/// wood from forests, or what the animals of herds give.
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
    forests: Forests,
    plants: Plants<B>,
    deposits: Deposits<B>,
    herds: Herds,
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
    spacing: u8,
    /// From the surface down. Each ends where the next starts.
    levels: Vec<SeamLevel<B>>,
}

/// How the pockets of a seam are from some depth below the ground on.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct SeamLevel<B> {
    depth: u8,
    block: B,
    percent: u8,
    radius: f32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Trees<B> {
    trunk: B,
    leaves: B,
    spacing: u8,
    percent: u8,
    /// How many of all trees have leaves that have turned.
    autumn_percent: u8,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Forests {
    count: u8,
    /// Forests are as large as a square of this many plots along both axes. They take turns.
    plots: Vec<u8>,
    spacing: u8,
    percent: u8,
    regrow_minutes: RegrowMinutes,
}

impl Forests {
    /// As `plots`, for each forest.
    fn widths(&self) -> impl Iterator<Item = u32> {
        let widths = self.plots.iter().copied().map(u32::from);
        widths.cycle().take(self.count.into())
    }
}

/// How long a tree is gone before it grows back, for each [`Size`].
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RegrowMinutes {
    small: u16,
    middle: u16,
    old: u16,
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

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Herds {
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
            .chain(self.seam_levels().map(|level| &level.block))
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
        let percents = (self.seam_levels().map(|level| level.percent)).chain([
            self.trees.percent,
            self.trees.autumn_percent,
            self.forests.percent,
            self.plants.percent,
        ]);
        let deposits = &self.deposits;
        let forests = &self.forests;
        let highest_ground = u32::from(self.base_height)
            + (self.hills.iter())
                .map(|hills| u32::from(hills.height))
                .sum::<u32>();
        let highest_block = highest_ground + TREE_HEIGHT;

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
            self.seams.iter().all(|seam| seam.spacing >= 8)
                && (self.seam_levels()).all(|level| (1.0..=8.0).contains(&level.radius)),
            "seam spacing must be at least 8 and radius from 1 to 8",
        )?;
        check(
            self.seams.iter().all(|seam| {
                seam.levels.first().is_some_and(|level| level.depth == 0)
                    && seam.levels.is_sorted_by(|a, b| a.depth < b.depth)
            }),
            "the first level of a seam must have depth 0, and each other one be deeper than the last",
        )?;
        check(
            self.trees.spacing >= 4 && forests.spacing >= 4,
            "tree spacing must be at least 4",
        )?;
        check(
            (forests.plots.iter()).all(|plots| (1..=4).contains(plots))
                && forests.plots.first().is_some_and(|&plots| plots <= 2),
            "forests must be from 1 to 4 plots wide, and the first one at most 2",
        )?;
        check(
            (1..=PLOT_SIZE).contains(&deposits.width.into()) && deposits.depth > 0,
            "deposit width must be from 1 to the plot size and depth at least 1",
        )?;
        check(
            deposits.kinds.len() + 2 >= QUADRANTS,
            "there must be at least 2 kinds of deposit besides herds and forests, so each quadrant \
             can lack a resource",
        )?;
        // Leaves plenty of free plots in every quadrant, even with spawn next to it.
        check(
            (deposits.kinds.iter())
                .map(|kind| u32::from(kind.count))
                .sum::<u32>()
                + u32::from(self.herds.count)
                + forests.widths().map(|width| width.pow(2)).sum::<u32>()
                <= 256,
            "deposits, herds and forests must take up at most 256 plots",
        )
    }
}

impl<B> Settings<B> {
    fn seam_levels(&self) -> impl Iterator<Item = &SeamLevel<B>> {
        self.seams.iter().flat_map(|seam| &seam.levels)
    }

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
                    let levels = seam.levels.iter().map(|level| {
                        Ok(SeamLevel {
                            depth: level.depth,
                            block: f(&level.block)?,
                            percent: level.percent,
                            radius: level.radius,
                        })
                    });
                    Ok(Seam {
                        spacing: seam.spacing,
                        levels: levels.collect::<Result<_, _>>()?,
                    })
                })
                .collect::<Result<_, _>>()?,
            trees: Trees {
                trunk: f(&self.trees.trunk)?,
                leaves: f(&self.trees.leaves)?,
                spacing: self.trees.spacing,
                percent: self.trees.percent,
                autumn_percent: self.trees.autumn_percent,
            },
            forests: self.forests.clone(),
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
            herds: self.herds.clone(),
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

/// Land with many trees. It is long rather than round, turned to any side, and has bays.
#[derive(Debug, Clone, PartialEq)]
pub struct Forest {
    seed: u64,
    middle: [u32; 2],
    /// Of a circle that is as large.
    radius: f64,
    /// Which way it is long, and how many times longer it is that way than the circle.
    way: [f64; 2],
    stretch: f64,
    /// No part of it is farther than this from its middle.
    reach: u32,
}

impl Forest {
    fn new(seed: u64, random: &mut Random, middle: [u32; 2], plots: u32) -> Self {
        let mut part = || random.fraction() * 2.0 - 1.0;
        let way = [part(), part()];
        let length = (way[0] * way[0] + way[1] * way[1]).sqrt();
        let way = if length > 0.0 {
            way.map(|part| part / length)
        } else {
            [1.0, 0.0]
        };
        let radius = f64::from(plots * PLOT_SIZE) / std::f64::consts::PI.sqrt();
        let stretch = (1.0 + random.fraction() * (FOREST_STRETCH - 1.0)).sqrt();
        Self {
            seed,
            middle,
            radius,
            way,
            stretch,
            reach: (radius * stretch * (1.0 + FOREST_EDGE)).ceil() as u32,
        }
    }

    pub fn middle(&self) -> [u32; 2] {
        self.middle
    }

    /// No part of it is farther than this from its middle.
    pub fn reach(&self) -> u32 {
        self.reach
    }

    /// Whether the column is inside its outline.
    pub fn covers(&self, x: u32, z: u32) -> bool {
        let distance = self.distance(x, z);
        if distance > 1.0 + FOREST_EDGE {
            return false;
        }
        let bays = noise(self.seed, Purpose::ForestEdge, 0, FOREST_BAYS, x, z);
        distance < 1.0 + FOREST_EDGE * (2.0 * bays - 1.0)
    }

    /// How far a column is from the middle, where 1 is the outline without its bays.
    fn distance(&self, x: u32, z: u32) -> f64 {
        let [x, z] = [(x, self.middle[0]), (z, self.middle[1])]
            .map(|(at, middle)| f64::from(at) - f64::from(middle));
        let along = (x * self.way[0] + z * self.way[1]) / self.stretch;
        let across = (z * self.way[0] - x * self.way[1]) * self.stretch;
        (along * along + across * across).sqrt() / self.radius
    }

    /// Whether the outline can be at most `margin` blocks from the column.
    fn is_near(&self, x: u32, z: u32, margin: u32) -> bool {
        let margin = f64::from(margin) * self.stretch / self.radius;
        self.distance(x, z) <= 1.0 + FOREST_EDGE + margin
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Size {
    Small,
    Middle,
    /// The trunk is two blocks wide along both axes.
    Old,
}

/// Where a tree is and how tall, which is quick to work out.
struct Stem {
    /// The column of the trunk with the lowest coordinates.
    x: u32,
    z: u32,
    /// Height of the ground below it.
    ground: u32,
    /// The height of the trunk.
    trunk: u32,
    size: Size,
    /// For everything else about the tree.
    random: Random,
}

impl Stem {
    /// The columns of the trunk.
    fn columns(&self) -> impl Iterator<Item = [u32; 2]> + use<> {
        let (x, z, width) = (self.x, self.z, self.width());
        (z..z + width).flat_map(move |z| (x..x + width).map(move |x| [x, z]))
    }

    fn width(&self) -> u32 {
        if self.size == Size::Old { 2 } else { 1 }
    }

    /// The highest block of the trunk.
    fn top(&self) -> u32 {
        self.ground + self.trunk
    }

    /// The distance from a column to the trunk, squared.
    fn distance_squared(&self, x: u32, z: u32) -> u32 {
        let distance = |at: u32, start: u32| at.abs_diff(at.clamp(start, start + self.width() - 1));
        distance(x, self.x).pow(2) + distance(z, self.z).pow(2)
    }
}

/// The blocks of one tree.
pub struct Tree {
    size: Size,
    /// The ground below the trunk.
    feet: Vec<BlockPos>,
    /// From the lowest block on.
    trunk: Vec<BlockPos>,
    branches: Vec<(BlockPos, Facing)>,
    /// Where there are leaves, and how each part is turned.
    crowns: Vec<(BlockPos, Crown, Turn)>,
    /// How the leaves look, as in [`BlockState::of_tree`].
    tone: Facing,
}

/// Whether x and z are swapped, and whether each is mirrored after that.
type Turn = [bool; 3];

fn turned([x, z]: [i32; 2], [swap, mirror_x, mirror_z]: Turn) -> [i32; 2] {
    let [x, z] = if swap { [z, x] } else { [x, z] };
    [if mirror_x { -x } else { x }, if mirror_z { -z } else { z }]
}

impl Tree {
    /// The places of its trunk. The first is the lowest, on the ground.
    pub fn trunk(&self) -> &[BlockPos] {
        &self.trunk
    }

    /// The places that leaves can take, which wood or the ground can take instead. Some come twice.
    fn leaves(&self) -> impl Iterator<Item = BlockPos> {
        (self.crowns.iter()).flat_map(|&(end, crown, turn)| {
            (crown.iter()).flat_map(move |&(up, middle, radius_squared)| {
                let [middle_x, middle_z] = turned(middle, turn);
                let reach = (0..).find(|reach: &i32| reach.pow(2) > radius_squared);
                let reach = reach.unwrap_or(0);
                (-reach..=reach)
                    .flat_map(move |z| (-reach..=reach).map(move |x| [x, z]))
                    .filter(move |[x, z]| x.pow(2) + z.pow(2) <= radius_squared)
                    .filter_map(move |[x, z]| moved(end, [middle_x + x, up, middle_z + z]))
            })
        })
    }
}

fn moved(pos: BlockPos, [x, y, z]: [i32; 3]) -> Option<BlockPos> {
    BlockPos::new(pos.x() as i32 + x, pos.y() as i32 + y, pos.z() as i32 + z)
}

/// Generates the chunks of one world.
#[derive(Debug)]
pub struct WorldGenerator {
    seed: u64,
    settings: Settings<u16>,
    spawn: BlockPos,
    deposits: Vec<Deposit>,
    herds: Vec<PlotPos>,
    forests: Vec<Forest>,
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
        let mut quadrants = [0, 1, 2, 3];
        Random::new(seed, Purpose::Quadrants, [0; 4]).shuffle(&mut quadrants);
        // The kinds of deposit lack at least the first two.
        let deposits = place_deposits(seed, &settings, spawn, quadrants);
        let herds = place_herds(seed, &settings, spawn, &deposits, quadrants[2]);
        let forests = place_forests(seed, &settings, spawn, &deposits, &herds, quadrants[3]);
        Ok(Self {
            seed,
            settings,
            spawn,
            deposits,
            herds,
            forests,
        })
    }

    /// Where new players stand: the empty block above open, level ground.
    pub fn spawn(&self) -> BlockPos {
        self.spawn
    }

    pub fn deposits(&self) -> &[Deposit] {
        &self.deposits
    }

    /// The plot of each herd. No two are the same.
    pub fn herds(&self) -> &[PlotPos] {
        &self.herds
    }

    /// Height of the highest ground block at `x`, `z`, as it was generated.
    pub fn ground(&self, x: u32, z: u32) -> u32 {
        ground_height(self.seed, &self.settings, x, z)
    }

    pub fn forests(&self) -> &[Forest] {
        &self.forests
    }

    /// How long a tree in a forest is gone before it grows back, in minutes.
    pub fn regrow_minutes(&self, tree: &Tree) -> u16 {
        let minutes = &self.settings.forests.regrow_minutes;
        match tree.size {
            Size::Small => minutes.small,
            Size::Middle => minutes.middle,
            Size::Old => minutes.old,
        }
    }

    /// The number of the block that trunks are made of.
    pub fn trunk(&self) -> u16 {
        self.settings.trees.trunk
    }

    /// Generates one chunk. The result depends only on the position and this generator.
    pub fn chunk(&self, pos: ChunkPos) -> Chunk {
        let corner = [pos.x(), pos.y(), pos.z()].map(|at| at * CHUNK_SIZE);
        Chunk::from_numbers(self.area(corner).blocks)
    }

    /// Generates as much as a chunk, from any place on.
    fn area(&self, corner: [u32; 3]) -> Area {
        let mut area = Area::new(corner);
        // Later steps replace blocks of earlier ones, so the order matters. Each step
        // covers everything that reaches into the chunk, wherever it starts.
        self.add_ground(&mut area);
        self.add_seams(&mut area);
        self.add_bottom(&mut area);
        self.add_deposits_and_plants(&mut area);
        self.add_trees(&mut area);
        area
    }

    /// The tree of a forest whose trunk is at this place, if there is one.
    pub fn forest_tree(&self, pos: BlockPos) -> Option<Tree> {
        let stems = self.stems_near(Grid::Forest, [pos.x(), pos.z()], 1);
        (stems.iter())
            .find(|stem| stem.distance_squared(pos.x(), pos.z()) == 0)
            .map(|stem| self.grow(Grid::Forest, stem))
            .filter(|tree| tree.trunk.contains(&pos))
    }

    /// The blocks that a tree needs to be whole after all its wood was cut. `None` if it has no room:
    /// where it was and one block around it, there may only be nothing or what was generated there.
    /// So whatever a player built keeps it away. The same goes for land that is not loaded.
    pub fn regrow(
        &self,
        tree: &Tree,
        block_at: impl Fn(BlockPos) -> Option<u16>,
    ) -> Option<Vec<(BlockPos, u16)>> {
        // All of the trunk was gone, so a player placed what is there now.
        if (tree.trunk.iter()).any(|&pos| block_at(pos) != Some(AIR)) {
            return None;
        }
        let mut blocks: Vec<_> = self.blocks_of(tree).collect();
        // What was generated there, from one block below the tree on.
        let corner = |axis: fn(BlockPos) -> u32, size: u32| {
            let lowest = blocks.iter().map(|&(pos, _)| axis(pos)).min();
            let start = lowest.unwrap_or(0).saturating_sub(1);
            start.min(size - CHUNK_SIZE)
        };
        let area = self.area([
            corner(BlockPos::x, WORLD_SIZE),
            corner(BlockPos::y, WORLD_HEIGHT),
            corner(BlockPos::z, WORLD_SIZE),
        ]);
        // Without the leaves where the ground or other trees come first.
        blocks.retain(|&(pos, block)| area.get(pos) == Some(block));
        blocks.sort_unstable_by_key(|&(pos, _)| (pos.y(), pos.z(), pos.x()));
        blocks.dedup();

        let around = |at: u32| at as i32 - 1..=at as i32 + 1;
        let has_room = |pos: BlockPos| {
            let mut places = around(pos.y()).flat_map(|y| {
                around(pos.z())
                    .flat_map(move |z| around(pos.x()).filter_map(move |x| BlockPos::new(x, y, z)))
            });
            places.all(|pos| {
                let block = block_at(pos);
                let number = |block| BlockState::of(block).number;
                block.is_some()
                    && (block == Some(AIR) || block.map(number) == area.get(pos).map(number))
            })
        };
        let mut feet = tree.feet.iter();
        let stands = feet.all(|&foot| block_at(foot).is_some_and(|block| block != AIR));
        (stands && blocks.iter().all(|&(pos, _)| has_room(pos))).then_some(blocks)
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
            let radii = seam.levels.iter().map(|level| level.radius);
            let reach = radii.fold(0.0, f32::max) as u32;
            let most = seam.levels.iter().map(|level| level.percent).max();
            for cell_y in cells(area.y, reach, spacing) {
                for cell_z in cells(area.z, reach, spacing) {
                    for cell_x in cells(area.x, reach, spacing) {
                        let cell = [kind, cell_x, cell_y, cell_z];
                        let mut random = Random::new(self.seed, Purpose::Seam, cell);
                        let share = random.below(100);
                        // Finding the ground takes longest, so not for what is empty at any depth.
                        if most.is_none_or(|most| share >= most.into()) {
                            continue;
                        }
                        let x = cell_x * spacing + random.below(spacing);
                        let y = cell_y * spacing + random.below(spacing);
                        let z = cell_z * spacing + random.below(spacing);
                        let ground = ground_height(self.seed, &self.settings, x, z);
                        let mut levels = seam.levels.iter().rev();
                        let level = levels.find(|level| y + u32::from(level.depth) <= ground);
                        if let Some(level) = level.filter(|level| share < level.percent.into()) {
                            self.add_pocket(area, level.block, level.radius, [x, y, z]);
                        }
                    }
                }
            }
        }
    }

    /// Replaces the rock in a ball with `block`.
    fn add_pocket(&self, area: &mut Area, block: u16, radius: f32, center: [u32; 3]) {
        let [cx, cy, cz] = center;
        let reach = radius as u32;
        for y in overlap(area.y, cy, reach) {
            for z in overlap(area.z, cz, reach) {
                for x in overlap(area.x, cx, reach) {
                    let distance_squared =
                        x.abs_diff(cx).pow(2) + y.abs_diff(cy).pow(2) + z.abs_diff(cz).pow(2);
                    let rock_top = area.ground(x, z) - u32::from(self.settings.soil_depth);
                    if distance_squared as f32 <= radius * radius && y < rock_top {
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
        let mut trees = Vec::new();
        let middle = [area.x, area.z].map(|at| at + CHUNK_SIZE / 2);
        let reach = CHUNK_SIZE / 2 + LEAF_REACH;
        for grid in [Grid::Single, Grid::Forest] {
            for stem in self.stems_near(grid, middle, reach) {
                let is_above = stem.ground >= area.y + CHUNK_SIZE;
                if !is_above && stem.ground + TREE_HEIGHT >= area.y {
                    trees.push(self.grow(grid, &stem));
                }
            }
        }

        // All leaves come before all wood, so trees that touch keep their wood.
        for tree in &trees {
            let block = self.leaves_of(tree);
            for pos in tree.leaves() {
                if area.has_column(pos.x(), pos.z()) && pos.y() > area.ground(pos.x(), pos.z()) {
                    area.set(pos.x(), pos.y(), pos.z(), block);
                }
            }
        }
        for (pos, block) in trees.iter().flat_map(|tree| self.wood_of(tree)) {
            area.set(pos.x(), pos.y(), pos.z(), block);
        }
    }

    fn blocks_of(&self, tree: &Tree) -> impl Iterator<Item = (BlockPos, u16)> {
        let leaves = self.leaves_of(tree);
        self.wood_of(tree)
            .chain(tree.leaves().map(move |pos| (pos, leaves)))
    }

    fn leaves_of(&self, tree: &Tree) -> u16 {
        BlockState::of_tree(self.settings.trees.leaves, tree.tone).value()
    }

    fn wood_of(&self, tree: &Tree) -> impl Iterator<Item = (BlockPos, u16)> {
        let trunk = self.settings.trees.trunk;
        let branch = move |&(pos, facing): &(BlockPos, Facing)| {
            (pos, BlockState::of_tree(trunk, facing).value())
        };
        (tree.trunk.iter().map(move |&pos| (pos, trunk))).chain(tree.branches.iter().map(branch))
    }

    /// All trees with their trunk in a square of columns. Some more can come with them.
    fn stems_near(&self, grid: Grid, [x, z]: [u32; 2], reach: u32) -> Vec<Stem> {
        let spacing = u32::from(match grid {
            Grid::Single => self.settings.trees.spacing,
            Grid::Forest => self.settings.forests.spacing,
        });
        // Most land has no forest near.
        let is_near = |forest: &&Forest| forest.is_near(x, z, 2 * (reach + spacing));
        let forests: Vec<_> = self.forests.iter().filter(is_near).collect();
        if matches!(grid, Grid::Forest) && forests.is_empty() {
            return Vec::new();
        }
        let cells = |at: u32| at.saturating_sub(reach) / spacing..=(at + reach) / spacing;
        cells(z)
            .flat_map(|cell_z| cells(x).map(move |cell_x| (cell_x, cell_z)))
            .filter_map(|(cell_x, cell_z)| match grid {
                Grid::Single => self.single_tree(cell_x, cell_z),
                Grid::Forest => self.tree_of_forest(&forests, cell_x, cell_z),
            })
            .collect()
    }

    /// The tree in one square of the grid of single trees, if it has one.
    fn single_tree(&self, cell_x: u32, cell_z: u32) -> Option<Stem> {
        let Trees {
            spacing, percent, ..
        } = self.settings.trees;
        let mut random = Random::new(self.seed, Purpose::Tree, [cell_x, cell_z, 0, 0]);
        if !random.percent(percent) {
            return None;
        }
        let spacing = u32::from(spacing);
        let (size, trunk) = match random.below(100) {
            ..68 => (Size::Small, 4 + random.below(3)),
            68..95 => (Size::Middle, 7 + random.below(3)),
            _ => (Size::Old, 12 + random.below(4)),
        };
        // The thick trunk of an old tree does not touch one in the next square.
        let gap = if size == Size::Old { 1 } else { 0 };
        let mut place = |cell| cell * spacing + gap + random.below(spacing - 3 * gap);
        let (x, z) = (place(cell_x), place(cell_z));
        // Trees of forests come first, and their branches need room.
        if !(self.stems_near(Grid::Forest, [x, z], RIVAL_REACH)).is_empty() {
            return None;
        }
        self.stem(random, [x, z], size, trunk)
    }

    /// The tree in one square of the grid of trees in forests, if it has one.
    fn tree_of_forest(&self, forests: &[&Forest], cell_x: u32, cell_z: u32) -> Option<Stem> {
        let Forests {
            spacing, percent, ..
        } = self.settings.forests;
        let mut random = Random::new(self.seed, Purpose::ForestTree, [cell_x, cell_z, 0, 0]);
        let has_tree = random.percent(percent);
        // Old trees keep a distance from each other.
        let age = |x, z| Random::new(self.seed, Purpose::OldTree, [x, z, 0, 0]).next();
        let own_age = age(cell_x, cell_z);
        let near = |cell: u32| cell.saturating_sub(2)..=cell + 2;
        let is_old = near(cell_z).all(|z| near(cell_x).all(|x| age(x, z) <= own_age));
        if !has_tree && !is_old {
            return None;
        }
        let spacing = u32::from(spacing);
        let (size, trunk) = match random.below(100) {
            _ if is_old => (Size::Old, 14 + random.below(5)),
            ..50 => (Size::Small, 5 + random.below(2)),
            _ => (Size::Middle, 7 + random.below(5)),
        };
        // So that there is a way between all trunks.
        let gap = if size == Size::Old { 2 } else { 1 };
        let x = cell_x * spacing + random.below(spacing - gap);
        let z = cell_z * spacing + random.below(spacing - gap);
        if !forests.iter().any(|forest| forest.covers(x, z)) {
            return None;
        }
        self.stem(random, [x, z], size, trunk)
    }

    /// A tree with its trunk in this column, unless it cannot be there.
    fn stem(&self, random: Random, [x, z]: [u32; 2], size: Size, trunk: u32) -> Option<Stem> {
        let reach = match size {
            Size::Small => 3,
            Size::Middle => 5,
            Size::Old => LEAF_REACH,
        };
        // Whole trees only, and none that hide a deposit.
        let inside = reach..WORLD_SIZE - reach;
        let blocked = !inside.contains(&x)
            || !inside.contains(&z)
            || self.in_spawn_clearing(x, z)
            || (self.deposits.iter()).any(|deposit| deposit.is_near(x, z, reach));
        (!blocked).then(|| Stem {
            x,
            z,
            ground: ground_height(self.seed, &self.settings, x, z),
            trunk,
            size,
            random,
        })
    }

    /// Works out all of a tree.
    fn grow(&self, grid: Grid, stem: &Stem) -> Tree {
        let mut random = stem.random.clone();
        let mut tree = Tree {
            size: stem.size,
            feet: Vec::new(),
            trunk: Vec::new(),
            branches: Vec::new(),
            crowns: Vec::new(),
            tone: Facing::ALL[0],
        };
        if random.percent(self.settings.trees.autumn_percent) {
            tree.tone = Facing::ALL[1 + random.below(3) as usize];
        }
        let block = |x: u32, y: u32, z: u32| BlockPos::new(x as i32, y as i32, z as i32);
        for [x, z] in stem.columns() {
            let ground = ground_height(self.seed, &self.settings, x, z);
            tree.feet.extend(block(x, ground, z));
            let heights = ground + 1..=stem.top();
            tree.trunk.extend(heights.filter_map(|y| block(x, y, z)));
        }

        let (crowns, tufts) = match stem.size {
            Size::Small => (SMALL_CROWNS, SMALL_CROWNS),
            Size::Middle => (MIDDLE_CROWNS, MIDDLE_TUFTS),
            Size::Old => (OLD_CROWNS, OLD_TUFTS),
        };
        let mut leaves = |random: &mut Random, end, crowns: &[Crown]| {
            let crown = crowns[random.below(crowns.len() as u32) as usize];
            let turn = [0; 3].map(|_| random.below(2) == 1);
            tree.crowns.push((end, crown, turn));
        };
        if let Some(top) = block(stem.x, stem.top(), stem.z) {
            leaves(&mut random, top, crowns);
        }
        if stem.size == Size::Small {
            return tree;
        }

        let rivals = self.stems_near(grid, [stem.x, stem.z], RIVAL_REACH);
        // From the lowest on, to all sides of the trunk in turn. Lower ones are longer.
        let mut ways = [0, 1, 2, 3];
        random.shuffle(&mut ways);
        let mut ways = ways.into_iter().cycle();
        let mut height = LOWEST_BRANCH + random.below(2);
        while let Some(way) = ways.next().filter(|_| height + 3 <= stem.trunk) {
            let length = match stem.size {
                Size::Old => 5 - (2 * height / stem.trunk) - random.below(2),
                _ => 2 + random.below(2),
            };
            let branch = self.branch(&mut random, stem, &rivals, way, height, length);
            // Otherwise it would be only a stump.
            if let Some(&(end, _)) = branch.last().filter(|_| branch.len() > 1) {
                leaves(&mut random, end, tufts);
                tree.branches.extend(branch);
            }
            height += match stem.size {
                Size::Old => 1 + random.below(4) / 3,
                _ => 2,
            };
        }
        tree
    }

    /// The blocks of a branch from the trunk to its end, with the way each grows. It ends where
    /// another tree is nearer, so that no two trees share any wood.
    fn branch(
        &self,
        random: &mut Random,
        stem: &Stem,
        rivals: &[Stem],
        way: usize,
        height: u32,
        length: u32,
    ) -> Vec<(BlockPos, Facing)> {
        let main = Facing::ALL[way];
        let side = Facing::ALL[(way + 1 + 2 * random.below(2) as usize) % 4];
        let last = stem.width() - 1;
        // On the side of the trunk where it starts.
        let mut across = || random.below(last + 1);
        let [x, z] = match main {
            Facing::East => [last, across()],
            Facing::West => [0, across()],
            Facing::South => [across(), last],
            Facing::North => [across(), 0],
        };
        let mut blocks = Vec::new();
        let (x, y, z) = (stem.x + x, stem.ground + height, stem.z + z);
        let mut at = BlockPos::new(x as i32, y as i32, z as i32);
        for step in 0..length {
            let facing = if step > 0 && random.percent(45) {
                side
            } else {
                main
            };
            let rises = random.percent(60) && at.is_some_and(|at| at.y() + 1 < stem.top());
            let [x, _, z] = facing.direction();
            at = at.and_then(|at| moved(at, [x, i32::from(rises), z]));
            let Some(pos) = at else { break };
            let own = stem.distance_squared(pos.x(), pos.z());
            let is_free = rivals.iter().all(|rival| {
                (rival.x, rival.z) == (stem.x, stem.z)
                    || rival.top() + 1 < pos.y()
                    || own < rival.distance_squared(pos.x(), pos.z())
            });
            if !is_free || pos.y() <= ground_height(self.seed, &self.settings, pos.x(), pos.z()) {
                break;
            }
            blocks.push((pos, facing));
        }
        blocks
    }

    fn in_spawn_clearing(&self, x: u32, z: u32) -> bool {
        x.abs_diff(self.spawn.x()) <= SPAWN_CLEARING && z.abs_diff(self.spawn.z()) <= SPAWN_CLEARING
    }
}

/// The land is divided into squares that hold up to one tree each, twice with different sizes.
#[derive(Clone, Copy)]
enum Grid {
    Single,
    Forest,
}

/// The chunk being generated, or as much land from another place on. Its methods take world coordinates.
struct Area {
    /// The lowest block.
    x: u32,
    y: u32,
    z: u32,
    /// In the order of [`LocalPos::index`].
    blocks: Vec<u16>,
    /// Height of the highest ground block of each column, in the order of `columns`.
    ground: Vec<u32>,
}

impl Area {
    fn new([x, y, z]: [u32; 3]) -> Self {
        Self {
            x,
            y,
            z,
            blocks: vec![AIR; chunk::VOLUME],
            ground: Vec::with_capacity((CHUNK_SIZE * CHUNK_SIZE) as usize),
        }
    }

    fn columns(&self) -> impl Iterator<Item = (u32, u32)> + use<> {
        let (start_x, start_z) = (self.x, self.z);
        (start_z..start_z + CHUNK_SIZE)
            .flat_map(move |z| (start_x..start_x + CHUNK_SIZE).map(move |x| (x, z)))
    }

    /// Only for columns inside the area.
    fn ground(&self, x: u32, z: u32) -> u32 {
        self.ground[((z - self.z) * CHUNK_SIZE + (x - self.x)) as usize]
    }

    fn has_column(&self, x: u32, z: u32) -> bool {
        let is_in = |at: u32, start: u32| (start..start + CHUNK_SIZE).contains(&at);
        is_in(x, self.x) && is_in(z, self.z)
    }

    /// Where a block is in the area, if it is there.
    fn local(&self, x: u32, y: u32, z: u32) -> Option<LocalPos> {
        let local = |at: u32, start: u32| at as i32 - start as i32;
        LocalPos::new(local(x, self.x), local(y, self.y), local(z, self.z))
    }

    /// Does nothing outside the area.
    fn set(&mut self, x: u32, y: u32, z: u32, block: u16) {
        if let Some(pos) = self.local(x, y, z) {
            self.blocks[pos.index()] = block;
        }
    }

    fn get(&self, pos: BlockPos) -> Option<u16> {
        Some(self.blocks[self.local(pos.x(), pos.y(), pos.z())?.index()])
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
            f64::from(hills.height)
                * noise(seed, Purpose::Hills, layer, u32::from(hills.size), x, z)
        })
        .sum();
    u32::from(settings.base_height) + hills as u32
}

/// Smooth noise from 0 to 1: random values at grid points `size` apart, blended between.
fn noise(seed: u64, purpose: Purpose, layer: u32, size: u32, x: u32, z: u32) -> f64 {
    let value = |x, z| Random::new(seed, purpose, [layer, x, z, 0]).fraction();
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

/// Places all deposits so that, with the herds and forests, no quadrant has every resource.
///
/// Each kind skips one quadrant and forms one cluster in each of the others. With herds and forests,
/// there are at least as many kinds as quadrants, so every quadrant is skipped by some kind.
fn place_deposits(
    seed: u64,
    settings: &Settings<u16>,
    spawn: BlockPos,
    quadrants: [u32; QUADRANTS],
) -> Vec<Deposit> {
    let mut random = Random::new(seed, Purpose::Deposits, [0; 4]);
    let width = u32::from(settings.deposits.width);
    let mut deposits = Vec::new();
    let mut free = Free {
        spawn,
        spawn_distance: settings.deposits.spawn_distance.into(),
        taken: HashSet::new(),
    };
    for (position, kind) in settings.deposits.kinds.iter().enumerate() {
        let skipped = quadrants[position % QUADRANTS];
        let mut remaining = usize::from(kind.count);
        let used = (0..QUADRANTS as u32).filter(|&quadrant| quadrant != skipped);
        for (clusters_left, quadrant) in (1..QUADRANTS).rev().zip(used) {
            let size = remaining.div_ceil(clusters_left);
            remaining -= size;
            for plot in cluster(&mut random, quadrant, size, &mut free) {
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

/// Which plots can still get a deposit.
struct Free {
    spawn: BlockPos,
    spawn_distance: u32,
    taken: HashSet<PlotPos>,
}

/// Picks `count` free plots close to a random place in the quadrant, and takes them.
fn cluster(random: &mut Random, quadrant: u32, count: usize, free: &mut Free) -> Vec<PlotPos> {
    let start_x = quadrant % 2 * QUADRANT_PLOTS;
    let start_z = quadrant / 2 * QUADRANT_PLOTS;
    let center_x = start_x + random.below(QUADRANT_PLOTS);
    let center_z = start_z + random.below(QUADRANT_PLOTS);

    let mut plots: Vec<_> = (start_z..start_z + QUADRANT_PLOTS)
        .flat_map(|z| (start_x..start_x + QUADRANT_PLOTS).map(move |x| (x, z)))
        .filter_map(|(x, z)| PlotPos::new(x as i32, z as i32))
        .filter(|&plot| {
            !free.taken.contains(&plot)
                && plot_distance_squared(plot, free.spawn) > free.spawn_distance.pow(2)
        })
        .map(|plot| {
            let distance_squared =
                plot.x().abs_diff(center_x).pow(2) + plot.z().abs_diff(center_z).pow(2);
            // The random factor leaves gaps, so a cluster is not one solid block of plots.
            (distance_squared * (1 + random.below(8)), plot)
        })
        .collect();
    plots.sort_unstable();
    let picked: Vec<_> = plots
        .into_iter()
        .take(count)
        .map(|(_, plot)| plot)
        .collect();
    free.taken.extend(&picked);
    picked
}

fn distance_squared(a: [u32; 2], b: [u32; 2]) -> u32 {
    a[0].abs_diff(b[0]).pow(2) + a[1].abs_diff(b[1]).pow(2)
}

/// A random place in the square around spawn where the first forest and the first herd can be.
fn near(spawn: [u32; 2], random: &mut Random) -> [u32; 2] {
    spawn.map(|at| at - FIRST[1] + random.below(2 * FIRST[1] + 1))
}

/// Whether the middle of the first forest or herd is not too far from spawn.
fn is_first(middle: [u32; 2], spawn: [u32; 2]) -> bool {
    distance_squared(middle, spawn) <= FIRST[1].pow(2)
}

/// The one of these whose middle is farthest from all others.
fn farthest<T>(
    tries: impl Iterator<Item = T>,
    others: &[T],
    middle: impl Fn(&T) -> [u32; 2],
) -> Option<T> {
    tries.max_by_key(|one| {
        let others = others.iter();
        others
            .map(|other| distance_squared(middle(other), middle(one)))
            .min()
    })
}

/// The column in the middle of a plot.
fn middle_of(plot: &PlotPos) -> [u32; 2] {
    [plot.x(), plot.z()].map(|at| at * PLOT_SIZE + PLOT_SIZE / 2)
}

/// Places the first herd near spawn, in any quadrant, and spreads the others over all quadrants but
/// one, like forests.
fn place_herds(
    seed: u64,
    settings: &Settings<u16>,
    spawn: BlockPos,
    deposits: &[Deposit],
    skipped: u32,
) -> Vec<PlotPos> {
    let mut random = Random::new(seed, Purpose::Herds, [0; 4]);
    let quadrants: Vec<_> = (0..QUADRANTS as u32).filter(|&q| q != skipped).collect();
    let mut herds: Vec<PlotPos> = Vec::new();
    for _ in 0..settings.herds.count {
        let is_free = |plot: &PlotPos, from_spawn: u32| {
            plot_distance_squared(*plot, spawn) >= from_spawn.pow(2)
                && !herds.contains(plot)
                && !deposits.iter().any(|deposit| deposit.plot == *plot)
        };
        let herd = if herds.is_empty() {
            let spawn = [spawn.x(), spawn.z()];
            let mut tries = (0..FIRST_TRIES).filter_map(|_| {
                let [x, z] = near(spawn, &mut random).map(|at| (at / PLOT_SIZE) as i32);
                PlotPos::new(x, z)
            });
            tries.find(|plot| is_first(middle_of(plot), spawn) && is_free(plot, FIRST[0]))
        } else {
            let tries = (0..TRIES).filter_map(|_| {
                let quadrant = quadrants[random.below(quadrants.len() as u32) as usize];
                let [x, z] = [quadrant % 2, quadrant / 2]
                    .map(|start| (start * QUADRANT_PLOTS + random.below(QUADRANT_PLOTS)) as i32);
                PlotPos::new(x, z)
            });
            let tries = tries.filter(|plot| is_free(plot, settings.deposits.spawn_distance.into()));
            farthest(tries, &herds, middle_of)
        };
        herds.extend(herd);
    }
    herds
}

/// Places the first forest near spawn, in any quadrant, and spreads the others over all quadrants
/// but one.
fn place_forests(
    seed: u64,
    settings: &Settings<u16>,
    spawn: BlockPos,
    deposits: &[Deposit],
    herds: &[PlotPos],
    skipped: u32,
) -> Vec<Forest> {
    let mut random = Random::new(seed, Purpose::Forests, [0; 4]);
    let quadrants: Vec<_> = (0..QUADRANTS as u32).filter(|&q| q != skipped).collect();
    let spawn = [spawn.x(), spawn.z()];
    let mut forests: Vec<Forest> = Vec::new();
    for plots in settings.forests.widths() {
        let is_free = |forest: &Forest, from_spawn: u32| {
            let is_away = |place, distance: u32| {
                distance_squared(forest.middle, place) >= (forest.reach() + distance).pow(2)
            };
            let hides = |deposit: &Deposit| {
                let middle = [deposit.x, deposit.z].map(|at| at + deposit.width / 2);
                forest.is_near(middle[0], middle[1], deposit.width)
            };
            // Animals need open land.
            let has_herd = |herd: &PlotPos| {
                let [x, z] = middle_of(herd);
                forest.is_near(x, z, PLOT_SIZE / 2)
            };
            is_away(spawn, from_spawn)
                && forests
                    .iter()
                    .all(|other| is_away(other.middle, other.reach()))
                && !deposits.iter().any(hides)
                && !herds.iter().any(has_herd)
        };
        let forest = if forests.is_empty() {
            let mut tries = (0..FIRST_TRIES).map(|_| {
                let middle = near(spawn, &mut random);
                Forest::new(seed, &mut random, middle, plots)
            });
            tries.find(|forest| is_first(forest.middle, spawn) && is_free(forest, FIRST[0]))
        } else {
            let tries = (0..TRIES).map(|_| {
                let quadrant = quadrants[random.below(quadrants.len() as u32) as usize];
                let mut forest = Forest::new(seed, &mut random, [0; 2], plots);
                // All of it is in the quadrant.
                let reach = forest.reach();
                let width = WORLD_SIZE / 2;
                forest.middle = [quadrant % 2, quadrant / 2]
                    .map(|start| start * width + reach + random.below(width - 2 * reach));
                forest
            });
            let tries =
                tries.filter(|forest| is_free(forest, settings.deposits.spawn_distance.into()));
            farthest(tries, &forests, Forest::middle)
        };
        forests.extend(forest);
    }
    forests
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
    ForestTree,
    ForestEdge,
    OldTree,
    Forests,
    Quadrants,
    Herds,
}

/// Random numbers that depend only on the seed, purpose and place.
#[derive(Clone)]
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
