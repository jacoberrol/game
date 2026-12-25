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
use crate::{TICKS_PER_SECOND, WORLD_HEIGHT};

const TICK: f64 = 1.0 / TICKS_PER_SECOND as f64;
/// Just short of straight up.
const MAX_PITCH: f64 = FRAC_PI_2 - 0.01;
/// Space left to walls and ceilings, so that rounding never puts a player inside them.
const GAP: f64 = 1e-6;
/// Blocks per second.
const FLY_SPEED: f64 = 10.0;
const FAST_FLY_SPEED: f64 = 40.0;
/// Highest place to fly to, in blocks. Well above the world.
const MAX_FLY_HEIGHT: f64 = 512.0;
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

    pub fn gravity(&self) -> f64 {
        self.gravity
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
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Space {
    Free,
    Solid,
    /// Free, and players can climb there.
    Ladder,
    /// Partly solid. It can be whole, until the blocks around it change.
    Slope(Slope),
}

/// How players can move through one world's blocks.
#[derive(Debug, Clone)]
pub struct Spaces {
    /// Indexed by item number. Each is that of a closed and of an open block.
    spaces: Vec<[Space; 2]>,
    /// The same for how thick the slopes are that the block forms.
    slopes: Vec<Option<f64>>,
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
        let mut slopes = vec![None; usize::from(AIR) + 1];
        slopes.extend(numbers.entries().map(|(_, id)| {
            let block = catalog.item(id).and_then(|item| item.block.as_ref());
            Some(block?.slopes.as_ref()?.thickness)
        }));
        Self { spaces, slopes }
    }

    /// What a block means for the slopes next to it. An open door is the same as a closed one.
    pub fn role(&self, block: Option<u16>) -> Role {
        let number = block.map(|block| BlockState::of(block).number);
        let slopes = number.and_then(|number| *self.slopes.get(usize::from(number))?);
        if block == Some(AIR) {
            Role::Empty
        } else if let Some(thickness) = slopes {
            Role::Slope(thickness)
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
        let own = self.role(block);
        let role = |at| {
            if at == pos {
                own
            } else {
                self.role(block_at(at))
            }
        };
        Slope::at(pos, role).map_or_else(|| self.at(block), Space::Slope)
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
    /// Flies instead of walking. The server allows it only in a solo game.
    pub fly: Option<Flight>,
}

/// How to fly, besides going to the right and forward, where the player looks. The default stays
/// in the air.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Flight {
    /// Going straight up, from -1 to 1.
    pub up: f64,
    pub fast: bool,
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
            fly: self.fly.map(|flight| Flight {
                up: finite(flight.up).clamp(-1.0, 1.0),
                ..flight
            }),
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

    let stuck = body.is_stuck() && !body.lift(1.0) && !body.lower(1.0);
    if let Some(flight) = input.fly {
        return Player {
            position: fly(settings, body.position, flight_way(input, flight), space),
            // The player falls from a stand when the flight ends.
            velocity: [0.0; 3],
            on_ground: false,
        };
    }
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

/// How far a player flies in one tick, always at full speed.
fn flight_way(input: Input, flight: Flight) -> [f64; 3] {
    let (yaw_sin, yaw_cos) = input.yaw.sin_cos();
    let (pitch_sin, pitch_cos) = input.pitch.sin_cos();
    let ahead = input.forward * pitch_cos;
    let way = [
        input.right * yaw_cos + ahead * yaw_sin,
        input.forward * pitch_sin + flight.up,
        input.right * yaw_sin - ahead * yaw_cos,
    ];
    let length = way.iter().map(|part| part * part).sum::<f64>().sqrt();
    let speed = if flight.fast {
        FAST_FLY_SPEED
    } else {
        FLY_SPEED
    };
    if length > 0.0 {
        way.map(|part| part / length * speed * TICK)
    } else {
        way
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
    body.position[Y] = body.position[Y].min(MAX_FLY_HEIGHT);
    body.position
}

/// Moves a player who is inside a whole block straight up to the first height with enough room.
/// [`step`] lets those out who are only inside slopes, so that nobody gets through a roof. All
/// chunks at that place must be loaded.
pub fn raise(settings: &Settings, player: Player, space: impl Fn(BlockPos) -> Space) -> Player {
    let mut body = Body {
        settings,
        position: player.position,
        space,
    };
    if body.filled().all(|block| body.is_cut(block)) {
        return player;
    }
    // Ends above the world at the latest, where nothing is solid.
    while body.is_stuck() && body.position[Y] < f64::from(WORLD_HEIGHT) {
        body.position[Y] = body.position[Y].floor() + 1.0;
    }
    Player {
        position: body.position,
        ..player
    }
}

/// Whether nothing solid is in the place of a player. One who is only a little inside a slope with
/// their feet is lifted onto it.
pub fn has_room(
    settings: &Settings,
    position: [f64; 3],
    space: impl Fn(BlockPos) -> Space,
) -> bool {
    let mut body = Body {
        settings,
        position,
        space,
    };
    !body.is_stuck() || body.lift(1.0)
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

    /// The lowest and the highest solid place of a block where the box is, or at the edge that is
    /// the nearest to it.
    fn reach_of(&self, block: [i32; 3]) -> Option<[f64; 2]> {
        self.reach_in(block, self.shape_at(block)?)
    }

    /// The same for a block with a known shape.
    fn reach_in(&self, block: [i32; 3], slope: Slope) -> Option<[f64; 2]> {
        let inside = |axis: usize| {
            let (low, high) = self.ends(axis);
            [low, high].map(|end| end - f64::from(block[axis]))
        };
        let reach = slope.reach(inside(X), inside(Z))?;
        Some(reach.map(|at| f64::from(block[Y]) + at))
    }

    fn top_of(&self, block: [i32; 3]) -> Option<f64> {
        self.reach_of(block).map(|[_, top]| top)
    }

    /// Whether a block leaves no room for the box. Only next to the feet can it be a slope that
    /// is low enough, and only next to the head one that is high enough.
    fn is_filled(&self, block: [i32; 3]) -> bool {
        let Some(slope) = self.shape_at(block) else {
            return false;
        };
        let ((feet, head), (first, last)) = (self.ends(Y), self.blocks(Y));
        let rounding = if slope == Slope::WHOLE {
            0.0
        } else {
            SLOPE_ROUNDING
        };
        self.reach_in(block, slope).is_some_and(|[low, top]| {
            (block[Y] != first || feet < top - rounding)
                && (block[Y] != last || head > low + rounding)
        })
    }

    fn is_cut(&self, block: [i32; 3]) -> bool {
        (self.shape_at(block)).is_some_and(|slope| slope != Slope::WHOLE)
    }

    /// The slopes that the box is in.
    fn filled_slopes(&self) -> impl Iterator<Item = [i32; 3]> {
        self.filled().filter(|&block| self.is_cut(block))
    }

    /// All blocks that leave no room for the box.
    fn filled(&self) -> impl Iterator<Item = [i32; 3]> {
        let (first, last) = self.blocks(Y);
        let blocks = (first..=last).flat_map(|layer| self.blocks_in(layer));
        blocks.filter(|&block| self.is_filled(block))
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

    /// Lowers the box out of the undersides that its head is in, by at most `limit`. Returns whether
    /// there is room for it then, and otherwise leaves it where it is.
    fn lower(&mut self, limit: f64) -> bool {
        let start = self.position[Y];
        let (_, reach_up) = self.reach(Y);
        let lows = (self.filled_slopes()).filter_map(|block| self.reach_of(block));
        let ceiling = lows.map(|[low, _]| low).fold(f64::INFINITY, f64::min);
        self.position[Y] = start.min(ceiling - reach_up - GAP);
        let is_free = start - self.position[Y] <= limit && !self.is_stuck();
        if !is_free {
            self.position[Y] = start;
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

    /// Moves up until something solid is in the way. Returns false if it was.
    fn rise(&mut self, target: f64) -> bool {
        let start = self.position[Y];
        let (_, reach_up) = self.reach(Y);
        let mut layer = self.blocks(Y).1;
        // Check every layer on the way, so that no speed can skip one.
        while target >= f64::from(layer) - reach_up - GAP {
            // Not what the head is in already.
            let lows = (self.blocks_in(layer)).filter_map(|block| self.reach_of(block));
            let above = lows.filter(|[low, _]| *low >= start + reach_up - SLOPE_ROUNDING);
            if let Some(ceiling) = above.map(|[low, _]| low).reduce(f64::min)
                && target >= ceiling - reach_up - GAP
            {
                // Never pushed back, even if closer than the gap.
                self.position[Y] = (ceiling - reach_up - GAP).max(start);
                return false;
            }
            layer += 1;
        }
        self.position[Y] = target;
        true
    }

    /// Moves sideways within a layer of blocks, and up with the slopes there. Returns false if
    /// there is no room for that, and goes as far as there is.
    fn climb(&mut self, axis: usize, target: f64) -> bool {
        /// How often the way that is left is halved. Then it is far smaller than [`GAP`].
        const HALVINGS: u32 = 20;
        if self.is_stuck() {
            self.climb_to(axis, target);
            return true;
        }
        let start = self.position;
        if self.climb_to(axis, target) {
            return true;
        }
        let (mut free, mut blocked) = (start[axis], target);
        let mut last = start;
        for _ in 0..HALVINGS {
            let middle = (free + blocked) / 2.0;
            self.position = start;
            if self.climb_to(axis, middle) {
                (free, last) = (middle, self.position);
            } else {
                blocked = middle;
            }
        }
        self.position = last;
        false
    }

    /// Goes to a place in the same layer of blocks. Returns whether there is room.
    fn climb_to(&mut self, axis: usize, target: f64) -> bool {
        let start = self.position;
        let was_on_slope = self.is_on_slope();
        self.position[axis] = target;
        if was_on_slope || self.is_on_slope() {
            let tops = (self.blocks_in(self.blocks(Y).0)).filter_map(|block| self.top_of(block));
            // No slope is steeper. What is higher was in the way before.
            let most = start[Y] + (target - start[axis]).abs() + SLOPE_ROUNDING;
            self.position[Y] = tops.filter(|top| *top <= most).fold(start[Y], f64::max);
        }
        !(self.filled_slopes().next().is_some() || self.position[Y] > start[Y] && self.is_stuck())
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
        if axis == Y {
            return if up {
                self.rise(target)
            } else {
                self.sink(target)
            };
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
                return self.climb(axis, target);
            }
            if !self.climb(axis, edge) {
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
