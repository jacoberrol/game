//! Which block a player looks at, and where blocks can be dug and placed.
//!
//! The functions read the world through `block_at`, which returns `None` where the chunk is
//! not loaded.

use std::fmt;

use serde::Deserialize;

use crate::block::{BlockState, Facing};
use crate::catalog::{AIR, Block, Catalog, Dig, Item, ItemNumbers};
use crate::herds::{self, Stand};
use crate::movement::{self, Input, Space, Spaces};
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

/// The rules for digging, placing and using one world's blocks.
#[derive(Debug, Clone)]
pub struct BlockRules {
    settings: Settings,
    spaces: Spaces,
    /// Indexed by item number. `None` for air and for what is not in the catalog.
    items: Vec<Option<Item>>,
}

impl BlockRules {
    pub fn new(settings: Settings, catalog: &Catalog, numbers: &ItemNumbers) -> Self {
        let mut items = vec![None; usize::from(AIR) + 1];
        items.extend((numbers.entries()).map(|(_, id)| catalog.item(id).cloned()));
        Self {
            settings,
            spaces: Spaces::new(catalog, numbers),
            items,
        }
    }

    /// How to dig a block, or `None` if it cannot be dug.
    pub fn dig(&self, block: u16) -> Option<&Dig> {
        self.block(block)?.dig.as_ref()
    }

    /// How many items a block can store, or `None` if it is no storage.
    pub fn storage_limit(&self, block: u16) -> Option<u32> {
        Some(self.item(block)?.storage.as_ref()?.limit)
    }

    /// Whether a block is within reach of the eyes, in any direction.
    pub fn reaches(&self, eye: [f64; 3], block: BlockPos) -> bool {
        self.settings.reaches(eye, block)
    }

    /// The item that a block is.
    fn item(&self, block: u16) -> Option<&Item> {
        let number = BlockState::of(block).number;
        self.items.get(usize::from(number))?.as_ref()
    }

    fn block(&self, block: u16) -> Option<&Block> {
        self.item(block)?.block.as_ref()
    }

    fn is_door(&self, block: u16) -> bool {
        self.item(block).is_some_and(|item| item.door)
    }

    /// Whether players can point at a block instead of through it.
    fn is_target(&self, block: u16) -> bool {
        self.spaces.is_solid(Some(block)) || self.dig(block).is_some() || self.is_door(block)
    }

    /// Whether players can look out of a block that their eyes are in.
    fn is_seen_through_from_inside(&self, block: u16) -> bool {
        self.is_door(block) || self.item(block).is_some_and(|item| item.ladder)
    }

    /// Finds the first block within reach that is solid, can be dug or is a door. The look goes
    /// on through what is cut off a slope, and the side is where it came into the place of the
    /// block. What hangs from a slope into the empty place below belongs to the block above, and
    /// its side is the lower one, so that a new block goes into that place. An open door or a
    /// ladder that the eyes are in does not count. The angles are those
    /// of [`Input`]. Any values are safe.
    ///
    /// Finds nothing behind land that is not loaded.
    pub fn find_target(
        &self,
        eye: [f64; 3],
        yaw: f64,
        pitch: f64,
        block_at: impl Fn(BlockPos) -> Option<u16>,
    ) -> Option<Target> {
        self.find_target_along(eye, direction(yaw, pitch), block_at)
    }

    /// `direction` is one block long.
    fn find_target_along(
        &self,
        eye: [f64; 3],
        direction: [f64; 3],
        block_at: impl Fn(BlockPos) -> Option<u16>,
    ) -> Option<Target> {
        // Far outside the world, block positions could overflow. This refuses NaN too.
        if !eye.iter().all(|value| value.abs() < 1e6) {
            return None;
        }

        let mut place = eye.map(|value| value.floor() as i32);
        let mut side = None;
        // How far away the look came into the place.
        let mut entered = 0.0;
        loop {
            let [x, y, z] = place;
            // The look leaves the place through the closest of the three sides it can leave by.
            let distance = |axis: usize| {
                let edge = place[axis] + i32::from(direction[axis] > 0.0);
                if direction[axis] == 0.0 {
                    f64::INFINITY
                } else {
                    (f64::from(edge) - eye[axis]) / direction[axis]
                }
            };
            let axis = (0..3).min_by(|&a, &b| distance(a).total_cmp(&distance(b)))?;
            let left = distance(axis).min(self.settings.reach);
            if let Some(block) = BlockPos::new(x, y, z)
                && let there = block_at(block)?
                && let from = [0, 1, 2].map(|axis| eye[axis] - f64::from(place[axis]))
            {
                match self.spaces.space(block, &block_at) {
                    Space::Slope(slope) if slope.is_hit(from, direction, [entered, left]) => {
                        // What hangs into an empty place is a part of the block above it.
                        let hangs = there == AIR;
                        let above = neighbor(block, UP).filter(|_| hangs);
                        return Some(Target {
                            block: above.unwrap_or(block),
                            side: if hangs { Some(DOWN) } else { side },
                        });
                    }
                    Space::Slope(_) => {}
                    _ if self.is_target(there)
                        && (side.is_some() || !self.is_seen_through_from_inside(there)) =>
                    {
                        return Some(Target { block, side });
                    }
                    _ => {}
                }
            }
            if distance(axis) > self.settings.reach {
                return None;
            }
            entered = distance(axis);
            let next = if direction[axis] > 0.0 { 1 } else { -1 };
            place[axis] += next;
            let mut hit = [0; 3];
            hit[axis] = -next;
            side = Some(hit);
        }
    }

    /// How far away a player sees an animal in the look direction, if it is within reach and no
    /// block is in front of it. It counts as larger by `margin` on all sides. Any values are safe.
    pub fn sees_animal(
        &self,
        eye: [f64; 3],
        yaw: f64,
        pitch: f64,
        animal: &Stand,
        margin: f64,
        block_at: impl Fn(BlockPos) -> Option<u16>,
    ) -> Option<f64> {
        let direction = direction(yaw, pitch);
        let (away, nearest) = animal.meets(eye, direction, margin)?;
        if away > self.settings.reach {
            return None;
        }
        // The animal itself must be in sight, because the margin can reach past a block.
        let to = [0, 1, 2].map(|axis| nearest[axis] - eye[axis]);
        let distance = to.iter().map(|part| part * part).sum::<f64>().sqrt();
        if distance < 1e-6 {
            return Some(away);
        }
        let direction = to.map(|part| part / distance);
        let is_hidden = self
            .find_target_along(eye, direction, block_at)
            .is_some_and(|target| {
                let low = [target.block.x(), target.block.y(), target.block.z()].map(f64::from);
                let high = low.map(|low| low + 1.0);
                herds::meets(eye, direction, low, high).is_some_and(|block| block < distance - 1e-6)
            });
        (!is_hidden).then_some(away)
    }

    /// Whether a player can place a block: in an empty place within reach, next to another block,
    /// and not inside a player if it is solid. No slope that it changes may leave a player without
    /// room. What is not a block cannot be placed.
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
        // The block can also change the slopes around it.
        let has_room = |player, block_at: &dyn Fn(BlockPos) -> Option<u16>| {
            movement::has_room(movement, player, |pos| self.spaces.space(pos, block_at))
        };
        let is_closed_in = |player| {
            has_room(player, &block_at)
                && !has_room(player, &|pos| {
                    if pos == place {
                        Some(block)
                    } else {
                        block_at(pos)
                    }
                })
        };
        self.reaches(movement.eye(builder), place)
            && block_at(place) == Some(AIR)
            && neighbors.any(is_block)
            && !(players.iter().chain([&builder])).any(|&player| {
                kind.solid && movement.is_in_block(player, place) || is_closed_in(player)
            })
    }

    /// The value of a block that a player places who looks along `yaw` at this side of another
    /// block. `item` is the number of its item.
    ///
    /// Doors and storages face the player, and ladders face away from the wall they are on.
    pub fn placed(
        &self,
        item: u16,
        yaw: f64,
        side: [i32; 3],
        place: BlockPos,
        block_at: impl Fn(BlockPos) -> Option<u16>,
    ) -> u16 {
        let mut state = BlockState::of(item);
        let Some(kind) = self.item(item) else {
            return item;
        };
        if kind.ladder {
            state.facing = Facing::of_side(side).unwrap_or(Facing::towards(yaw));
        } else if kind.door || kind.storage.is_some() {
            state.facing = Facing::towards(yaw);
        }
        if kind.door {
            // It becomes part of the door below or above, which can be open.
            let others = [DOWN, UP].into_iter().filter_map(|way| {
                let there = BlockState::of(block_at(neighbor(place, way)?)?);
                there.matches(state).then_some(there.open)
            });
            state.open = others.into_iter().next().unwrap_or(false);
        }
        state.value()
    }

    /// Whether the block at a place is an open door, or `None` if it is no door.
    pub fn is_open(&self, block: u16) -> Option<bool> {
        self.is_door(block).then_some(BlockState::of(block).open)
    }

    /// The new blocks after opening or closing the door at a place: itself and those of the same
    /// kind above and below that face the same way. `None` if there is no door, or if a player is
    /// in the way of closing it. `players` has the positions of everyone near.
    pub fn turn_door(
        &self,
        movement: &movement::Settings,
        place: BlockPos,
        open: bool,
        players: &[[f64; 3]],
        block_at: impl Fn(BlockPos) -> Option<u16>,
    ) -> Option<Vec<(BlockPos, u16)>> {
        let door = block_at(place).filter(|&block| self.is_door(block))?;
        let door = BlockState::of(door);
        let is_part = |pos: &BlockPos| {
            block_at(*pos).is_some_and(|block| BlockState::of(block).matches(door))
        };
        let along = |way| {
            let next = move |pos: &BlockPos| neighbor(*pos, way);
            std::iter::successors(next(&place), next).take_while(is_part)
        };
        let parts: Vec<_> = ([place].into_iter().chain(along(UP)).chain(along(DOWN))).collect();
        let is_blocked =
            |part: &BlockPos| (players.iter()).any(|&player| movement.is_in_block(player, *part));
        if !open && parts.iter().any(is_blocked) {
            return None;
        }
        let value = BlockState { open, ..door }.value();
        Some(parts.into_iter().map(|part| (part, value)).collect())
    }
}

/// One block along a look direction, whose angles are those of [`Input`].
fn direction(yaw: f64, pitch: f64) -> [f64; 3] {
    let look = Input {
        yaw,
        pitch,
        ..Input::default()
    }
    .limited();
    let (sin, cos) = look.yaw.sin_cos();
    let (up, level) = look.pitch.sin_cos();
    [sin * level, up, -cos * level]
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

const UP: [i32; 3] = [0, 1, 0];
const DOWN: [i32; 3] = [0, -1, 0];
const SIDES: [[i32; 3]; 6] = [[1, 0, 0], [-1, 0, 0], UP, DOWN, [0, 0, 1], [0, 0, -1]];

/// The block next to a side, if it is inside the world.
fn neighbor(block: BlockPos, [x, y, z]: [i32; 3]) -> Option<BlockPos> {
    BlockPos::new(
        block.x() as i32 + x,
        block.y() as i32 + y,
        block.z() as i32 + z,
    )
}
