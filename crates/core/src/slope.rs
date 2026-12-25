//! Blocks laid as stairs become one smooth slope: which parts of a block are cut off for that.
//!
//! The shape follows only from the blocks around it, so it is neither saved nor sent. Client and
//! server work it out alike, to draw it and to walk on it.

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

    /// How high the block is at a place, from 0 to 1. The place is from 0 to 1 along x and z.
    pub fn height(&self, x: f64, z: f64) -> f64 {
        let from_sides = [x, 1.0 - x, z, 1.0 - z];
        let sides = (self.sides.iter().zip(from_sides)).filter_map(|(cut, away)| cut.then_some(away));
        let corners = (self.corners.iter().zip(CORNERS))
            .filter_map(|(cut, [a, b])| cut.then_some(from_sides[a].max(from_sides[b])));
        sides.chain(corners).fold(1.0, f64::min)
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
