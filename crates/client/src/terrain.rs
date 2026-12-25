//! The blocks around the player, and which of them to draw. Meshes are built on background
//! threads.
//!
//! The world comes in columns: all chunks above each other.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use game_core::catalog::AIR;
use game_core::chunk::Chunk;
use game_core::position::{BlockPos, ChunkPos};
use game_core::{CHUNK_SIZE, WORLD_HEIGHT};
use glam::{IVec2, IVec3, Vec3, Vec3Swizzles};

use crate::mesh::{self, Looks, Neighborhood, Vertex};

const CHUNK: f32 = CHUNK_SIZE as f32;
/// How far to see sideways, in blocks.
pub const VIEW_DISTANCE: f32 = 8.0 * CHUNK;
/// How much farther than the view distance a mesh can be before it is dropped, so that
/// moving back and forth does not build it again.
const SLACK: f32 = 2.0 * CHUNK;
/// Jobs handed out per thread, including results that are not taken yet. Few, so that the
/// nearest columns go first when the camera moves, but enough to keep the threads busy.
const JOBS_PER_THREAD: usize = 4;

/// A column of the world, counted in chunks along x and z.
pub type Column = IVec2;
/// From the bottom up.
type Chunks = Arc<Vec<Chunk>>;

/// How far a column is from `position` sideways, in blocks. 0 inside the column.
pub fn distance(column: Column, position: Vec3) -> f32 {
    let start = column.as_vec2() * CHUNK;
    let nearest = position.xz().clamp(start, start + CHUNK);
    nearest.distance(position.xz())
}

/// What to draw for one column.
pub struct ColumnMesh {
    pub column: Column,
    /// Chunks with something to draw, by the position of their lowest corner in blocks.
    pub chunks: Vec<(IVec3, Vec<Vertex>)>,
}

impl ColumnMesh {
    /// Size of the vertices in bytes.
    pub fn size(&self) -> usize {
        let vertices = self.chunks.iter().map(|(_, vertices)| vertices.len());
        vertices.sum::<usize>() * size_of::<Vertex>()
    }
}

/// Has the chunks of the 3 x 3 columns around this one, or `None` outside the world.
struct Job(Column, [Option<Chunks>; 9]);

/// Keeps the blocks and builds the meshes around the camera, nearest first.
pub struct Terrain {
    view_distance: f32,
    /// Everything that was inserted and not removed.
    columns: HashMap<Column, Chunks>,
    /// Columns whose mesh is built or being built.
    meshed: HashSet<Column>,
    /// Meshes that are built but not taken yet.
    ready: VecDeque<ColumnMesh>,
    /// Jobs handed out that have not come back.
    running: usize,
    threads: Vec<JoinHandle<()>>,
    /// Only `None` while dropping.
    channels: Option<(Sender<Job>, Receiver<ColumnMesh>)>,
}

impl Terrain {
    /// Starts the threads, which stop when this is dropped.
    pub fn new(looks: Looks, view_distance: f32) -> Self {
        // Half of the cores, so that the rest can keep the game smooth.
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        let looks = Arc::new(looks);
        let (jobs, job_queue) = channel();
        let job_queue = Arc::new(Mutex::new(job_queue));
        let (done, results) = channel();
        let threads = (0..(cores / 2).max(1))
            .map(|_| {
                let (looks, jobs, done) = (looks.clone(), job_queue.clone(), done.clone());
                std::thread::spawn(move || work(&looks, &jobs, &done))
            })
            .collect();
        Self {
            view_distance,
            columns: HashMap::new(),
            meshed: HashSet::new(),
            ready: VecDeque::new(),
            running: 0,
            threads,
            channels: Some((jobs, results)),
        }
    }

    /// Adds the chunks of a column, from the bottom up.
    pub fn insert(&mut self, column: Column, chunks: Vec<Chunk>) {
        self.columns.insert(column, Arc::new(chunks));
    }

    /// Forgets the blocks of a column. Its mesh stays until it is too far away.
    pub fn remove(&mut self, column: Column) {
        self.columns.remove(&column);
    }

    /// The block at a position, or `None` if its column is not here.
    pub fn block(&self, pos: BlockPos) -> Option<u16> {
        let chunk = pos.chunk();
        let chunks = (self.columns).get(&IVec2::new(chunk.x() as i32, chunk.z() as i32))?;
        Some(chunks.get(chunk.y() as usize)?.get(pos.local()))
    }

    /// Whether the column at `position` and all around it are here.
    pub fn has_land_around(&self, position: Vec3) -> bool {
        let center = (position.xz() / CHUNK).floor().as_ivec2();
        (around(center).iter())
            .all(|column| self.columns.contains_key(column) || !in_world(*column))
    }

    /// Starts building what the camera at `position` can see and is not built yet. Returns
    /// columns that are now too far away and must no longer be drawn.
    pub fn update(&mut self, position: Vec3) -> Vec<Column> {
        while let Some((_, results)) = &self.channels
            && let Ok(done) = results.try_recv()
        {
            self.finish(done);
        }

        let limit = self.view_distance + SLACK;
        let far = |column: &Column| distance(*column, position) > limit;
        let dropped = self.meshed.extract_if(far).collect();
        self.ready.retain(|mesh| !far(&mesh.column));

        self.hand_out_jobs(position);
        dropped
    }

    /// Takes the next column to draw. It replaces an earlier one at the same place.
    pub fn next_mesh(&mut self) -> Option<ColumnMesh> {
        self.ready.pop_front()
    }

    /// Whether everything in view that could be built at the last update is built and taken.
    pub fn is_complete(&self) -> bool {
        self.running == 0 && self.ready.is_empty()
    }

    /// Waits until another job is done. There must be one running.
    pub fn wait(&mut self) {
        if let Some((_, results)) = &self.channels {
            let done = results.recv().expect("the terrain threads have stopped");
            self.finish(done);
        }
    }

    fn finish(&mut self, mesh: ColumnMesh) {
        self.running -= 1;
        // It may be too far away by now.
        if self.meshed.contains(&mesh.column) {
            self.ready.push_back(mesh);
        }
    }

    fn hand_out_jobs(&mut self, position: Vec3) {
        let limit = self.threads.len() * JOBS_PER_THREAD;
        for column in columns_in_view(position, self.view_distance) {
            if self.running + self.ready.len() >= limit {
                return;
            }
            if self.meshed.contains(&column) {
                continue;
            }
            let around = around(column);
            let chunks = around.map(|column| self.columns.get(&column).cloned());
            let complete = (around.iter().zip(&chunks))
                .all(|(column, chunks)| chunks.is_some() || !in_world(*column));
            if complete {
                self.meshed.insert(column);
                self.start(Job(column, chunks));
            }
        }
    }

    fn start(&mut self, job: Job) {
        if let Some((jobs, _)) = &self.channels {
            jobs.send(job).expect("the terrain threads have stopped");
            self.running += 1;
        }
    }
}

impl Drop for Terrain {
    fn drop(&mut self) {
        // Without the channels, each thread stops after the job it is working on.
        self.channels = None;
        for thread in self.threads.drain(..) {
            // A panic was already printed.
            let _ = thread.join();
        }
    }
}

/// Does jobs until the other side is gone.
fn work(looks: &Looks, jobs: &Mutex<Receiver<Job>>, results: &Sender<ColumnMesh>) {
    loop {
        // The lock is only held while waiting for a job, not while doing it.
        let Ok(Ok(Job(column, chunks))) = jobs.lock().map(|jobs| jobs.recv()) else {
            return;
        };
        let done = build_mesh(looks, column, &chunks);
        if results.send(done).is_err() {
            return;
        }
    }
}

/// Where the chunks of a column are, from the bottom up. None outside the world.
pub fn chunk_positions(column: Column) -> impl Iterator<Item = ChunkPos> {
    (0..).map_while(move |y| ChunkPos::new(column.x, y, column.y))
}

pub fn in_world(column: Column) -> bool {
    chunk_positions(column).next().is_some()
}

fn build_mesh(looks: &Looks, column: Column, around: &[Option<Chunks>; 9]) -> ColumnMesh {
    let mut chunks = Vec::new();
    for y in 0..(WORLD_HEIGHT / CHUNK_SIZE) as i32 {
        let origin = IVec3::new(column.x, y, column.y) * CHUNK_SIZE as i32;
        let blocks = Neighborhood::new(|pos| block(column, around, origin + pos));
        let quads = mesh::build(&blocks, looks);
        if !quads.is_empty() {
            let vertices = quads.iter().flat_map(mesh::Quad::vertices).collect();
            chunks.push((origin, vertices));
        }
    }
    ColumnMesh { column, chunks }
}

/// The block at a position in the world, in one of the 3 x 3 columns around `column`.
/// `None` outside the world, except above it, where there is air.
fn block(column: Column, around: &[Option<Chunks>; 9], pos: IVec3) -> Option<u16> {
    let height = WORLD_HEIGHT as i32;
    let inside = BlockPos::new(pos.x, pos.y.min(height - 1), pos.z)?;
    if pos.y >= height {
        return Some(AIR);
    }
    let chunk = inside.chunk();
    let offset = IVec2::new(chunk.x() as i32, chunk.z() as i32) - column + 1;
    let chunks = around[(offset.y * 3 + offset.x) as usize].as_ref()?;
    Some(chunks[chunk.y() as usize].get(inside.local()))
}

/// The 3 x 3 columns around and including `column`, in rows along x.
fn around(column: Column) -> [Column; 9] {
    std::array::from_fn(|index| {
        let index = index as i32;
        column + IVec2::new(index % 3, index / 3) - 1
    })
}

/// The columns with a part closer than `view_distance`, nearest first.
pub fn columns_in_view(position: Vec3, view_distance: f32) -> Vec<Column> {
    let center = (position.xz() / CHUNK).floor().as_ivec2();
    let reach = (view_distance / CHUNK).ceil() as i32;
    let mut columns: Vec<_> = (-reach..=reach)
        .flat_map(|z| (-reach..=reach).map(move |x| center + IVec2::new(x, z)))
        .filter(|column| in_world(*column) && distance(*column, position) < view_distance)
        .collect();
    columns.sort_by(|a, b| distance(*a, position).total_cmp(&distance(*b, position)));
    columns
}

#[cfg(test)]
mod tests {
    use game_core::position::LocalPos;

    use super::*;
    use crate::mesh::BlockLook;
    use crate::world::unknown_texture;

    const VIEW: f32 = 1.5 * CHUNK;

    fn terrain() -> Terrain {
        let unknown = BlockLook {
            look: unknown_texture().look,
            layer: 0,
        };
        let looks = Looks {
            unknown,
            by_number: Vec::new(),
        };
        Terrain::new(looks, VIEW)
    }

    /// A column with one block, whose place and number depend on the column.
    fn chunks(column: Column) -> Vec<Chunk> {
        let mut chunks = vec![Chunk::default(); (WORLD_HEIGHT / CHUNK_SIZE) as usize];
        let x = column.x.rem_euclid(CHUNK_SIZE as i32);
        chunks[1].set(LocalPos::new(x, 2, 3).unwrap(), 1 + column.y as u16);
        chunks
    }

    /// Adds all columns near a position, as the server does.
    fn insert_around(terrain: &mut Terrain, position: Vec3) {
        for column in columns_in_view(position, VIEW + 1.5 * CHUNK) {
            terrain.insert(column, chunks(column));
        }
    }

    /// Builds everything in view. Returns the new meshes and the dropped columns.
    fn build(terrain: &mut Terrain, position: Vec3) -> (HashSet<Column>, HashSet<Column>) {
        let mut meshes = HashSet::new();
        let mut dropped = HashSet::new();
        loop {
            dropped.extend(terrain.update(position));
            for mesh in std::iter::from_fn(|| terrain.next_mesh()) {
                assert!(mesh.size() > 0);
                assert!(meshes.insert(mesh.column), "built twice");
            }
            if terrain.is_complete() {
                return (meshes, dropped);
            }
            terrain.wait();
        }
    }

    fn in_view(position: Vec3) -> HashSet<Column> {
        columns_in_view(position, VIEW).into_iter().collect()
    }

    #[test]
    fn columns_in_view_reach_the_view_distance_in_every_direction() {
        let position = Vec3::new(1000.0, 50.0, 1010.0);

        let columns = columns_in_view(position, VIEW_DISTANCE);

        assert_eq!(columns[0], IVec2::new(31, 31));
        assert!(columns.is_sorted_by_key(|column| distance(*column, position)));
        for step in 0..100 {
            let direction = glam::Vec2::from_angle(step as f32);
            let edge = position.xz() + direction * (VIEW_DISTANCE - 0.1);
            assert!(columns.contains(&(edge / CHUNK).floor().as_ivec2()));
        }
    }

    #[test]
    fn builds_what_is_near_once_and_drops_what_is_far() {
        let mut terrain = terrain();
        let start = Vec3::new(1000.0, 50.0, 1000.0);
        insert_around(&mut terrain, start);

        let (near, dropped) = build(&mut terrain, start);
        assert_eq!(near, in_view(start));
        assert!(dropped.is_empty());

        // Moving back and forth a little builds nothing again.
        let beside = start + Vec3::X * CHUNK;
        insert_around(&mut terrain, beside);
        let (_, dropped) = build(&mut terrain, beside);
        assert!(dropped.is_disjoint(&near));
        let (meshes, dropped) = build(&mut terrain, start);
        assert!(meshes.is_empty() && dropped.is_disjoint(&near));

        let far = start + Vec3::X * 500.0;
        insert_around(&mut terrain, far);
        let (meshes, dropped) = build(&mut terrain, far);
        assert_eq!(meshes, in_view(far));
        assert!(dropped.is_superset(&near));

        // The blocks were kept, so the meshes can come back.
        let (meshes, _) = build(&mut terrain, start);
        assert!(meshes.is_superset(&near));
    }

    #[test]
    fn waits_for_all_neighbors_of_a_column() {
        let mut terrain = terrain();
        let position = Vec3::new(1000.0, 50.0, 1000.0);
        let center = columns_in_view(position, VIEW)[0];
        insert_around(&mut terrain, position);
        let missing = center + IVec2::ONE;
        terrain.remove(missing);

        assert!(!terrain.has_land_around(position));
        let (meshes, _) = build(&mut terrain, position);
        assert!(!meshes.is_empty() && !meshes.contains(&center));

        terrain.insert(missing, chunks(missing));
        assert!(terrain.has_land_around(position));
        let (meshes, _) = build(&mut terrain, position);
        assert!(meshes.contains(&center));
    }

    #[test]
    fn builds_the_corner_of_the_world_and_nothing_outside() {
        let mut terrain = terrain();
        insert_around(&mut terrain, Vec3::ZERO);

        let (meshes, _) = build(&mut terrain, Vec3::ZERO);
        assert_eq!(meshes, in_view(Vec3::ZERO));
        assert!(meshes.contains(&IVec2::ZERO));
        assert!(terrain.has_land_around(Vec3::ZERO));

        let (meshes, _) = build(&mut terrain, Vec3::splat(-1000.0));
        assert!(meshes.is_empty());
    }

    #[test]
    fn stops_while_jobs_are_waiting() {
        let mut terrain = terrain();
        let position = Vec3::splat(1000.0);
        insert_around(&mut terrain, position);
        terrain.update(position);
        assert!(!terrain.is_complete());
        drop(terrain);
    }

    #[test]
    fn blocks_come_from_the_right_chunk() {
        let mut terrain = terrain();
        let center = IVec2::new(5, 0);
        let near = around(center);
        for column in near.into_iter().filter(|column| in_world(*column)) {
            terrain.insert(column, chunks(column));
        }
        let neighbors = near.map(|column| terrain.columns.get(&column).cloned());
        let both = |x, y, z| {
            let there = block(center, &neighbors, IVec3::new(x, y, z));
            if let Some(pos) = BlockPos::new(x, y, z) {
                assert_eq!(terrain.block(pos), there);
            }
            there
        };

        for (x, z) in [(4, 0), (5, 0), (6, 0), (4, 1), (5, 1), (6, 1)] {
            let (start_x, start_z) = (x * CHUNK_SIZE as i32, z * CHUNK_SIZE as i32);
            let y = CHUNK_SIZE as i32 + 2;
            assert_eq!(both(start_x + x, y, start_z + 3), Some(1 + z as u16));
            assert_eq!(both(start_x + x, y + 1, start_z + 3), Some(AIR));
            assert_eq!(both(start_x + x + 1, y, start_z + 3), Some(AIR));
        }
        assert_eq!(both(170, WORLD_HEIGHT as i32, 3), Some(AIR));
        assert_eq!(both(170, -1, 3), None);
        assert_eq!(both(170, 5, -1), None);
        assert_eq!(terrain.block(BlockPos::new(1000, 5, 5).unwrap()), None);
    }
}
