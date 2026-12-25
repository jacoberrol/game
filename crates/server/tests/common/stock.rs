//! Counts items and blocks, to find out whether any were created or lost.

use std::collections::BTreeMap;

use game_core::CHUNK_SIZE;
use game_core::block::BlockState;
use game_core::catalog::{Catalog, ItemNumbers};
use game_core::chunk::Chunk;
use game_core::position::LocalPos;

/// How many there are of each item, carried or still in blocks that give it when dug. Digging
/// never changes this. Neither does placing, because no block that players can get gives anything
/// but itself. Only crafting does.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Stock(pub BTreeMap<String, i64>);

impl Stock {
    pub fn add_carried<'a>(&mut self, items: impl IntoIterator<Item = (&'a str, u32)>) {
        for (id, count) in items {
            *self.0.entry(id.to_owned()).or_default() += i64::from(count);
        }
    }

    pub fn add_blocks(&mut self, catalog: &Catalog, numbers: &ItemNumbers, chunk: &Chunk) {
        let mut blocks: BTreeMap<u16, i64> = BTreeMap::new();
        let size = CHUNK_SIZE as i32;
        for index in 0..size * size * size {
            let pos = LocalPos::new(index % size, index / size % size, index / size / size);
            *blocks.entry(chunk.get(pos.unwrap())).or_default() += 1;
        }
        for (block, blocks) in blocks {
            let block = numbers
                .id(BlockState::of(block).number)
                .and_then(|id| catalog.item(id));
            let dig = block.and_then(|item| item.block.as_ref()?.dig.as_ref());
            for (id, count) in dig.iter().flat_map(|dig| &dig.gives) {
                *self.0.entry(id.clone()).or_default() += blocks * i64::from(count.get());
            }
        }
    }
}
