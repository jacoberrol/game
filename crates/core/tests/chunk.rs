use game_core::catalog::AIR;
use game_core::chunk::{Chunk, DecodeError};
use game_core::position::LocalPos;

fn positions() -> impl Iterator<Item = LocalPos> {
    (0..32 * 32 * 32).map(|i| LocalPos::new(i % 32, i / 1024, i / 32 % 32).unwrap())
}

/// A chunk whose blocks are given by their position in the order of `positions`.
fn chunk(block: impl Fn(u16) -> u16) -> Chunk {
    let mut chunk = Chunk::default();
    for (i, pos) in (0..).zip(positions()) {
        chunk.set(pos, block(i));
    }
    chunk
}

#[test]
fn every_block_is_stored_separately() {
    assert!(positions().all(|pos| Chunk::default().get(pos) == AIR));
    let chunk = chunk(|i| i);
    for (i, pos) in (0..).zip(positions()) {
        assert_eq!(chunk.get(pos), i);
    }
}

#[test]
fn random_edits_give_the_same_blocks_as_a_plain_array() {
    let mut random = 1_u32;
    let mut below = |limit: u16| {
        random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        ((random >> 16) % u32::from(limit)) as u16
    };
    let positions: Vec<_> = positions().collect();
    let mut chunk = Chunk::default();
    let mut plain = vec![AIR; positions.len()];
    // More and more kinds of blocks, up to all numbers, and then few again.
    for kinds in [1, 2, 16, 17, 18, 256, 257, 258, u16::MAX, 3] {
        for _ in 0..5000 {
            let index = usize::from(below(positions.len() as u16));
            // Also uses the highest numbers.
            let block = u16::MAX - below(kinds);
            chunk.set(positions[index], block);
            plain[index] = block;
            assert_eq!(chunk.get(positions[index]), block);
        }
        assert!((positions.iter().zip(&plain)).all(|(&pos, &block)| chunk.get(pos) == block));
        assert!(Chunk::decode(&chunk.encode()).unwrap() == chunk);
    }
}

#[test]
fn chunks_are_equal_if_their_blocks_are() {
    let pos = LocalPos::new(3, 4, 5).unwrap();
    for kinds in [1, 2, 16, 17, 256, 257] {
        let original = chunk(|i| i % kinds);
        // The same blocks, set in another order.
        let mut backwards = Chunk::default();
        for (i, pos) in (0..).zip(positions()).collect::<Vec<_>>().into_iter().rev() {
            backwards.set(pos, i % kinds);
        }
        assert!(backwards == original);
        assert_eq!(backwards.encode(), original.encode());

        // A kind that comes and goes leaves no trace.
        let mut edited = original.clone();
        edited.set(pos, 999);
        assert!(edited != original);
        edited.set(pos, original.get(pos));
        assert!(edited == original);
        assert_eq!(edited.encode(), original.encode());
    }
}

#[test]
fn compact_form_survives_a_round_trip() {
    let chunks = [
        Chunk::default(),
        chunk(|_| u16::MAX),
        chunk(|i| i / 5000),
        chunk(|i| i % 2),
        chunk(|i| u16::MAX - i),
    ];
    for chunk in chunks {
        assert!(Chunk::decode(&chunk.encode()).unwrap() == chunk);
    }
}

#[test]
fn compact_form_is_small_for_simple_chunks() {
    assert!(Chunk::default().encode().len() < 10);
    assert!(chunk(|i| i / 5000).encode().len() < 50);
}

/// Saved worlds depend on this format. If it changes, the version must too.
#[test]
fn compact_form_is_stable() {
    // Version, 2 blocks, blocks 0 and 300, 1 x first, 32767 x second.
    let bytes = [1, 2, 0, 0xac, 2, 0, 1, 1, 0xff, 0xff, 1];
    let chunk = chunk(|i| if i == 0 { 0 } else { 300 });
    assert_eq!(chunk.encode(), bytes);
    assert!(Chunk::decode(&bytes).unwrap() == chunk);
}

#[test]
fn rejects_malformed_input() {
    let cases: [(&[u8], DecodeError); 11] = [
        (&[], DecodeError::Truncated),
        (&[2, 1, 0, 0, 0x80, 0x80, 2], DecodeError::UnknownVersion(2)),
        // Palette too long, and cut off.
        (&[1, 0x81, 0x80, 2], DecodeError::TooLarge),
        (&[1, 3, 0], DecodeError::Truncated),
        // Block number above the 16-bit range, and an endless number.
        (&[1, 1, 0x80, 0x80, 4], DecodeError::InvalidNumber),
        (&[1, 0xff, 0xff, 0xff, 0xff], DecodeError::InvalidNumber),
        // Palette position that does not exist, and an empty run.
        (&[1, 1, 0, 1, 1], DecodeError::InvalidNumber),
        (&[1, 1, 0, 0, 0], DecodeError::InvalidNumber),
        // One block too few, one too many, and a byte after the end.
        (&[1, 1, 0, 0, 0xff, 0xff, 1], DecodeError::Truncated),
        (&[1, 1, 0, 0, 0x81, 0x80, 2], DecodeError::TooLarge),
        (&[1, 1, 0, 0, 0x80, 0x80, 2, 0], DecodeError::TooLarge),
    ];
    for (bytes, error) in cases {
        assert_eq!(Chunk::decode(bytes), Err(error), "{bytes:?}");
    }
}

#[test]
fn damaged_input_never_panics() {
    let bytes = chunk(|i| i / 300).encode();
    for end in 0..bytes.len() {
        assert_eq!(Chunk::decode(&bytes[..end]), Err(DecodeError::Truncated));
    }
    for position in 0..bytes.len() {
        for value in 0..=u8::MAX {
            let mut damaged = bytes.clone();
            damaged[position] = value;
            // Either result is fine, since some damage gives another valid chunk.
            let _ = Chunk::decode(&damaged);
        }
    }
}
