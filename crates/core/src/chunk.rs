//! A cube of blocks and its compact byte form.

use std::collections::HashMap;
use std::fmt;

use crate::CHUNK_SIZE;
use crate::catalog::AIR;
use crate::position::LocalPos;

/// Number of blocks in a chunk.
pub(crate) const VOLUME: usize = (CHUNK_SIZE * CHUNK_SIZE * CHUNK_SIZE) as usize;

/// First byte of the compact form. Change it whenever the format changes.
const FORMAT_VERSION: u8 = 1;

/// The blocks of one chunk, as numbers from the world's
/// [`ItemNumbers`](crate::catalog::ItemNumbers).
#[derive(Debug, Clone)]
pub struct Chunk {
    blocks: Blocks,
}

/// The fewer kinds of blocks there are, the less memory they take. A palette lists the kinds,
/// and may still hold some that are gone.
#[derive(Debug, Clone)]
enum Blocks {
    /// All blocks are of one kind.
    Same(u16),
    /// For up to 16 kinds: palette positions, two per byte with the first in the low half.
    Half {
        palette: Vec<u16>,
        positions: Vec<u8>,
    },
    /// For up to 256 kinds: palette positions.
    Byte {
        palette: Vec<u16>,
        positions: Vec<u8>,
    },
    /// For any number of kinds: the block numbers.
    Full(Vec<u16>),
}

impl Default for Chunk {
    /// A chunk of air.
    fn default() -> Self {
        Self {
            blocks: Blocks::Same(AIR),
        }
    }
}

impl PartialEq for Chunk {
    fn eq(&self, other: &Self) -> bool {
        self.to_numbers() == other.to_numbers()
    }
}

impl Eq for Chunk {}

impl Chunk {
    /// A chunk of one kind of block.
    pub fn filled(block: u16) -> Self {
        Self {
            blocks: Blocks::Same(block),
        }
    }

    /// Whether some block can be one of a kind. Quick, but may also be true for kinds that are
    /// gone.
    pub fn may_have(&self, is_kind: impl Fn(u16) -> bool) -> bool {
        match &self.blocks {
            Blocks::Same(block) => is_kind(*block),
            Blocks::Half { palette, .. } | Blocks::Byte { palette, .. } => {
                palette.iter().any(|block| is_kind(*block))
            }
            Blocks::Full(numbers) => numbers.iter().any(|block| is_kind(*block)),
        }
    }

    pub fn get(&self, pos: LocalPos) -> u16 {
        let index = pos.index();
        match &self.blocks {
            Blocks::Same(block) => *block,
            Blocks::Half { palette, positions } => {
                let position = positions[index / 2] >> (index % 2 * 4) & 0xf;
                palette[usize::from(position)]
            }
            Blocks::Byte { palette, positions } => palette[usize::from(positions[index])],
            Blocks::Full(numbers) => numbers[index],
        }
    }

    pub fn set(&mut self, pos: LocalPos, block: u16) {
        let index = pos.index();
        match &mut self.blocks {
            Blocks::Same(same) if *same == block => return,
            Blocks::Same(_) => {}
            Blocks::Half { palette, positions } => {
                if let Some(position) = position_in(palette, block, 16) {
                    let shift = index % 2 * 4;
                    let pair = &mut positions[index / 2];
                    *pair = *pair & !(0xf << shift) | position << shift;
                    return;
                }
            }
            Blocks::Byte { palette, positions } => {
                if let Some(position) = position_in(palette, block, 256) {
                    positions[index] = position;
                    return;
                }
            }
            Blocks::Full(numbers) => {
                numbers[index] = block;
                return;
            }
        }
        // There is no room for another kind.
        let mut numbers = self.to_numbers();
        numbers[index] = block;
        *self = Self::from_numbers(numbers);
    }

    /// The numbers of all blocks, in storage order.
    fn to_numbers(&self) -> Vec<u16> {
        match &self.blocks {
            Blocks::Same(block) => vec![*block; VOLUME],
            Blocks::Half { palette, positions } => (positions.iter())
                .flat_map(|pair| [pair & 0xf, pair >> 4])
                .map(|position| palette[usize::from(position)])
                .collect(),
            Blocks::Byte { palette, positions } => (positions.iter())
                .map(|&position| palette[usize::from(position)])
                .collect(),
            Blocks::Full(numbers) => numbers.clone(),
        }
    }

    /// Stores `VOLUME` block numbers in the smallest way.
    pub(crate) fn from_numbers(numbers: Vec<u16>) -> Self {
        let mut palette = Vec::new();
        let mut positions = Vec::with_capacity(VOLUME);
        for run in numbers.chunk_by(|a, b| a == b) {
            let Some(position) = position_in(&mut palette, run[0], 256) else {
                return Self {
                    blocks: Blocks::Full(numbers),
                };
            };
            positions.resize(positions.len() + run.len(), position);
        }
        let blocks = match palette.len() {
            1 => Blocks::Same(palette[0]),
            2..=16 => {
                let (pairs, _) = positions.as_chunks();
                let positions = pairs.iter().map(|[a, b]| a | b << 4).collect();
                Blocks::Half { palette, positions }
            }
            _ => Blocks::Byte { palette, positions },
        };
        Self { blocks }
    }

    /// The compact form, for saving and sending.
    ///
    /// It is a version byte, the number of different blocks, each of those block numbers
    /// (the palette), and then runs of equal blocks as pairs of palette position and
    /// length. Everything after the version is a LEB128 variable-length integer.
    pub fn encode(&self) -> Vec<u8> {
        let mut palette = Vec::new();
        let mut positions = HashMap::new();
        let mut runs = Vec::new();
        for run in self.to_numbers().chunk_by(|a, b| a == b) {
            let position = *positions.entry(run[0]).or_insert_with(|| {
                palette.push(run[0]);
                palette.len() - 1
            });
            write_number(&mut runs, position);
            write_number(&mut runs, run.len());
        }

        let mut bytes = vec![FORMAT_VERSION];
        write_number(&mut bytes, palette.len());
        for block in palette {
            write_number(&mut bytes, block.into());
        }
        bytes.extend(runs);
        bytes
    }

    /// Reads the compact form. The input may be untrusted.
    ///
    /// Block numbers are not checked against the world's item numbers.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let (&version, mut bytes) = bytes.split_first().ok_or(DecodeError::Truncated)?;
        if version != FORMAT_VERSION {
            return Err(DecodeError::UnknownVersion(version));
        }

        let palette_len = read_number(&mut bytes)?;
        if palette_len > VOLUME {
            return Err(DecodeError::TooLarge);
        }
        let palette = (0..palette_len)
            .map(|_| {
                let block = read_number(&mut bytes)?;
                u16::try_from(block).map_err(|_| DecodeError::InvalidNumber)
            })
            .collect::<Result<Vec<_>, _>>()?;

        let mut blocks = Vec::with_capacity(VOLUME);
        while blocks.len() < VOLUME {
            let position = read_number(&mut bytes)?;
            let block = *palette.get(position).ok_or(DecodeError::InvalidNumber)?;
            let length = read_number(&mut bytes)?;
            if length == 0 {
                return Err(DecodeError::InvalidNumber);
            }
            if length > VOLUME - blocks.len() {
                return Err(DecodeError::TooLarge);
            }
            blocks.resize(blocks.len() + length, block);
        }
        if !bytes.is_empty() {
            return Err(DecodeError::TooLarge);
        }
        Ok(Self::from_numbers(blocks))
    }
}

/// Where `block` is in the palette. Adds it if it is new, or returns `None` if there are
/// already `limit` kinds, which is at most 256.
fn position_in(palette: &mut Vec<u16>, block: u16, limit: usize) -> Option<u8> {
    let position = palette.iter().position(|&kind| kind == block);
    let position = position.unwrap_or(palette.len());
    if position == limit {
        return None;
    }
    if position == palette.len() {
        palette.push(block);
    }
    Some(position as u8)
}

fn write_number(bytes: &mut Vec<u8>, mut number: usize) {
    while number >= 0x80 {
        bytes.push(number as u8 | 0x80);
        number >>= 7;
    }
    bytes.push(number as u8);
}

/// Takes one number off the front of `bytes`. Three bytes hold every number in the format.
fn read_number(bytes: &mut &[u8]) -> Result<usize, DecodeError> {
    let mut number = 0;
    for shift in [0, 7, 14] {
        let (&byte, rest) = bytes.split_first().ok_or(DecodeError::Truncated)?;
        *bytes = rest;
        number |= usize::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Ok(number);
        }
    }
    Err(DecodeError::InvalidNumber)
}

#[derive(Debug, PartialEq, Eq)]
pub enum DecodeError {
    UnknownVersion(u8),
    /// The input ends before the chunk is complete.
    Truncated,
    /// The input holds more than one chunk's worth of data.
    TooLarge,
    /// A block number, palette position or run length is out of range.
    InvalidNumber,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::UnknownVersion(version) => write!(f, "unknown chunk format version {version}"),
            Self::Truncated => write!(f, "chunk data ends too early"),
            Self::TooLarge => write!(f, "chunk data is larger than one chunk"),
            Self::InvalidNumber => write!(f, "chunk data contains a number out of range"),
        }
    }
}

impl std::error::Error for DecodeError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fewer_kinds_of_blocks_are_stored_in_fewer_bits() {
        let bits = |chunk: &Chunk| match chunk.blocks {
            Blocks::Same(_) => 0,
            Blocks::Half { .. } => 4,
            Blocks::Byte { .. } => 8,
            Blocks::Full(_) => 16,
        };
        for (kinds, expected) in [(1, 0), (2, 4), (16, 4), (17, 8), (256, 8), (257, 16)] {
            let chunk = Chunk::from_numbers((0..VOLUME as u16).map(|i| i % kinds).collect());
            assert_eq!(bits(&chunk), expected, "{kinds} kinds");
            let decoded = Chunk::decode(&chunk.encode()).unwrap();
            assert_eq!(bits(&decoded), expected, "{kinds} kinds, decoded");
        }
    }
}
