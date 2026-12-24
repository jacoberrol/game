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
