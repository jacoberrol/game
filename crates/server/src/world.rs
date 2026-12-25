//! The loaded part of the world, and the threads that generate the rest.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

use game_core::chunk::Chunk;
use game_core::position::{BlockPos, ChunkPos};
use game_core::worldgen::WorldGenerator;
use game_core::{CHUNK_SIZE, WORLD_HEIGHT};
use game_proto::{ChunkColumn, server_message};
use prost::bytes::Bytes;

use crate::encode;

/// Few, to leave the simulation a processor on a small host.
const GENERATOR_THREADS: usize = 2;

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
    /// The encoded message that sends this column, shared by all players.
    message: Bytes,
}

impl Column {
    fn generate(generator: &WorldGenerator, pos: ColumnPos) -> Self {
        let chunks: Vec<_> = pos.chunks().map(|pos| generator.chunk(pos)).collect();
        let message = encode(server_message::Message::ChunkColumn(ChunkColumn {
            x: pos.x,
            z: pos.z,
            chunks: chunks.iter().map(Chunk::encode).collect(),
        }));
        Self { chunks, message }
    }
}

pub struct World {
    columns: HashMap<ColumnPos, Column>,
    /// Columns being generated.
    requested: HashSet<ColumnPos>,
    requests: Sender<ColumnPos>,
    generated: Receiver<(ColumnPos, Column)>,
}

impl World {
    /// Starts the generator threads. They end when the world is dropped.
    pub fn new(generator: WorldGenerator) -> Self {
        let generator = Arc::new(generator);
        let (requests, queue) = mpsc::channel();
        let queue = Arc::new(Mutex::new(queue));
        let (results, generated) = mpsc::channel();
        for _ in 0..GENERATOR_THREADS {
            let (generator, queue, results) = (generator.clone(), queue.clone(), results.clone());
            thread::spawn(move || {
                while let Some(pos) = next_request(&queue) {
                    let column = Column::generate(&generator, pos);
                    if results.send((pos, column)).is_err() {
                        break;
                    }
                }
            });
        }
        Self {
            columns: HashMap::new(),
            requested: HashSet::new(),
            requests,
            generated,
        }
    }

    /// Takes in the columns generated since the last call.
    pub fn receive(&mut self) {
        for (pos, column) in self.generated.try_iter() {
            self.requested.remove(&pos);
            self.columns.insert(pos, column);
        }
    }

    /// The message that sends a column. If it is not loaded, starts generating it.
    pub fn message(&mut self, pos: ColumnPos) -> Option<Bytes> {
        if let Some(column) = self.columns.get(&pos) {
            return Some(column.message.clone());
        }
        if self.requested.insert(pos) {
            self.requests
                .send(pos)
                .expect("the generator threads are running");
        }
        None
    }

    /// The block at a position, or `None` if it is not loaded.
    pub fn block(&self, pos: BlockPos) -> Option<u16> {
        let chunk = pos.chunk();
        let column = ColumnPos {
            x: chunk.x() as i32,
            z: chunk.z() as i32,
        };
        let chunks = &self.columns.get(&column)?.chunks;
        Some(chunks[chunk.y() as usize].get(pos.local()))
    }

    /// Unloads the columns for which `keep` is false.
    pub fn retain(&mut self, keep: impl Fn(ColumnPos) -> bool) {
        self.columns.retain(|&pos, _| keep(pos));
    }
}

/// Waits for the next column to generate. `None` once the world is dropped.
fn next_request(queue: &Mutex<Receiver<ColumnPos>>) -> Option<ColumnPos> {
    queue.lock().ok()?.recv().ok()
}
