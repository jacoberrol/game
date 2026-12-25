//! Moves a player by one tick. The client predicts with this and the server decides with it.
//!
//! Vectors are `[x, y, z]` as in [`position`](crate::position), in blocks and seconds.

use std::f64::consts::{FRAC_PI_2, TAU};
use std::fmt;

use serde::Deserialize;

use crate::block::BlockState;
use crate::catalog::{AIR, Catalog, ItemNumbers};
use crate::position::BlockPos;
use crate::slope::{Role, Slope};
use crate::{TICKS_PER_SECOND, WORLD_HEIGHT, WORLD_SIZE};

const TICK: f64 = 1.0 / TICKS_PER_SECOND as f64;
/// Just short of straight up.
const MAX_PITCH: f64 = FRAC_PI_2 - 0.01;
/// Space left to walls and ceilings, so that rounding never puts a player inside them.
const GAP: f64 = 1e-6;
/// Highest place to move a player to, in blocks. Well above the world, to fall from there.
const MAX_MOVE_HEIGHT: f64 = 512.0;
/// How far a place to move to can be inside something by rounding, in blocks. The camera has
/// 32-bit numbers, which are less exact than this at the far end of the world.
const ROUNDING: f64 = 0.001;
/// How much the height of a slope can differ by rounding, in blocks.
const SLOPE_ROUNDING: f64 = 1e-9;

const X: usize = 0;
const Y: usize = 1;
const Z: usize = 2;

/// The numbers in `data/movement.toml`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    width: f64,
    height: f64,
    eye_height: f64,
    walk_speed: f64,
    gravity: f64,
    top_fall_speed: f64,
    jump_height: f64,
    climb_speed: f64,
}

impl Settings {
    /// Parses and checks the text of `movement.toml`.
    pub fn parse(text: &str) -> Result<Self, SettingsError> {
        let settings: Self = toml::from_str(text).map_err(SettingsError::Syntax)?;
        settings.check_ranges()?;
        Ok(settings)
    }

    /// Comparisons with NaN are false, so these checks reject it too.
    fn check_ranges(&self) -> Result<(), SettingsError> {
        let check = |ok, rule| {
            if ok {
                Ok(())
            } else {
                Err(SettingsError::OutOfRange(rule))
            }
        };
        check(
            (0.1..=1.0).contains(&self.width),
            "width must be from 0.1 to 1",
        )?;
        check(
            (0.1..=4.0).contains(&self.height),
            "height must be from 0.1 to 4",
        )?;
        check(
            self.eye_height > 0.0 && self.eye_height < self.height,
            "eye_height must be above 0 and below height",
        )?;
        check(
            self.walk_speed > 0.0 && self.walk_speed <= 100.0,
            "walk_speed must be above 0 and at most 100",
        )?;
        check(
            (1.0..=100.0).contains(&self.gravity),
            "gravity must be from 1 to 100",
        )?;
        check(
            self.top_fall_speed > 0.0 && self.top_fall_speed <= 100.0,
            "top_fall_speed must be above 0 and at most 100",
        )?;
        check(
            self.jump_height > 1.0 && self.jump_height < 2.0,
            "jump_height must be above 1 and below 2, to jump one block and not two",
        )?;
        check(
            self.climb_speed > 0.0 && self.climb_speed <= 100.0,
            "climb_speed must be above 0 and at most 100",
        )
    }

    /// Width of a player along x and z.
    pub fn width(&self) -> f64 {
        self.width
    }

    pub fn height(&self) -> f64 {
        self.height
    }

    /// Height of the eyes above the feet.
    pub fn eye_height(&self) -> f64 {
        self.eye_height
    }

    /// Where the eyes of a player at `position` are.
    pub fn eye(&self, position: [f64; 3]) -> [f64; 3] {
        let [x, y, z] = position;
        [x, y + self.eye_height, z]
    }

    /// Whether any part of a player at `position` is in a block. Touching is not being in.
    pub fn is_in_block(&self, position: [f64; 3], block: BlockPos) -> bool {
        let body = Body {
            settings: self,
            position,
            space: |_| Space::Free,
        };
        let low = [block.x(), block.y(), block.z()].map(f64::from);
        (0..3).all(|axis| {
            let (start, end) = body.ends(axis);
            start < low[axis] + 1.0 && end > low[axis]
        })
    }

    /// The upward speed that peaks at exactly `jump_height` when moving in ticks.
    ///
    /// A jump rises by `rise`, then by `slowdown` less each tick. Over `ticks` ticks that is
    /// `ticks * rise - slowdown * ticks * (ticks - 1) / 2`, and `ticks` is the first count
    /// after which the player no longer rises.
    fn jump_speed(&self) -> f64 {
        let slowdown = self.gravity * TICK * TICK;
        let ticks = (((1.0 + 8.0 * self.jump_height / slowdown).sqrt() - 1.0) / 2.0).ceil();
        let rise = self.jump_height / ticks + slowdown * (ticks - 1.0) / 2.0;
        rise / TICK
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
            Self::Syntax(error) => write!(f, "invalid movement settings: {error}"),
            Self::OutOfRange(rule) => write!(f, "invalid movement settings: {rule}"),
        }
    }
}

impl std::error::Error for SettingsError {}

/// How a player can move in the place of a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Space {
    Free,
    Solid,
    /// Free, and players can climb there.
    Ladder,
    /// Solid up to its top. It can be whole, until the blocks around it change.
    Slope(Slope),
}

/// How players can move through one world's blocks.
#[derive(Debug, Clone)]
pub struct Spaces {
    /// Indexed by item number. Each is that of a closed and of an open block.
    spaces: Vec<[Space; 2]>,
    /// The same for whether the block forms slopes.
    slopes: Vec<bool>,
}

impl Spaces {
    pub fn new(catalog: &Catalog, numbers: &ItemNumbers) -> Self {
        let mut spaces = vec![[Space::Free; 2]; usize::from(AIR) + 1];
        spaces.extend(numbers.entries().map(|(_, id)| {
            let item = catalog.item(id);
            let is_solid = (item.and_then(|item| item.block.as_ref())).is_none_or(|b| b.solid);
            match item {
                Some(item) if item.door => [Space::Solid, Space::Free],
                Some(item) if item.ladder => [Space::Ladder; 2],
                _ if is_solid => [Space::Solid; 2],
                _ => [Space::Free; 2],
            }
        }));
        let mut slopes = vec![false; usize::from(AIR) + 1];
        slopes.extend(numbers.entries().map(|(_, id)| {
            let block = catalog.item(id).and_then(|item| item.block.as_ref());
            block.is_some_and(|block| block.slopes)
        }));
        Self { spaces, slopes }
    }

    /// What a block means for the slopes next to it. An open door is the same as a closed one.
    pub fn role(&self, block: Option<u16>) -> Role {
        let number = block.map(|block| BlockState::of(block).number);
        let slopes = number.and_then(|number| self.slopes.get(usize::from(number)));
        if slopes == Some(&true) {
            Role::Slope
        } else if self.is_solid(number) {
            Role::Solid
        } else {
            Role::Open
        }
    }

    /// The space at a place in the world, with its shape. `block_at` returns `None` where the chunk
    /// is not loaded.
    pub fn space(&self, pos: BlockPos, block_at: impl Fn(BlockPos) -> Option<u16>) -> Space {
        let block = block_at(pos);
        if self.role(block) != Role::Slope {
            return self.at(block);
        }
        Space::Slope(Slope::at(pos, |pos| self.role(block_at(pos))))
    }

    /// How players can move through a block that is no slope. `block` is `None` where the chunk is
    /// not loaded, which counts as solid. So does a block that is not in the catalog.
    pub fn at(&self, block: Option<u16>) -> Space {
        let find = |block| {
            let BlockState { number, open, .. } = BlockState::of(block);
            let spaces = self.spaces.get(usize::from(number))?;
            Some(spaces[usize::from(open)])
        };
        block.and_then(find).unwrap_or(Space::Solid)
    }

    pub fn is_solid(&self, block: Option<u16>) -> bool {
        self.at(block) == Space::Solid
    }
}

/// What a player wants to do in one tick. Any values are safe to pass to [`step`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Input {
    /// Walking to the right, from -1 to 1.
    pub right: f64,
    /// Walking forward, from -1 to 1.
    pub forward: f64,
    pub jump: bool,
    /// Radians, growing to the right. At 0 the player looks along negative Z.
    pub yaw: f64,
    /// Radians, growing upward.
    pub pitch: f64,
}

impl Input {
    /// The same input with everything in its allowed range: walking no faster than full
    /// speed, pitch short of straight up and down, and 0 for values that are not finite.
    pub fn limited(self) -> Self {
        let finite = |value: f64| if value.is_finite() { value } else { 0.0 };
        let (right, forward) = (finite(self.right), finite(self.forward));
        let length = right.hypot(forward).max(1.0);
        Self {
            right: right / length,
            forward: forward / length,
            jump: self.jump,
            yaw: finite(self.yaw).rem_euclid(TAU),
            pitch: finite(self.pitch).clamp(-MAX_PITCH, MAX_PITCH),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Player {
    /// The middle of the feet.
    pub position: [f64; 3],
    pub velocity: [f64; 3],
    pub on_ground: bool,
}

/// Moves a player by one tick. `space` must be solid for blocks that are not loaded, as in
/// [`Spaces::space`].
///
/// Slopes are walked up and down without a jump, as fast sideways as on level ground. If a slope
/// gets higher under a player, they are lifted onto it.
///
/// With the feet in a ladder, holding jump climbs, and otherwise the player sinks slowly.
///
/// A player who starts inside something solid does not fall and can only move out of it.
pub fn step(
    settings: &Settings,
    player: Player,
    input: Input,
    space: impl Fn(BlockPos) -> Space,
) -> Player {
    let input = input.limited();
    let mut body = Body {
        settings,
        position: player.position,
        space: &space,
    };

    let stuck = body.is_stuck() && !body.lift(1.0);
    let [x, y, z] = body.position.map(|value| value.floor() as i32);
    let on_ladder = BlockPos::new(x, y, z).is_some_and(|feet| space(feet) == Space::Ladder);
    let top_fall_speed = if on_ladder {
        settings.climb_speed
    } else {
        settings.top_fall_speed
    };
    let rise = if on_ladder && input.jump && !stuck {
        settings.climb_speed
    } else if input.jump && (player.on_ground || stuck) {
        settings.jump_speed()
    } else if stuck {
        0.0
    } else {
        (player.velocity[Y] - settings.gravity * TICK).max(-top_fall_speed)
    };
    let (sin, cos) = input.yaw.sin_cos();
    let mut velocity = [
        (input.right * cos + input.forward * sin) * settings.walk_speed,
        rise,
        (input.right * sin - input.forward * cos) * settings.walk_speed,
    ];

    let start = body.position;
    for axis in [Y, X, Z] {
        if !body.slide(axis, velocity[axis] * TICK) {
            velocity[axis] = 0.0;
        }
    }
    let on_ground = velocity[Y] == 0.0 && (stuck || rise < 0.0);
    if on_ground && !stuck {
        body.follow_down((body.position[X] - start[X]).abs() + (body.position[Z] - start[Z]).abs());
    }
    Player {
        position: body.position,
        velocity,
        on_ground,
    }
}

/// Moves a flying player up to this far, in blocks. Something solid stops them only in its own
/// direction, so they slide along it, and up slopes. Inside something solid, they can only move
/// out of it.
pub fn fly(
    settings: &Settings,
    position: [f64; 3],
    way: [f64; 3],
    space: impl Fn(BlockPos) -> Space,
) -> [f64; 3] {
    let mut body = Body {
        settings,
        position,
        space,
    };
    // In short steps, because each goes along one axis after the other, which would cut corners.
    let longest = way
        .iter()
        .fold(0.0, |longest: f64, part| longest.max(part.abs()));
    let steps = (longest / (settings.width / 2.0)).ceil();
    for _ in 0..steps as u32 {
        for axis in [Y, X, Z] {
            body.slide(axis, way[axis] / steps);
        }
    }
    body.position[Y] = body.position[Y].min(MAX_MOVE_HEIGHT);
    body.position
}

/// Moves a player who is inside something solid straight up to the first height with enough room.
/// All chunks at that place must be loaded.
pub fn raise(settings: &Settings, player: Player, space: impl Fn(BlockPos) -> Space) -> Player {
    let mut body = Body {
        settings,
        position: player.position,
        space,
    };
    // Ends above the world at the latest, where nothing is solid.
    while body.is_stuck() && body.position[Y] < f64::from(WORLD_HEIGHT) {
        body.position[Y] = body.position[Y].floor() + 1.0;
    }
    Player {
        position: body.position,
        ..player
    }
}

/// Whether a player can be moved to `position`, as far as the edges of the world go. False for
/// numbers that are not finite.
pub fn is_in_reach(settings: &Settings, position: [f64; 3]) -> bool {
    let [x, y, z] = position;
    let side = settings.width / 2.0 - ROUNDING;
    let sides = side..=f64::from(WORLD_SIZE) - side;
    sides.contains(&x) && sides.contains(&z) && (-ROUNDING..=MAX_MOVE_HEIGHT).contains(&y)
}

/// Where a player fits who is moved to `position`, which must be [in reach](is_in_reach), or
/// `None` if that is inside something solid. Differs from `position` only to undo rounding.
pub fn fit(
    settings: &Settings,
    position: [f64; 3],
    space: impl Fn(BlockPos) -> Space,
) -> Option<[f64; 3]> {
    let mut body = Body {
        settings,
        position,
        space,
    };
    if body.is_stuck() {
        for axis in [X, Y, Z] {
            let ((low, high), (down, up)) = (body.ends(axis), body.reach(axis));
            // Feet touch the ground exactly.
            let gap = if axis == Y { 0.0 } else { GAP };
            if low.ceil() - low < ROUNDING {
                body.position[axis] = low.ceil() + down + gap;
            } else if high - high.floor() < ROUNDING {
                body.position[axis] = high.floor() - up - GAP;
            }
        }
    }
    // On a slope, rounding sideways changes the height as well.
    (!body.is_stuck() || body.lift(2.0 * ROUNDING)).then_some(body.position)
}

/// The box a player fills. It never enters a slope, so on one it stands on its highest edge.
struct Body<'a, F> {
    settings: &'a Settings,
    position: [f64; 3],
    space: F,
}

impl<F: Fn(BlockPos) -> Space> Body<'_, F> {
    /// How far the box reaches from the position along an axis, down and up.
    fn reach(&self, axis: usize) -> (f64, f64) {
        if axis == Y {
            (0.0, self.settings.height)
        } else {
            (self.settings.width / 2.0, self.settings.width / 2.0)
        }
    }

    /// Both ends of the box along an axis.
    fn ends(&self, axis: usize) -> (f64, f64) {
        let (down, up) = self.reach(axis);
        (self.position[axis] - down, self.position[axis] + up)
    }

    /// The first and last block the box is in along an axis. Touching is not being in.
    fn blocks(&self, axis: usize) -> (i32, i32) {
        let (low, high) = self.ends(axis);
        (low.floor() as i32, high.ceil() as i32 - 1)
    }

    /// The shape of the block at a place, if it is solid. The sides and bottom of the world are,
    /// and above it is open air.
    fn shape_at(&self, [x, y, z]: [i32; 3]) -> Option<Slope> {
        let above = y >= WORLD_HEIGHT as i32;
        let Some(pos) = BlockPos::new(x, if above { 0 } else { y }, z) else {
            return Some(Slope::WHOLE);
        };
        if above {
            return None;
        }
        match (self.space)(pos) {
            Space::Solid => Some(Slope::WHOLE),
            Space::Slope(slope) => Some(slope),
            Space::Free | Space::Ladder => None,
        }
    }

    /// How high a solid block is below the box, or at the edge that is the nearest to it.
    fn top_of(&self, block: [i32; 3]) -> Option<f64> {
        let slope = self.shape_at(block)?;
        let inside = |axis: usize| {
            let (low, high) = self.ends(axis);
            [low, high].map(|end| end - f64::from(block[axis]))
        };
        Some(f64::from(block[Y]) + slope.top(inside(X), inside(Z)))
    }

    /// Whether a block leaves no room for the box. Only next to the feet can it be a slope that
    /// is low enough.
    fn is_filled(&self, block: [i32; 3]) -> bool {
        let feet = self.position[Y];
        let is_cut = |slope| slope != Slope::WHOLE;
        let rounding = if self.shape_at(block).is_some_and(is_cut) {
            SLOPE_ROUNDING
        } else {
            0.0
        };
        (self.top_of(block))
            .is_some_and(|top| block[Y] != self.blocks(Y).0 || feet < top - rounding)
    }

    /// The blocks of a layer that the box is above or below.
    fn blocks_in(&self, layer: i32) -> impl Iterator<Item = [i32; 3]> + use<F> {
        let (xs, zs) = (self.blocks(X), self.blocks(Z));
        (xs.0..=xs.1).flat_map(move |x| (zs.0..=zs.1).map(move |z| [x, layer, z]))
    }

    /// How much of the box, seen along `axis`, is solid in the given layer of blocks.
    fn solid_area(&self, axis: usize, layer: i32) -> f64 {
        let (a, b) = ((axis + 1) % 3, (axis + 2) % 3);
        let overlap = |axis, block: i32| {
            let (low, high) = self.ends(axis);
            high.min(f64::from(block) + 1.0) - low.max(f64::from(block))
        };
        let (a_blocks, b_blocks) = (self.blocks(a), self.blocks(b));
        let mut area = 0.0;
        for a_block in a_blocks.0..=a_blocks.1 {
            for b_block in b_blocks.0..=b_blocks.1 {
                let mut block = [layer; 3];
                block[a] = a_block;
                block[b] = b_block;
                if self.is_filled(block) {
                    area += overlap(a, a_block) * overlap(b, b_block);
                }
            }
        }
        area
    }

    fn is_stuck(&self) -> bool {
        let (low, high) = self.blocks(Y);
        (low..=high).any(|layer| self.solid_area(Y, layer) > 0.0)
    }

    /// The blocks next to the feet that can form slopes.
    fn slopes(&self) -> impl Iterator<Item = [i32; 3]> {
        self.blocks_in(self.blocks(Y).0).filter(|&[x, y, z]| {
            BlockPos::new(x, y, z).is_some_and(|pos| matches!((self.space)(pos), Space::Slope(_)))
        })
    }

    fn is_on_slope(&self) -> bool {
        self.slopes().next().is_some()
    }

    /// Lifts the box out of the slopes that its feet are in, by at most `limit`. Returns whether
    /// there is room for it then, and otherwise leaves it where it is.
    fn lift(&mut self, limit: f64) -> bool {
        let feet = self.position[Y];
        let top = (self.slopes().filter_map(|block| self.top_of(block))).fold(feet, f64::max);
        if top - feet > limit {
            return false;
        }
        self.position[Y] = top;
        let is_free = !self.is_stuck();
        if !is_free {
            self.position[Y] = feet;
        }
        is_free
    }

    /// Goes down by at most this much to stay on the ground, or not at all if there is none.
    fn follow_down(&mut self, most: f64) {
        let feet = self.position[Y];
        if self.sink(feet - most - SLOPE_ROUNDING) {
            self.position[Y] = feet;
        }
    }

    /// Moves down until something solid is in the way. Returns false if it was.
    fn sink(&mut self, target: f64) -> bool {
        let start = self.position[Y];
        let mut layer = self.blocks(Y).0;
        // Check every layer on the way, so that no speed can skip one.
        while target <= f64::from(layer) + 1.0 {
            // Not what the feet are in already.
            let tops = (self.blocks_in(layer)).filter_map(|block| self.top_of(block));
            let below = tops.filter(|top| *top <= start + SLOPE_ROUNDING);
            if let Some(ground) = below.reduce(f64::max)
                && target <= ground
            {
                // Never pushed back.
                self.position[Y] = ground.min(start);
                return false;
            }
            layer -= 1;
        }
        self.position[Y] = target;
        true
    }

    /// Moves sideways within a layer of blocks, and up with the slopes there. Returns false and
    /// stays if there is no room for that.
    fn climb(&mut self, axis: usize, target: f64) -> bool {
        let start = self.position;
        let was_on_slope = self.is_on_slope();
        let was_stuck = self.is_stuck();
        self.position[axis] = target;
        if !was_on_slope && !self.is_on_slope() {
            return true;
        }
        let tops = (self.blocks_in(self.blocks(Y).0)).filter_map(|block| self.top_of(block));
        // No slope is steeper. What is higher was in the way before.
        let most = start[Y] + (target - start[axis]).abs() + SLOPE_ROUNDING;
        let top = tops.filter(|top| *top <= most).fold(start[Y], f64::max);
        self.position[Y] = top;
        if top > start[Y] && !was_stuck && self.is_stuck() {
            self.position = start;
            return false;
        }
        true
    }

    /// Moves along one axis until something solid is in the way. Returns false if it was.
    fn slide(&mut self, axis: usize, distance: f64) -> bool {
        if distance == 0.0 {
            return true;
        }
        let up = distance > 0.0;
        let (low, high) = self.blocks(axis);
        let (front, back, next) = if up { (high, low, 1) } else { (low, high, -1) };

        // Only matters when already inside something solid. The front enters as much as the
        // back leaves, so this stops moves that go deeper or never lead out.
        let (entering, leaving) = (self.solid_area(axis, front), self.solid_area(axis, back));
        if entering > leaving
            || (entering > 0.0 && entering == leaving && self.solid_area(axis, front + next) > 0.0)
        {
            return false;
        }

        let start = self.position[axis];
        let target = start + distance;
        if axis == Y && !up {
            return self.sink(target);
        }
        // Check every layer on the way, so that no speed can skip one.
        let (reach_down, reach_up) = self.reach(axis);
        let mut layer = front + next;
        loop {
            // Where the box touches this layer, and where it stops if that is solid.
            let (edge, stop) = if up {
                let edge = f64::from(layer) - reach_up;
                (edge, edge - GAP)
            } else {
                let edge = f64::from(layer) + 1.0 + reach_down;
                (edge, edge + GAP)
            };
            if (up && target < stop) || (!up && target > stop) {
                if axis != Y {
                    return self.climb(axis, target);
                }
                self.position[axis] = target;
                return true;
            }
            if axis != Y && !self.climb(axis, edge) {
                return false;
            }
            if self.solid_area(axis, layer) > 0.0 {
                // Never pushed back, even if closer than the gap.
                self.position[axis] = if up { stop.max(start) } else { stop.min(start) };
                return false;
            }
            layer += next;
        }
    }
}
