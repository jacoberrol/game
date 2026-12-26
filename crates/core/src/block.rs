//! What the 16 bits of a block value mean: the number of an item, and how the block was placed.

use std::f64::consts::FRAC_PI_2;

/// The lowest bits hold the item number.
const NUMBER_BITS: u32 = 13;
const NUMBER: u16 = (1 << NUMBER_BITS) - 1;
const OPEN: u16 = 1 << 15;

/// The highest number an item can have. One less than there is room for, so that `u16::MAX` never
/// is an item.
pub const MAX_ITEM_NUMBER: u16 = NUMBER - 1;

/// The way that the front of a block faces.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Facing {
    /// Along positive z. Also for blocks that do not turn.
    #[default]
    South = 0,
    East = 1,
    North = 2,
    West = 3,
}

impl Facing {
    /// In the order of their numbers, which are saved and sent.
    pub const ALL: [Self; 4] = [Self::South, Self::East, Self::North, Self::West];

    /// One block this way.
    pub fn direction(self) -> [i32; 3] {
        match self {
            Self::South => [0, 0, 1],
            Self::East => [1, 0, 0],
            Self::North => [0, 0, -1],
            Self::West => [-1, 0, 0],
        }
    }

    /// Towards someone who looks in this direction. `yaw` is that of
    /// [`Input`](crate::movement::Input).
    pub fn towards(yaw: f64) -> Self {
        let quarters = (yaw / FRAC_PI_2).round().rem_euclid(4.0);
        // Not a number becomes 0.
        Self::ALL[(4 - quarters as usize) % 4]
    }

    /// The way that a side of a block faces, or `None` for the top and bottom.
    pub fn of_side(side: [i32; 3]) -> Option<Self> {
        match side {
            [0, 0, 1] => Some(Self::South),
            [1, 0, 0] => Some(Self::East),
            [0, 0, -1] => Some(Self::North),
            [-1, 0, 0] => Some(Self::West),
            _ => None,
        }
    }
}

/// A block value, split into its parts. Every value has them, also one that no item has.
///
/// A plain item number is the value of that block facing south and closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlockState {
    /// The number of the item, from [`ItemNumbers`](crate::catalog::ItemNumbers).
    pub number: u16,
    pub facing: Facing,
    /// Of doors, whether they are open. Otherwise, whether it [grew on a tree](Self::of_tree).
    pub open: bool,
}

impl BlockState {
    /// Whatever looks up what a block is has to split its value with this first.
    pub fn of(value: u16) -> Self {
        Self {
            number: value & NUMBER,
            facing: Facing::ALL[usize::from(value >> NUMBER_BITS & 3)],
            open: value & OPEN != 0,
        }
    }

    /// A block of a generated tree, which players cannot place. Wood is a branch that grows this
    /// way, out of the trunk or the last block of the branch. That is beside it or one lower. All
    /// leaves of a tree have the same facing: south for their own color, and the others for one of
    /// the colors of autumn.
    pub fn of_tree(number: u16, facing: Facing) -> Self {
        Self {
            number,
            facing,
            open: true,
        }
    }

    pub fn value(self) -> u16 {
        let open = if self.open { OPEN } else { 0 };
        self.number & NUMBER | (self.facing as u16) << NUMBER_BITS | open
    }

    /// Whether both are the same item and face the same way.
    pub fn matches(self, other: Self) -> bool {
        (self.number, self.facing) == (other.number, other.facing)
    }
}
