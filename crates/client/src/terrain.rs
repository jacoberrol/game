//! Decides which parts of the world to load and builds them on background threads.
//!
//! The world is loaded in columns: all chunks above each other.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use game_core::catalog::AIR;
use game_core::chunk::Chunk;
use game_core::position::{BlockPos, ChunkPos};
use game_core::{CHUNK_SIZE, WORLD_HEIGHT};
use glam::{IVec2, IVec3, Vec3, Vec3Swizzles};

use crate::mesh::{self, Neighborhood, Vertex};
use crate::world::World;

const CHUNK: f32 = CHUNK_SIZE as f32;
/// How far to see sideways, in blocks.
pub const VIEW_DISTANCE: f32 = 8.0 * CHUNK;
/// How much farther than the view distance a column can be before it is dropped. More than
/// the width of a column, because the neighbors of columns in view are needed too.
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

enum Job {
    Generate(Column),
    /// Has the chunks of the 3 x 3 columns around this one, or `None` outside the world.
    Mesh(Column, [Option<Chunks>; 9]),
}

enum Done {
    Generated(Column, Chunks),
    Meshed(ColumnMesh),
}

#[derive(Default)]
struct Loaded {
    /// `None` while they are being generated.
    chunks: Option<Chunks>,
    /// Whether the mesh is built or being built.
    meshed: bool,
}

/// Loads the columns around the camera, nearest first.
pub struct Terrain {
    view_distance: f32,
    columns: HashMap<Column, Loaded>,
    /// Meshes that are built but not taken yet.
    ready: VecDeque<ColumnMesh>,
    /// Jobs handed out that have not come back.
    running: usize,
    threads: Vec<JoinHandle<()>>,
    /// Only `None` while dropping.
    channels: Option<(Sender<Job>, Receiver<Done>)>,
}

impl Terrain {
    /// Starts the threads, which stop when this is dropped.
    pub fn new(world: World, view_distance: f32) -> Self {
        // Half of the cores, so that the rest can keep the game smooth.
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        let world = Arc::new(world);
        let (jobs, job_queue) = channel();
        let job_queue = Arc::new(Mutex::new(job_queue));
        let (done, results) = channel();
        let threads = (0..(cores / 2).max(1))
            .map(|_| {
                let (world, jobs, done) = (world.clone(), job_queue.clone(), done.clone());
                std::thread::spawn(move || work(&world, &jobs, &done))
            })
            .collect();
        Self {
            view_distance,
            columns: HashMap::new(),
            ready: VecDeque::new(),
            running: 0,
            threads,
            channels: Some((jobs, results)),
        }
    }

    /// Starts loading what the camera at `position` can see and is not loaded yet. Returns
    /// columns that are now too far away and must no longer be drawn.
    pub fn update(&mut self, position: Vec3) -> Vec<Column> {
        while let Some((_, results)) = &self.channels
            && let Ok(done) = results.try_recv()
        {
            self.finish(done);
        }

        let limit = self.view_distance + SLACK;
        let far = |column: &Column| distance(*column, position) > limit;
        let dropped: Vec<_> = self.columns.extract_if(|column, _| far(column)).collect();
        self.ready.retain(|mesh| !far(&mesh.column));

        self.hand_out_jobs(position);
        dropped.into_iter().map(|(column, _)| column).collect()
    }

    /// Takes the next column to draw. It replaces an earlier one at the same place.
    pub fn next_mesh(&mut self) -> Option<ColumnMesh> {
        self.ready.pop_front()
    }

    /// Whether everything in view at the last update is loaded and taken.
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

    fn finish(&mut self, done: Done) {
        self.running -= 1;
        // The column may have been dropped in the meantime.
        match done {
            Done::Generated(column, chunks) => {
                if let Some(loaded) = self.columns.get_mut(&column) {
                    loaded.chunks = Some(chunks);
                }
            }
            Done::Meshed(mesh) => {
                if self.columns.contains_key(&mesh.column) {
                    self.ready.push_back(mesh);
                }
            }
        }
    }

    fn hand_out_jobs(&mut self, position: Vec3) {
        let limit = self.threads.len() * JOBS_PER_THREAD;
        for column in columns_in_view(position, self.view_distance) {
            if self
                .columns
                .get(&column)
                .is_some_and(|loaded| loaded.meshed)
            {
                continue;
            }
            let around = around(column);
            for column in around.into_iter().filter(|column| in_world(*column)) {
                if self.running + self.ready.len() >= limit {
                    return;
                }
                if let Entry::Vacant(entry) = self.columns.entry(column) {
                    entry.insert(Loaded::default());
                    self.start(Job::Generate(column));
                }
            }
            let chunks = around.map(|column| self.columns.get(&column)?.chunks.clone());
            let complete = (around.iter().zip(&chunks))
                .all(|(column, chunks)| chunks.is_some() || !in_world(*column));
            if complete && let Some(loaded) = self.columns.get_mut(&column) {
                loaded.meshed = true;
                self.start(Job::Mesh(column, chunks));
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
fn work(world: &World, jobs: &Mutex<Receiver<Job>>, results: &Sender<Done>) {
    loop {
        // The lock is only held while waiting for a job, not while doing it.
        let Ok(Ok(job)) = jobs.lock().map(|jobs| jobs.recv()) else {
            return;
        };
        let done = match job {
            Job::Generate(column) => Done::Generated(column, Arc::new(generate(world, column))),
            Job::Mesh(column, chunks) => Done::Meshed(build_mesh(world, column, &chunks)),
        };
        if results.send(done).is_err() {
            return;
        }
    }
}

fn chunk_positions(column: Column) -> impl Iterator<Item = ChunkPos> {
    (0..).map_while(move |y| ChunkPos::new(column.x, y, column.y))
}

fn in_world(column: Column) -> bool {
    chunk_positions(column).next().is_some()
}

fn generate(world: &World, column: Column) -> Vec<Chunk> {
    let positions = chunk_positions(column);
    positions.map(|pos| world.generator.chunk(pos)).collect()
}

fn build_mesh(world: &World, column: Column, around: &[Option<Chunks>; 9]) -> ColumnMesh {
    let mut chunks = Vec::new();
    for y in 0..(WORLD_HEIGHT / CHUNK_SIZE) as i32 {
        let origin = IVec3::new(column.x, y, column.y) * CHUNK_SIZE as i32;
        let blocks = Neighborhood::new(|pos| block(column, around, origin + pos));
        let quads = mesh::build(&blocks, &world.looks);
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
fn columns_in_view(position: Vec3, view_distance: f32) -> Vec<Column> {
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
    use std::collections::HashSet;

    use super::*;

    const VIEW: f32 = 1.5 * CHUNK;

    fn terrain() -> Terrain {
        Terrain::new(World::load().unwrap(), VIEW)
    }

    /// Loads everything in view. Returns the loaded columns and the dropped ones.
    fn load(terrain: &mut Terrain, position: Vec3) -> (Vec<ColumnMesh>, HashSet<Column>) {
        let mut meshes = Vec::new();
        let mut dropped = HashSet::new();
        loop {
            dropped.extend(terrain.update(position));
            meshes.extend(std::iter::from_fn(|| terrain.next_mesh()));
            if terrain.is_complete() {
                return (meshes, dropped);
            }
            terrain.wait();
        }
    }

    fn columns(meshes: &[ColumnMesh]) -> HashSet<Column> {
        meshes.iter().map(|mesh| mesh.column).collect()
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
    fn loads_what_is_near_once_and_drops_what_is_far() {
        let mut terrain = terrain();
        let start = Vec3::new(1000.0, 50.0, 1000.0);

        let (meshes, dropped) = load(&mut terrain, start);
        assert!(meshes.iter().all(|mesh| mesh.size() > 0));
        let near = columns(&meshes);
        assert_eq!(near.len(), meshes.len());
        assert_eq!(near, columns_in_view(start, VIEW).into_iter().collect());
        assert!(dropped.is_empty());

        // Moving back and forth a little loads nothing again.
        let (_, dropped) = load(&mut terrain, start + Vec3::X * CHUNK);
        assert!(dropped.is_disjoint(&near));
        let (meshes, dropped) = load(&mut terrain, start);
        assert!(meshes.is_empty() && dropped.is_disjoint(&near));

        let (meshes, dropped) = load(&mut terrain, start + Vec3::X * 500.0);
        assert!(!meshes.is_empty());
        assert!(dropped.is_superset(&near));
    }

    #[test]
    fn loads_the_corner_of_the_world_and_nothing_outside() {
        let mut terrain = terrain();

        let (meshes, _) = load(&mut terrain, Vec3::ZERO);
        assert!(columns(&meshes).contains(&IVec2::ZERO));
        assert!(meshes.iter().all(|mesh| mesh.column.min_element() >= 0));

        let (meshes, _) = load(&mut terrain, Vec3::splat(-1000.0));
        assert!(meshes.is_empty());
    }

    #[test]
    fn stops_while_jobs_are_waiting() {
        let mut terrain = terrain();
        terrain.update(Vec3::splat(1000.0));
        assert!(!terrain.is_complete());
        drop(terrain);
    }

    #[test]
    fn blocks_come_from_the_right_chunk() {
        let world = World::load().unwrap();
        let column = IVec2::new(0, 31);
        let chunks = around(column)
            .map(|column| in_world(column).then(|| Arc::new(generate(&world, column))));

        for (x, z) in [(0, 992), (31, 1023), (32, 991), (32, 1024), (5, 1024)] {
            for y in 0..WORLD_HEIGHT as i32 {
                let pos = BlockPos::new(x, y, z).unwrap();
                let expected = world.generator.chunk(pos.chunk()).get(pos.local());
                assert_eq!(block(column, &chunks, IVec3::new(x, y, z)), Some(expected));
            }
        }
        let above = IVec3::new(0, WORLD_HEIGHT as i32, 1000);
        assert_eq!(block(column, &chunks, above), Some(AIR));
        for outside in [above.with_x(-1), IVec3::new(0, -1, 1000)] {
            assert_eq!(block(column, &chunks, outside), None);
        }
    }
}
