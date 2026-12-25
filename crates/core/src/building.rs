//! Which block a player looks at, and where blocks can be dug and placed.
//!
//! The functions read the world through `block_at`, which returns `None` where the chunk is
//! not loaded.

use std::collections::HashMap;
use std::fmt;

use serde::Deserialize;

use crate::catalog::{AIR, Block, Catalog, Dig, ItemNumbers};
use crate::movement::{self, Input, SolidBlocks};
use crate::position::BlockPos;

/// The numbers in `data/building.toml`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    reach: f64,
    carry_limit: u32,
}

impl Settings {
    /// Parses and checks the text of `building.toml`.
    pub fn parse(text: &str) -> Result<Self, SettingsError> {
        let settings: Self = toml::from_str(text).map_err(SettingsError::Syntax)?;
        // Not a number is in no range.
        if !(1.0..=16.0).contains(&settings.reach) {
            return Err(SettingsError::OutOfRange("reach must be from 1 to 16"));
        }
        if !(1..=1_000_000).contains(&settings.carry_limit) {
            return Err(SettingsError::OutOfRange(
                "carry_limit must be from 1 to 1000000",
            ));
        }
        Ok(settings)
    }

    /// The most items one player can carry, all kinds together.
    pub fn carry_limit(&self) -> u32 {
        self.carry_limit
    }

    /// Whether the closest point of a block is within reach of the eyes.
    pub fn reaches(&self, eye: [f64; 3], block: BlockPos) -> bool {
        let low = [block.x(), block.y(), block.z()].map(f64::from);
        let squares = [0, 1, 2].map(|axis| {
            let away = (low[axis] - eye[axis]).max(eye[axis] - low[axis] - 1.0);
            // Unlike `max`, this keeps NaN, which is never within reach.
            if away < 0.0 { 0.0 } else { away * away }
        });
        squares.iter().sum::<f64>() <= self.reach * self.reach
    }
}

#[derive(Debug)]
pub enum SettingsError {
    /// The text is not valid TOML or has wrong, missing or unknown fields.
    Syntax(toml::de::Error),
    /// A number is out of range. Holds the rule it breaks.
    OutOfRange(&'static str),
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Syntax(error) => write!(f, "invalid building settings: {error}"),
            Self::OutOfRange(rule) => write!(f, "invalid building settings: {rule}"),
        }
    }
}

impl std::error::Error for SettingsError {}

/// The digging and placing rules for one world's block numbers.
#[derive(Debug, Clone)]
pub struct BlockRules {
    settings: Settings,
    solid: SolidBlocks,
    /// Indexed by block number. `None` for air and for what is not a block in the catalog.
    blocks: Vec<Option<Block>>,
    /// By block number, for those that store items.
    storage_limits: HashMap<u16, u32>,
}

impl BlockRules {
    pub fn new(settings: Settings, catalog: &Catalog, numbers: &ItemNumbers) -> Self {
        let mut blocks = vec![None; usize::from(AIR) + 1];
        blocks.extend((numbers.entries()).map(|(_, id)| catalog.item(id)?.block.clone()));
        Self {
            settings,
            solid: SolidBlocks::new(catalog, numbers),
            blocks,
            storage_limits: (numbers.entries())
                .filter_map(|(number, id)| {
                    Some((number, catalog.item(id)?.storage.as_ref()?.limit))
                })
                .collect(),
        }
    }

    /// How to dig a block, or `None` if it cannot be dug.
    pub fn dig(&self, block: u16) -> Option<&Dig> {
        self.block(block)?.dig.as_ref()
    }

    /// How many items a block can store, or `None` if it is no storage.
    pub fn storage_limit(&self, block: u16) -> Option<u32> {
        self.storage_limits.get(&block).copied()
    }

    /// Whether a block is within reach of the eyes, in any direction.
    pub fn reaches(&self, eye: [f64; 3], block: BlockPos) -> bool {
        self.settings.reaches(eye, block)
    }

    fn block(&self, block: u16) -> Option<&Block> {
        self.blocks.get(usize::from(block))?.as_ref()
    }

    /// Whether players can point at a block instead of through it.
    fn is_target(&self, block: u16) -> bool {
        self.solid.is_solid(Some(block)) || self.dig(block).is_some()
    }

    /// Finds the first block within reach that is solid or can be dug. The angles are those of
    /// [`Input`]. Any values are safe.
    ///
    /// Finds nothing behind land that is not loaded.
    pub fn find_target(
        &self,
        eye: [f64; 3],
        yaw: f64,
        pitch: f64,
        block_at: impl Fn(BlockPos) -> Option<u16>,
    ) -> Option<Target> {
        // Far outside the world, block positions could overflow. This refuses NaN too.
        if !eye.iter().all(|value| value.abs() < 1e6) {
            return None;
        }
        let look = Input {
            yaw,
            pitch,
            ..Input::default()
        }
        .limited();
        let (sin, cos) = look.yaw.sin_cos();
        let (up, level) = look.pitch.sin_cos();
        let direction = [sin * level, up, -cos * level];

        let mut place = eye.map(|value| value.floor() as i32);
        let mut side = None;
        loop {
            let [x, y, z] = place;
            if let Some(block) = BlockPos::new(x, y, z)
                && self.is_target(block_at(block)?)
            {
                return Some(Target { block, side });
            }

            // Go on through the closest of the three sides the ray can leave by.
            let distance = |axis: usize| {
                let edge = place[axis] + i32::from(direction[axis] > 0.0);
                if direction[axis] == 0.0 {
                    f64::INFINITY
                } else {
                    (f64::from(edge) - eye[axis]) / direction[axis]
                }
            };
            let axis = (0..3).min_by(|&a, &b| distance(a).total_cmp(&distance(b)))?;
            if distance(axis) > self.settings.reach {
                return None;
            }
            let next = if direction[axis] > 0.0 { 1 } else { -1 };
            place[axis] += next;
            let mut hit = [0; 3];
            hit[axis] = -next;
            side = Some(hit);
        }
    }

    /// Whether a player can place a block: in an empty place within reach, next to another block,
    /// and not inside a player if it is solid. What is not a block cannot be placed.
    ///
    /// `builder` is the position of the player who places it, and `players` has those of everyone
    /// near. It does not matter whether the builder is among them.
    pub fn can_place(
        &self,
        movement: &movement::Settings,
        block: u16,
        place: BlockPos,
        builder: [f64; 3],
        players: &[[f64; 3]],
        block_at: impl Fn(BlockPos) -> Option<u16>,
    ) -> bool {
        let Some(kind) = self.block(block) else {
            return false;
        };
        let is_block = |pos| block_at(pos).is_some_and(|block| block != AIR);
        let mut neighbors = SIDES.iter().filter_map(|&side| neighbor(place, side));
        self.reaches(movement.eye(builder), place)
            && block_at(place) == Some(AIR)
            && neighbors.any(is_block)
            && !(kind.solid
                && (players.iter().chain([&builder]))
                    .any(|&player| movement.is_in_block(player, place)))
    }
}

/// The block a player looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub block: BlockPos,
    /// The direction the side that was hit faces, such as `[0, 1, 0]` for the top. `None` if
    /// the eyes are inside the block.
    pub side: Option<[i32; 3]>,
}

impl Target {
    /// The place in front of the side that was hit, if it is inside the world.
    pub fn in_front(&self) -> Option<BlockPos> {
        neighbor(self.block, self.side?)
    }
}

const SIDES: [[i32; 3]; 6] = [
    [1, 0, 0],
    [-1, 0, 0],
    [0, 1, 0],
    [0, -1, 0],
    [0, 0, 1],
    [0, 0, -1],
];

/// The block next to a side, if it is inside the world.
fn neighbor(block: BlockPos, [x, y, z]: [i32; 3]) -> Option<BlockPos> {
    BlockPos::new(
        block.x() as i32 + x,
        block.y() as i32 + y,
        block.z() as i32 + z,
    )
}
