//! Blocks laid as stairs become one smooth slope: which parts of a block are cut off for that.
//!
//! The shape follows only from the blocks around it, so it is neither saved nor sent. Client and
//! server work it out alike, to draw it and to walk on it.

use crate::position::BlockPos;

/// How far away blocks can have a say in the shape of a block, along each axis.
pub const REACH: i32 = 2;

/// What a block means for the slopes next to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Leaves room for a slope below it.
    Open,
    Solid,
    /// Solid, and becomes a slope where such blocks are laid as stairs.
    Slope,
}

/// Along x and z.
const SIDES: [[i32; 2]; 4] = [[-1, 0], [1, 0], [0, -1], [0, 1]];
/// Two of [`SIDES`] that meet.
const CORNERS: [[usize; 2]; 4] = [[0, 2], [0, 3], [1, 2], [1, 3]];

/// What is cut off a block. Its bottom is always whole.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Slope {
    /// The sides that the top goes down to.
    sides: [bool; 4],
    /// The corners that it goes down to from both sides, where two slopes meet in a valley.
    corners: [bool; 4],
}

impl Slope {
    pub const WHOLE: Self = Self {
        sides: [false; 4],
        corners: [false; 4],
    };

    /// The shape of the block at `[0, 0, 0]`. `role` gets places as seen from there.
    pub fn new(role: impl Fn([i32; 3]) -> Role) -> Self {
        let around = Around(role);
        if !around.is_free_slope([0, 0]) {
            return Self::WHOLE;
        }
        Self {
            sides: SIDES.map(|side| around.goes_down([0, 0], side)),
            corners: CORNERS.map(|corner| {
                let [a, b] = corner.map(|side| SIDES[side]);
                around.goes_down(a, b) && around.goes_down(b, a)
            }),
        }
    }

    /// The shape of a block in the world. `role` is called for the blocks around it. Nothing goes on
    /// outside the world.
    pub fn at(pos: BlockPos, role: impl Fn(BlockPos) -> Role) -> Self {
        let [x, y, z] = [pos.x(), pos.y(), pos.z()].map(|at| at as i32);
        Self::new(|[by_x, by_y, by_z]| {
            BlockPos::new(x + by_x, y + by_y, z + by_z).map_or(Role::Solid, &role)
        })
    }

    /// How high the block is at a place, from 0 to 1. The place is from 0 to 1 along x and z.
    pub fn height(&self, x: f64, z: f64) -> f64 {
        let from_sides = [x, 1.0 - x, z, 1.0 - z];
        let sides =
            (self.sides.iter().zip(from_sides)).filter_map(|(cut, away)| cut.then_some(away));
        let corners = (self.corners.iter().zip(CORNERS))
            .filter_map(|(cut, [a, b])| cut.then_some(from_sides[a].max(from_sides[b])));
        sides.chain(corners).fold(1.0, f64::min)
    }

    /// The highest place in a part of the block. What is outside of it counts as its edge.
    pub fn top(&self, x: [f64; 2], z: [f64; 2]) -> f64 {
        if *self == Self::WHOLE {
            return 1.0;
        }
        // Along each axis, the highest place is at an end or in the middle.
        let peaks = |ends: [f64; 2]| {
            let [low, high] = ends.map(|end| end.clamp(0.0, 1.0));
            [low, high, 0.5_f64.clamp(low, high)]
        };
        let heights = (peaks(x).into_iter()).flat_map(|x| peaks(z).map(|z| self.height(x, z)));
        let top = heights.fold(0.0, f64::max);
        // Exactly level with a whole block, although places far out in the world are rounded.
        if top > 1.0 - 1e-9 { 1.0 } else { top }
    }

    /// Whether a straight line meets the block, between two distances where it is in the place of
    /// the block. Distances count lengths of `direction`.
    pub(crate) fn is_hit(&self, from: [f64; 3], direction: [f64; 3], between: [f64; 2]) -> bool {
        let at = |distance: f64| [0, 1, 2].map(|axis| from[axis] + direction[axis] * distance);
        let ([x, _, z], [by_x, _, by_z]) = (from, direction);
        // Between the folds, the top is level or goes up evenly, so only they and the ends count.
        let folds = [
            (0.5 - x) / by_x,
            (0.5 - z) / by_z,
            (z - x) / (by_x - by_z),
            (1.0 - x - z) / (by_x + by_z),
        ];
        let [start, end] = between;
        (folds.into_iter().filter(|fold| (start..end).contains(fold)))
            .chain(between)
            .map(at)
            .any(|[x, y, z]| y <= self.height(x, z))
    }
}

struct Around<F>(F);

impl<F: Fn([i32; 3]) -> Role> Around<F> {
    fn is_slope(&self, [x, z]: [i32; 2], y: i32) -> bool {
        (self.0)([x, y, z]) == Role::Slope
    }

    /// Whether the block at a place can be cut at all.
    fn is_free_slope(&self, at: [i32; 2]) -> bool {
        self.is_slope(at, 0) && (self.0)([at[0], 1, at[1]]) == Role::Open
    }

    /// Whether the block at a place is a step of stairs that go down to a side.
    fn goes_down(&self, at: [i32; 2], side: [i32; 2]) -> bool {
        let next = |[x, z]: [i32; 2], [by_x, by_z]: [i32; 2]| [x + by_x, z + by_z];
        let beside = next(at, side);
        if !self.is_free_slope(at) || self.is_slope(beside, 0) || self.is_slope(beside, 1) {
            return false;
        }
        let back = side.map(|along| -along);
        // At the corner of a roof, the next step up is only at the corner of this one.
        let is_corner = |along: [i32; 2]| {
            self.is_slope(next(next(at, back), along), 1) && !self.is_slope(next(at, along), 1)
        };
        let along = [side[1], side[0]];
        self.is_slope(beside, -1)
            || self.is_slope(next(at, back), 1)
            || is_corner(along)
            || is_corner(along.map(|along| -along))
    }
}
