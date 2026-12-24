//! A cube of blocks and its compact byte form.

use std::collections::HashMap;
use std::fmt;

use crate::CHUNK_SIZE;
use crate::catalog::AIR;
use crate::position::LocalPos;

/// Number of blocks in a chunk.
const VOLUME: usize = (CHUNK_SIZE * CHUNK_SIZE * CHUNK_SIZE) as usize;

/// First byte of the compact form. Change it whenever the format changes.
const FORMAT_VERSION: u8 = 1;

/// The blocks of one chunk, as numbers from the world's
/// [`ItemNumbers`](crate::catalog::ItemNumbers).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    /// Always `VOLUME` long.
    blocks: Vec<u16>,
}

impl Default for Chunk {
    /// A chunk of air.
    fn default() -> Self {
        Self {
            blocks: vec![AIR; VOLUME],
        }
    }
}

impl Chunk {
    pub fn get(&self, pos: LocalPos) -> u16 {
        self.blocks[pos.index()]
    }

    pub fn set(&mut self, pos: LocalPos, block: u16) {
        self.blocks[pos.index()] = block;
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
        for run in self.blocks.chunk_by(|a, b| a == b) {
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
        Ok(Self { blocks })
    }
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
