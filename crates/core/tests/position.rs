use game_core::position::{BlockPos, ChunkPos, LocalPos, PlotPos};

#[test]
fn converts_at_world_edges() {
    let first = BlockPos::new(0, 0, 0).unwrap();
    assert_eq!(first.chunk(), ChunkPos::new(0, 0, 0).unwrap());
    assert_eq!(first.local(), LocalPos::new(0, 0, 0).unwrap());
    assert_eq!(first.plot(), PlotPos::new(0, 0).unwrap());

    let last = BlockPos::new(2047, 127, 2047).unwrap();
    assert_eq!(last.chunk(), ChunkPos::new(63, 3, 63).unwrap());
    assert_eq!(last.local(), LocalPos::new(31, 31, 31).unwrap());
    assert_eq!(last.plot(), PlotPos::new(63, 63).unwrap());
}

#[test]
fn chunk_and_local_position_give_the_block_back() {
    for (x, y, z) in [(0, 0, 0), (31, 32, 33), (64, 95, 1000), (2047, 127, 2047)] {
        let block = BlockPos::new(x, y, z).unwrap();
        assert_eq!(block.chunk().block(block.local()), block);
    }
}

#[test]
fn neighbors_across_an_edge_are_in_different_chunks_and_plots() {
    let before = BlockPos::new(31, 31, 31).unwrap();
    let after = BlockPos::new(32, 32, 32).unwrap();
    assert_eq!(before.chunk(), ChunkPos::new(0, 0, 0).unwrap());
    assert_eq!(after.chunk(), ChunkPos::new(1, 1, 1).unwrap());
    assert_eq!(before.plot(), PlotPos::new(0, 0).unwrap());
    assert_eq!(after.plot(), PlotPos::new(1, 1).unwrap());
}

/// Checks that each axis accepts its first and last position and nothing beyond.
fn check_limits<const N: usize>(limits: [i32; N], is_valid: impl Fn([i32; N]) -> bool) {
    for axis in 0..N {
        let with = |value| {
            let mut position = [0; N];
            position[axis] = value;
            is_valid(position)
        };
        assert!(with(0) && with(limits[axis] - 1), "axis {axis}");
        for outside in [-1, limits[axis], i32::MIN, i32::MAX] {
            assert!(!with(outside), "axis {axis} accepts {outside}");
        }
    }
}

#[test]
fn rejects_positions_outside() {
    check_limits([2048, 128, 2048], |[x, y, z]| {
        BlockPos::new(x, y, z).is_some()
    });
    check_limits([64, 4, 64], |[x, y, z]| ChunkPos::new(x, y, z).is_some());
    check_limits([32, 32, 32], |[x, y, z]| LocalPos::new(x, y, z).is_some());
    check_limits([64, 64], |[x, z]| PlotPos::new(x, z).is_some());
}
