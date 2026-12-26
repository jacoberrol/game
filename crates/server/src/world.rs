//! The loaded part of the world, and the threads that load the rest.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use game_core::chunk::Chunk;
use game_core::position::{BlockPos, ChunkPos};
use game_core::worldgen::WorldGenerator;
use game_core::{CHUNK_SIZE, WORLD_HEIGHT};
use game_proto::{ChunkColumn, server_message};
use rusqlite::Connection;
use tokio_tungstenite::tungstenite::Message as Frame;

use crate::saving::{self, Unsaved};
use crate::{encode, log};

/// Few, to leave the simulation a processor on a small host.
pub const GENERATOR_THREADS: usize = 2;

/// Fills a column that cannot be read. No item gets this number, so clients and the server take
/// it for something solid, and nobody can take it for real land.
const UNREADABLE: u16 = u16::MAX;

/// All chunks at one place, counted in chunks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ColumnPos {
    pub x: i32,
    pub z: i32,
}

impl ColumnPos {
    /// The column that holds a position in blocks.
    pub fn at([x, _, z]: [f64; 3]) -> Self {
        let chunk = |value: f64| (value / f64::from(CHUNK_SIZE)).floor() as i32;
        Self {
            x: chunk(x),
            z: chunk(z),
        }
    }

    /// The column that holds a chunk.
    pub fn of(chunk: ChunkPos) -> Self {
        Self {
            x: chunk.x() as i32,
            z: chunk.z() as i32,
        }
    }

    /// Whether this column is at most `reach` columns away.
    ///
    /// A client that draws everything within `reach - 1` chunks also needs all eight
    /// neighbors of what it draws, wherever in its column the player stands. This is that
    /// shape: a circle, widened by one column for the neighbors and one for the player.
    pub fn is_within(self, reach: i32, center: Self) -> bool {
        let beyond = |a: i32, b: i32| (a.abs_diff(b) as i32 - 2).max(0);
        beyond(self.x, center.x).pow(2) + beyond(self.z, center.z).pow(2) < (reach - 1).pow(2)
    }

    /// The chunks from the bottom up, or none outside the world.
    fn chunks(self) -> impl Iterator<Item = ChunkPos> {
        let height = (WORLD_HEIGHT / CHUNK_SIZE) as i32;
        (0..height).filter_map(move |y| ChunkPos::new(self.x, y, self.z))
    }

    pub fn is_in_world(self) -> bool {
        self.chunks().next().is_some()
    }
}

struct Column {
    /// From the bottom up.
    chunks: Vec<Chunk>,
    /// The encoded message that sends this column, shared by all players. `None` after a
    /// change, until someone needs it.
    message: Option<Frame>,
}

impl Column {
    /// Reads the chunks that were saved and generates the others.
    fn load(
        generator: &WorldGenerator,
        reader: Option<&Connection>,
        pos: ColumnPos,
    ) -> Result<Self, saving::Error> {
        let mut saved = match reader {
            Some(reader) => saving::read_column(reader, pos.x, pos.z)?,
            None => HashMap::new(),
        };
        let chunk = |pos| saved.remove(&pos).unwrap_or_else(|| generator.chunk(pos));
        let mut column = Self {
            chunks: pos.chunks().map(chunk).collect(),
            message: None,
        };
        column.message(pos);
        Ok(column)
    }

    fn message(&mut self, pos: ColumnPos) -> Frame {
        let encoded = || {
            encode(server_message::Message::ChunkColumn(ChunkColumn {
                x: pos.x,
                z: pos.z,
                chunks: self.chunks.iter().map(Chunk::encode).collect(),
            }))
        };
        self.message.get_or_insert_with(encoded).clone()
    }
}

pub struct World {
    pub generator: Arc<WorldGenerator>,
    columns: HashMap<ColumnPos, Column>,
    /// Chunks that differ from the file. Their columns stay loaded, so whoever needs one again
    /// gets it with its changes, and what the generator threads read is never out of date.
    /// Without a file, that is every chunk that was ever changed.
    pub unsaved: Unsaved<ChunkPos>,
    /// Columns that could not be read from the file. They are never loaded again, because
    /// generating them would later replace what was built there.
    unreadable: HashSet<ColumnPos>,
    /// Columns being loaded.
    requested: HashSet<ColumnPos>,
    requests: Sender<ColumnPos>,
    loaded: Receiver<(ColumnPos, Result<Column, saving::Error>)>,
    threads: Vec<JoinHandle<()>>,
}

impl World {
    /// Starts the generator threads. They end when the world is dropped. Each takes one of the
    /// readers of the world's file, if it has one.
    pub fn new(generator: WorldGenerator, mut readers: Vec<Connection>) -> Self {
        let generator = Arc::new(generator);
        let (requests, queue) = mpsc::channel();
        let queue = Arc::new(Mutex::new(queue));
        let (results, loaded) = mpsc::channel();
        let start_thread = |_| {
            let (generator, queue, results) = (generator.clone(), queue.clone(), results.clone());
            let reader = readers.pop();
            thread::spawn(move || {
                while let Some(pos) = next_request(&queue) {
                    let column = Column::load(&generator, reader.as_ref(), pos);
                    if results.send((pos, column)).is_err() {
                        break;
                    }
                }
            })
        };
        let threads = (0..GENERATOR_THREADS).map(start_thread).collect();
        Self {
            generator,
            columns: HashMap::new(),
            unsaved: Unsaved::default(),
            unreadable: HashSet::new(),
            requested: HashSet::new(),
            requests,
            loaded,
            threads,
        }
    }

    /// Ends the generator threads and waits until they have closed their readers.
    pub fn close(self) {
        drop((self.requests, self.loaded));
        for thread in self.threads {
            // A thread that panicked has closed its reader too.
            let _ = thread.join();
        }
    }

    /// Takes in the columns loaded since the last call.
    pub fn receive(&mut self) {
        for (pos, column) in self.loaded.try_iter() {
            self.requested.remove(&pos);
            match column {
                Ok(column) => {
                    self.columns.insert(pos, column);
                }
                Err(error) => {
                    log(format!(
                        "cannot read the land at chunk {}, {} from the world file: {error}. It \
                         is a solid block until the server starts again. The file keeps what it \
                         has there",
                        pos.x, pos.z
                    ));
                    self.unreadable.insert(pos);
                }
            }
        }
    }

    /// The message that sends a column. If it is not loaded, starts loading it.
    pub fn message(&mut self, pos: ColumnPos) -> Option<Frame> {
        if let Some(column) = self.columns.get_mut(&pos) {
            return Some(column.message(pos));
        }
        if self.unreadable.contains(&pos) {
            // Clients wait for all land around them, so they have to get something.
            let chunk = Chunk::filled(UNREADABLE);
            let mut column = Column {
                chunks: pos.chunks().map(|_| chunk.clone()).collect(),
                message: None,
            };
            return Some(column.message(pos));
        }
        if self.requested.insert(pos) {
            self.requests
                .send(pos)
                .expect("the generator threads are running");
        }
        None
    }

    /// The block at a position, or `None` if it is not loaded or cannot be read.
    pub fn block(&self, pos: BlockPos) -> Option<u16> {
        let chunk = pos.chunk();
        let chunks = &self.columns.get(&ColumnPos::of(chunk))?.chunks;
        Some(chunks[chunk.y() as usize].get(pos.local()))
    }

    /// Changes a block, to be saved with the next write. Returns false if it is not loaded.
    pub fn set_block(&mut self, pos: BlockPos, block: u16) -> bool {
        let chunk = pos.chunk();
        let Some(column) = self.columns.get_mut(&ColumnPos::of(chunk)) else {
            return false;
        };
        let blocks = &mut column.chunks[chunk.y() as usize];
        if blocks.get(pos.local()) != block {
            blocks.set(pos.local(), block);
            column.message = None;
            self.unsaved.add(chunk);
        }
        true
    }

    /// Whether nothing more will be known about a column by waiting: it is loaded, or it cannot
    /// be read and is solid.
    pub fn is_settled(&self, pos: ColumnPos) -> bool {
        self.columns.contains_key(&pos) || self.unreadable.contains(&pos)
    }

    /// Copies all unsaved chunks for a write. `unsaved` has to be told how that ends.
    pub fn start_writing(&mut self) -> Vec<(ChunkPos, Chunk)> {
        let columns = &self.columns;
        (self.unsaved.start_writing())
            .map(|&pos| {
                (
                    pos,
                    columns[&ColumnPos::of(pos)].chunks[pos.y() as usize].clone(),
                )
            })
            .collect()
    }

    /// Unloads the columns for which `keep` is false and that have nothing left to save.
    pub fn retain(&mut self, keep: impl Fn(ColumnPos) -> bool) {
        let unsaved: HashSet<_> = self.unsaved.iter().copied().map(ColumnPos::of).collect();
        (self.columns).retain(|&pos, _| keep(pos) || unsaved.contains(&pos));
    }
}

/// Waits for the next column to load. `None` once the world is dropped.
fn next_request(queue: &Mutex<Receiver<ColumnPos>>) -> Option<ColumnPos> {
    queue.lock().ok()?.recv().ok()
}
