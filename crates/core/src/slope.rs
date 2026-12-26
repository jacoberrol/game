//! Blocks laid as stairs become one smooth slope, like a board of the same thickness everywhere:
//! which parts of a block are cut off for that, and what hangs from it into the place below. A block
//! there that could form slopes itself changes nothing, because roofs cannot be built without them.
//!
//! The shape follows only from the blocks around it, so it is neither saved nor sent. Client and
//! server work it out alike, to draw it and to walk on it.

use crate::position::BlockPos;

/// How far away blocks can have a say in the shape of a block, along each axis.
pub const REACH: i32 = 2;

/// What a block means for the slopes next to it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Role {
    /// No block at all, so a slope above can hang into it.
    Empty,
    /// Leaves room for a slope below it.
    Open,
    Solid,
    /// Solid, and becomes a slope where such blocks are laid as stairs. Holds how thick the slope
    /// is, measured straight down, in blocks.
    Slope(f64),
}

impl Role {
    pub fn is_slope(self) -> bool {
        matches!(self, Self::Slope(_))
    }
}

/// Along x and z.
const SIDES: [[i32; 2]; 4] = [[-1, 0], [1, 0], [0, -1], [0, 1]];
/// Two of [`SIDES`] that meet.
const CORNERS: [[usize; 2]; 4] = [[0, 2], [0, 3], [1, 2], [1, 3]];

/// What is solid in one place. Everything is measured from the surface of the slope.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slope {
    /// The sides that the surface goes down to.
    sides: [bool; 4],
    /// The corners that it goes down to from both sides, where two slopes meet in a valley.
    corners: [bool; 4],
    /// The lowest and the highest part that is solid, above the surface.
    solid: [f64; 2],
}

impl Slope {
    pub const WHOLE: Self = Self {
        sides: [false; 4],
        corners: [false; 4],
        solid: [f64::NEG_INFINITY, 0.0],
    };

    /// The shape at `[0, 0, 0]`: that of a block which can form slopes, or of what hangs from one
    /// into the place below. `None` for everything else. `role` gets places as seen from there.
    pub fn new(role: impl Fn([i32; 3]) -> Role) -> Option<Self> {
        match role([0; 3]) {
            Role::Slope(thickness) => {
                if Self::is_hanging(&role) {
                    return Self::hanging(role);
                }
                let below = role([0, -1, 0]);
                let slope = Self::of_block(&role);
                // On top of a wall, it closes against the wall.
                let hangs = slope != Self::WHOLE
                    && (below == Role::Empty
                        || below.is_slope() && role([0, -2, 0]) == Role::Empty);
                let lowest = if hangs { -thickness } else { f64::NEG_INFINITY };
                Some(Self {
                    solid: [lowest, 0.0],
                    ..slope
                })
            }
            Role::Empty => Self::hanging(role),
            _ => None,
        }
    }

    /// What hangs from the block above, if that is cut.
    fn hanging(role: impl Fn([i32; 3]) -> Role) -> Option<Self> {
        let Role::Slope(thickness) = role([0, 1, 0]) else {
            return None;
        };
        let slope = Self::of_block(|[x, y, z]| role([x, y + 1, z]));
        (slope != Self::WHOLE).then_some(Self {
            solid: [1.0 - thickness, f64::INFINITY],
            ..slope
        })
    }

    /// Whether the block at `[0, 0, 0]` could form slopes, but only what hangs from the one above it
    /// is left. Then it is as if the place were empty.
    pub fn is_hanging(role: impl Fn([i32; 3]) -> Role) -> bool {
        role([0; 3]).is_slope() && role([0, -1, 0]) == Role::Empty && Self::hanging(role).is_some()
    }

    /// The surface of a block that can form slopes.
    fn of_block(role: impl Fn([i32; 3]) -> Role) -> Self {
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
            ..Self::WHOLE
        }
    }

    /// The shape at a place in the world. `role` is called for the blocks around it. Nothing goes
    /// on outside the world.
    pub fn at(pos: BlockPos, role: impl Fn(BlockPos) -> Role) -> Option<Self> {
        let [x, y, z] = [pos.x(), pos.y(), pos.z()].map(|at| at as i32);
        Self::new(|[by_x, by_y, by_z]| {
            BlockPos::new(x + by_x, y + by_y, z + by_z).map_or(Role::Solid, &role)
        })
    }

    /// How far below the surface the underside of a block is. `None` if it goes down to its bottom.
    /// Not for what hangs from another block.
    pub fn thickness(&self) -> Option<f64> {
        self.solid[0].is_finite().then_some(-self.solid[0])
    }

    /// How high the surface is at a place, from 0 to 1. The place is from 0 to 1 along x and z.
    pub fn height(&self, x: f64, z: f64) -> f64 {
        let from_sides = [x, 1.0 - x, z, 1.0 - z];
        let sides =
            (self.sides.iter().zip(from_sides)).filter_map(|(cut, away)| cut.then_some(away));
        let corners = (self.corners.iter().zip(CORNERS))
            .filter_map(|(cut, [a, b])| cut.then_some(from_sides[a].max(from_sides[b])));
        sides.chain(corners).fold(1.0, f64::min)
    }

    /// From where to where it is solid at a place, from 0 to 1. Both are the same if nothing is.
    pub fn between(&self, x: f64, z: f64) -> [f64; 2] {
        (self.solid).map(|above| (self.height(x, z) + above).clamp(0.0, 1.0))
    }

    /// The lowest and the highest solid place in a part of the block, if there is any. What is
    /// outside of it counts as its edge.
    pub fn reach(&self, x: [f64; 2], z: [f64; 2]) -> Option<[f64; 2]> {
        if *self == Self::WHOLE {
            return Some([0.0, 1.0]);
        }
        let [x, z] = [x, z].map(|ends| ends.map(|end| end.clamp(0.0, 1.0)));
        let heights = |xs: [f64; 3], zs: [f64; 3]| {
            (xs.into_iter()).flat_map(move |x| zs.map(move |z| self.height(x, z)))
        };
        // Along each axis, the highest place is at an end or in the middle.
        let places = |[low, high]: [f64; 2]| [low, high, 0.5_f64.clamp(low, high)];
        let (xs, zs) = (places(x), places(z));
        let lowest = heights(xs, zs).fold(1.0, f64::min);
        let highest = heights(xs, zs).fold(0.0, f64::max);
        let low = (lowest + self.solid[0]).max(0.0);
        let high = highest + self.solid[1];
        // Exactly level with a whole block, although places far out in the world are rounded.
        let high = if high > 1.0 - 1e-9 { 1.0 } else { high };
        (low < 1.0 - 1e-9).then_some([low, high])
    }

    /// Whether a straight line meets what is solid, between two distances where it is in this
    /// place. Distances count lengths of `direction`.
    pub(crate) fn is_hit(&self, from: [f64; 3], direction: [f64; 3], between: [f64; 2]) -> bool {
        let ([x, _, z], [by_x, _, by_z]) = (from, direction);
        let folds = [
            (0.5 - x) / by_x,
            (0.5 - z) / by_z,
            (z - x) / (by_x - by_z),
            (1.0 - x - z) / (by_x + by_z),
        ];
        let [start, end] = between;
        let mut parts: Vec<_> = (folds.into_iter())
            .filter(|fold| (start..end).contains(fold))
            .chain(between)
            .collect();
        parts.sort_by(f64::total_cmp);
        let above = |distance: f64| {
            let [x, y, z] = [0, 1, 2].map(|axis| from[axis] + direction[axis] * distance);
            y - self.height(x, z)
        };
        // Between the folds, the distance from the surface changes evenly.
        parts.windows(2).any(|part| {
            let [a, b] = [part[0], part[1]].map(above);
            a.min(b) <= self.solid[1] && a.max(b) >= self.solid[0]
        })
    }
}

struct Around<F>(F);

impl<F: Fn([i32; 3]) -> Role> Around<F> {
    fn is_slope(&self, [x, z]: [i32; 2], y: i32) -> bool {
        (self.0)([x, y, z]).is_slope()
    }

    /// Whether the block at a place can be cut at all.
    fn is_free_slope(&self, at: [i32; 2]) -> bool {
        let above = (self.0)([at[0], 1, at[1]]);
        self.is_slope(at, 0) && matches!(above, Role::Empty | Role::Open)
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
