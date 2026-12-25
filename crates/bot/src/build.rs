//! Decides what a bot digs and places.

use std::collections::HashMap;
use std::error::Error;

use game_core::building::{self, BlockRules};
use game_core::catalog::{Catalog, ItemNumbers};
use game_core::chunk::Chunk;
use game_core::movement;
use game_core::position::BlockPos;
use game_proto::input::Action;
use game_proto::{
    BlockPosition, ChangedBlock, ChunkColumn, Input, Inventory, Place, Positions, Welcome,
};

type Failure = Box<dyn Error + Send + Sync>;

/// Inputs to keep digging in one direction. Enough for the hardest block by hand.
const PATIENCE: u32 = 70;

/// Stands in one place, digs what it sees there, and places what it got.
pub struct Builder {
    movement: movement::Settings,
    rules: BlockRules,
    /// All chunks above each other, by where they are along x and z.
    land: HashMap<(i32, i32), Vec<Chunk>>,
    /// Counts by item number.
    inventory: HashMap<u32, u32>,
    position: [f64; 3],
    yaw: f64,
    pitch: f64,
    /// The item to place in this direction, or `None` to dig.
    item: Option<u32>,
    /// The first block to dig in this direction.
    block: Option<BlockPos>,
    /// Inputs left before it looks elsewhere.
    patience: u32,
    random: u32,
    /// Items that it got and placed so far.
    pub got: u32,
    pub placed: u32,
}

impl Builder {
    /// Bots with different numbers build differently.
    pub fn new(number: u32, welcome: &Welcome) -> Result<Self, Failure> {
        let catalog = Catalog::parse(&welcome.items, &welcome.recipes)?;
        let numbers = (welcome.item_numbers.iter())
            .map(|(&number, id)| Ok((u16::try_from(number)?, id.clone())))
            .collect::<Result<Vec<_>, Failure>>()?;
        let numbers = ItemNumbers::from_entries(numbers)?;
        let settings = building::Settings::parse(&welcome.building)?;
        let inventory = welcome.inventory.clone().unwrap_or_default();
        Ok(Self {
            movement: movement::Settings::parse(&welcome.movement)?,
            rules: BlockRules::new(settings, &catalog, &numbers),
            land: HashMap::new(),
            inventory: inventory.items,
            position: [0.0; 3],
            yaw: 0.0,
            pitch: 0.0,
            item: None,
            block: None,
            patience: 0,
            random: number,
            got: 0,
            placed: 0,
        })
    }

    pub fn update(&mut self, positions: &Positions) {
        if let Some(position) = positions.position {
            self.position = [position.x, position.y, position.z];
        }
    }

    pub fn insert(&mut self, column: &ChunkColumn) -> Result<(), Failure> {
        let chunks = column.chunks.iter().map(|chunk| Chunk::decode(chunk));
        let chunks = chunks.collect::<Result<_, _>>()?;
        self.land.insert((column.x, column.z), chunks);
        Ok(())
    }

    pub fn remove(&mut self, x: i32, z: i32) {
        self.land.remove(&(x, z));
    }

    /// Changes a block in a column that the bot has.
    pub fn change(&mut self, pos: BlockPos, changed: &ChangedBlock) -> Result<(), Failure> {
        let chunk = pos.chunk();
        let column = self.land.get_mut(&(chunk.x() as i32, chunk.z() as i32));
        if let Some(chunk) = column.and_then(|chunks| chunks.get_mut(chunk.y() as usize)) {
            chunk.set(pos.local(), u16::try_from(changed.block)?);
        }
        Ok(())
    }

    pub fn carry(&mut self, inventory: Inventory) {
        let total = |items: &HashMap<u32, u32>| items.values().sum::<u32>();
        let (before, now) = (total(&self.inventory), total(&inventory.items));
        self.got += now.saturating_sub(before);
        self.placed += before.saturating_sub(now);
        self.inventory = inventory.items;
    }

    /// Adds where to look and what to do to an input.
    pub fn act(&mut self, input: &mut Input) {
        if self.patience == 0 {
            self.turn();
        }
        self.patience -= 1;
        (input.yaw, input.pitch) = (self.yaw, self.pitch);
        input.action = self.action();
        // A block is placed once, and there is no use in digging air.
        if self.item.is_some() || input.action.is_none() {
            self.patience = 0;
        }
    }

    fn action(&mut self) -> Option<Action> {
        let block_at = |pos: BlockPos| {
            let chunk = pos.chunk();
            let chunks = self.land.get(&(chunk.x() as i32, chunk.z() as i32))?;
            Some(chunks.get(chunk.y() as usize)?.get(pos.local()))
        };
        let eye = self.movement.eye(self.position);
        let target = (self.rules).find_target(eye, self.yaw, self.pitch, block_at)?;
        if let Some(item) = self.item {
            let place = target.in_front()?;
            let block = u16::try_from(item).ok()?;
            let is_allowed =
                (self.rules).can_place(&self.movement, block, place, self.position, &[], block_at);
            let position = Some(message(place));
            return is_allowed.then_some(Action::Place(Place { item, position }));
        }
        self.rules.dig(block_at(target.block)?)?;
        let first = *self.block.get_or_insert(target.block);
        (first == target.block).then_some(Action::Dig(message(first)))
    }

    /// Looks in a new direction, mostly down, and chooses what to do there.
    fn turn(&mut self) {
        self.yaw = self.random(628) / 100.0;
        self.pitch = self.random(200) / 100.0 - 1.5;
        self.patience = PATIENCE;
        self.block = None;
        let place = self.random(2) == 0.0;
        let kinds = self.inventory.len() as u32;
        let kind = self.random(kinds.max(1)) as usize;
        self.item = (self.inventory.keys().nth(kind).copied()).filter(|_| place);
    }

    /// A whole number below `limit`. Any numbers that look random will do.
    fn random(&mut self, limit: u32) -> f64 {
        self.random = (self.random)
            .wrapping_mul(1_664_525)
            .wrapping_add(1_013_904_223);
        f64::from((self.random >> 16) % limit)
    }
}

fn message(pos: BlockPos) -> BlockPosition {
    BlockPosition {
        x: pos.x() as i32,
        y: pos.y() as i32,
        z: pos.z() as i32,
    }
}
