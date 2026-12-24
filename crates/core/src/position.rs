//! Positions of blocks, chunks and plots. A position that exists is always inside the world.
//!
//! `x` and `z` are horizontal and `y` is up. All three start at 0.

use crate::{CHUNK_SIZE, PLOT_SIZE, WORLD_HEIGHT, WORLD_SIZE};

/// `value` if it is at least 0 and below `limit`.
fn within(value: i32, limit: u32) -> Option<u32> {
    u32::try_from(value).ok().filter(|&value| value < limit)
}

/// A block in the world.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlockPos {
    x: u32,
    y: u32,
    z: u32,
}

impl BlockPos {
    /// `None` if the position is outside the world.
    pub fn new(x: i32, y: i32, z: i32) -> Option<Self> {
        Some(Self {
            x: within(x, WORLD_SIZE)?,
            y: within(y, WORLD_HEIGHT)?,
            z: within(z, WORLD_SIZE)?,
        })
    }

    pub fn x(self) -> u32 {
        self.x
    }

    pub fn y(self) -> u32 {
        self.y
    }

    pub fn z(self) -> u32 {
        self.z
    }

    /// The chunk that holds this block.
    pub fn chunk(self) -> ChunkPos {
        ChunkPos {
            x: self.x / CHUNK_SIZE,
            y: self.y / CHUNK_SIZE,
            z: self.z / CHUNK_SIZE,
        }
    }

    /// Where this block is within its chunk.
    pub fn local(self) -> LocalPos {
        LocalPos {
            x: self.x % CHUNK_SIZE,
            y: self.y % CHUNK_SIZE,
            z: self.z % CHUNK_SIZE,
        }
    }

    /// The plot this block belongs to.
    pub fn plot(self) -> PlotPos {
        PlotPos {
            x: self.x / PLOT_SIZE,
            z: self.z / PLOT_SIZE,
        }
    }
}

/// A chunk in the world, counted in chunks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ChunkPos {
    x: u32,
    y: u32,
    z: u32,
}

impl ChunkPos {
    /// `None` if the position is outside the world.
    pub fn new(x: i32, y: i32, z: i32) -> Option<Self> {
        Some(Self {
            x: within(x, WORLD_SIZE / CHUNK_SIZE)?,
            y: within(y, WORLD_HEIGHT / CHUNK_SIZE)?,
            z: within(z, WORLD_SIZE / CHUNK_SIZE)?,
        })
    }

    pub fn x(self) -> u32 {
        self.x
    }

    pub fn y(self) -> u32 {
        self.y
    }

    pub fn z(self) -> u32 {
        self.z
    }

    /// The world position of a block in this chunk.
    pub fn block(self, local: LocalPos) -> BlockPos {
        BlockPos {
            x: self.x * CHUNK_SIZE + local.x,
            y: self.y * CHUNK_SIZE + local.y,
            z: self.z * CHUNK_SIZE + local.z,
        }
    }
}

/// A block's place within its chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LocalPos {
    x: u32,
    y: u32,
    z: u32,
}

impl LocalPos {
    /// `None` if the position is outside the chunk.
    pub fn new(x: i32, y: i32, z: i32) -> Option<Self> {
        Some(Self {
            x: within(x, CHUNK_SIZE)?,
            y: within(y, CHUNK_SIZE)?,
            z: within(z, CHUNK_SIZE)?,
        })
    }

    /// Position in chunk storage: rows along `x`, then `z`, then layers going up.
    pub(crate) fn index(self) -> usize {
        ((self.y * CHUNK_SIZE + self.z) * CHUNK_SIZE + self.x) as usize
    }
}

/// A land plot, counted in plots. Plots span the full height of the world.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PlotPos {
    x: u32,
    z: u32,
}

impl PlotPos {
    /// `None` if the position is outside the world.
    pub fn new(x: i32, z: i32) -> Option<Self> {
        Some(Self {
            x: within(x, WORLD_SIZE / PLOT_SIZE)?,
            z: within(z, WORLD_SIZE / PLOT_SIZE)?,
        })
    }

    pub fn x(self) -> u32 {
        self.x
    }

    pub fn z(self) -> u32 {
        self.z
    }
}
