//! Game rules shared by the client and server. This crate does no I/O.

pub mod address;
pub mod block;
pub mod building;
pub mod catalog;
pub mod chunk;
pub mod clock;
pub mod herds;
pub mod inventory;
pub mod movement;
pub mod name;
pub mod plots;
pub mod position;
pub mod random;
pub mod slope;
pub mod worldgen;

/// World width and depth in blocks. One block is one meter.
pub const WORLD_SIZE: u32 = 2048;
/// World height in blocks.
pub const WORLD_HEIGHT: u32 = 128;
/// Edge length of a cubic chunk in blocks.
pub const CHUNK_SIZE: u32 = 32;
/// Edge length of a land plot in blocks.
pub const PLOT_SIZE: u32 = 32;
/// Simulation steps per second.
pub const TICKS_PER_SECOND: u32 = 20;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_and_plots_tile_the_world() {
        assert_eq!(WORLD_SIZE % CHUNK_SIZE, 0);
        assert_eq!(WORLD_HEIGHT % CHUNK_SIZE, 0);
        assert_eq!(WORLD_SIZE % PLOT_SIZE, 0);
    }
}
