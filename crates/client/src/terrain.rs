//! The blocks around the player, and which of them to draw. Meshes are built on background
//! threads.
//!
//! The world comes in columns: all chunks above each other.

use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use game_core::catalog::AIR;
use game_core::chunk::Chunk;
use game_core::position::{BlockPos, ChunkPos};
use game_core::{CHUNK_SIZE, WORLD_HEIGHT};
use glam::{IVec2, IVec3, Vec3, Vec3Swizzles};

use crate::mesh::{self, CHUNK_LIMIT, Looks, MAX_DETAIL, Mesh, REACH, Shape};

const CHUNK: f32 = CHUNK_SIZE as f32;
/// How far to see sideways, in blocks.
pub const VIEW_DISTANCE: f32 = 8.0 * CHUNK;
/// How much farther than the view distance a mesh can be before it is dropped, so that
/// moving back and forth does not build it again.
const SLACK: f32 = 2.0 * CHUNK;
/// Columns closer than the first are built with the most detail, and so on.
const DETAIL_DISTANCES: [f32; MAX_DETAIL as usize] = [24.0, 80.0];
/// How much farther or closer than that a column must be before it is built again with
/// another level of detail.
const DETAIL_SLACK: f32 = 8.0;
/// Jobs handed out per thread, including results that are not taken yet. Few, so that the
/// nearest columns go first when the camera moves, but enough to keep the threads busy.
const JOBS_PER_THREAD: usize = 4;

/// Most bytes that the mesh of a column can have.
const COLUMN_LIMIT: usize = CHUNK_LIMIT * (WORLD_HEIGHT / CHUNK_SIZE) as usize;
/// Most bytes for all meshes that are being built or wait to be taken.
const WAITING_LIMIT: usize = 8 * COLUMN_LIMIT;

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

/// The level of detail for a column at a distance, if it has the level `now`.
fn detail(distance: f32, now: Option<u8>) -> u8 {
    let level = |distance: f32| {
        let levels = DETAIL_DISTANCES.iter().filter(|limit| distance < **limit);
        levels.count() as u8
    };
    match now {
        None => level(distance),
        Some(now) => now.clamp(
            level(distance + DETAIL_SLACK),
            level(distance - DETAIL_SLACK),
        ),
    }
}

/// What to draw for one column.
pub struct ColumnMesh {
    pub column: Column,
    pub detail: u8,
    /// Pieces of limited size, with the position of the lowest corner of their chunk in
    /// blocks. A chunk can have any number of them.
    pub pieces: Vec<(IVec3, Mesh)>,
}

impl ColumnMesh {
    /// In bytes.
    fn size(&self) -> usize {
        self.pieces.iter().map(|(_, mesh)| mesh.size()).sum()
    }
}

struct Job {
    column: Column,
    detail: u8,
    /// The chunks of the 3 x 3 columns around this one, or `None` outside the world.
    around: [Option<Chunks>; 9],
}

/// A column whose mesh is built or being built.
#[derive(Clone, Copy)]
struct Meshed {
    detail: u8,
    running: bool,
    /// A block has changed since the mesh was started.
    outdated: bool,
}

/// Keeps the blocks and builds the meshes around the camera, nearest first.
pub struct Terrain {
    looks: Arc<Looks>,
    view_distance: f32,
    /// Everything that was inserted and not removed.
    columns: HashMap<Column, Chunks>,
    meshed: HashMap<Column, Meshed>,
    /// Meshes that are built but not taken yet.
    ready: VecDeque<ColumnMesh>,
    /// Jobs handed out that have not come back.
    running: usize,
    /// Whether some jobs were held back because there are enough for now.
    held_back: bool,
    waiting_limit: usize,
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
            looks,
            view_distance,
            columns: HashMap::new(),
            meshed: HashMap::new(),
            ready: VecDeque::new(),
            running: 0,
            held_back: false,
            waiting_limit: WAITING_LIMIT,
            threads,
            channels: Some((jobs, results)),
        }
    }

    /// Adds the chunks of a column, from the bottom up.
    pub fn insert(&mut self, column: Column, chunks: Vec<Chunk>) {
        let chunks = Arc::new(chunks);
        let earlier = self.columns.insert(column, chunks.clone());
        // Meshes can be left from before the column was removed, and its blocks may have changed
        // since.
        if earlier.is_none_or(|earlier| earlier != chunks) {
            for column in around(column) {
                self.outdate(column);
            }
        }
    }

    /// Changes a block. Does nothing if its column is not here.
    pub fn set_block(&mut self, pos: BlockPos, block: u16) {
        let chunk = pos.chunk();
        let column = IVec2::new(chunk.x() as i32, chunk.z() as i32);
        let Some(chunks) = self.columns.get_mut(&column) else {
            return;
        };
        // Meshes being built keep the blocks they started with.
        Arc::make_mut(chunks)[chunk.y() as usize].set(pos.local(), block);
        let place = IVec2::new(pos.x() as i32, pos.z() as i32);
        let [low, high] = [-REACH, REACH].map(|reach| (place + reach) >> CHUNK_SIZE.ilog2());
        for x in low.x..=high.x {
            for z in low.y..=high.y {
                self.outdate(IVec2::new(x, z));
            }
        }
    }

    /// Has the mesh of a column built again, if there is one.
    fn outdate(&mut self, column: Column) {
        if let Some(meshed) = self.meshed.get_mut(&column) {
            meshed.outdated = true;
        }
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

    /// `None` for air.
    pub fn shape(&self, block: u16) -> Option<Shape> {
        self.looks.shape(block)
    }

    /// Whether no block hides `to` from `from`. Glass and plants hide nothing, and neither does
    /// land that is not here.
    pub fn can_see(&self, from: Vec3, to: Vec3) -> bool {
        !blocks_between(from, to).any(|pos| {
            let block = BlockPos::new(pos.x, pos.y, pos.z).and_then(|pos| self.block(pos));
            let shape = block.and_then(|block| self.looks.shape(block));
            matches!(shape, Some(Shape::Cube | Shape::Clump))
        })
    }

    /// Whether the column at `position` and all around it are here.
    pub fn has_land_around(&self, position: Vec3) -> bool {
        let center = (position.xz() / CHUNK).floor().as_ivec2();
        (around(center).iter())
            .all(|column| self.columns.contains_key(column) || !in_world(*column))
    }

    /// Starts building what the camera at `position` can see and is not built yet, or not with
    /// the right detail. Returns columns that are now too far away and must no longer be drawn.
    pub fn update(&mut self, position: Vec3) -> Vec<Column> {
        while let Some((_, results)) = &self.channels
            && let Ok(done) = results.try_recv()
        {
            self.finish(done);
        }

        let limit = self.view_distance + SLACK;
        let far = |column: &Column| distance(*column, position) > limit;
        let dropped = self.meshed.extract_if(|column, _| far(column));
        let dropped = dropped.map(|(column, _)| column).collect();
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
        self.running == 0 && self.ready.is_empty() && !self.held_back
    }

    /// Waits until another job is done, if one is running.
    pub fn wait(&mut self) {
        if self.running > 0
            && let Some((_, results)) = &self.channels
        {
            let done = results.recv().expect("the terrain threads have stopped");
            self.finish(done);
        }
    }

    fn finish(&mut self, mesh: ColumnMesh) {
        self.running -= 1;
        // It may be too far away by now.
        if let Some(meshed) = self.meshed.get_mut(&mesh.column) {
            meshed.detail = mesh.detail;
            meshed.running = false;
            self.ready.push_back(mesh);
        }
    }

    fn hand_out_jobs(&mut self, position: Vec3) {
        let limit = self.threads.len() * JOBS_PER_THREAD;
        let waiting: usize = self.ready.iter().map(ColumnMesh::size).sum();
        self.held_back = false;
        for column in columns_in_view(position, self.view_distance) {
            // One at a time for each column, so that the newest mesh is the last to come.
            let meshed = self.meshed.get(&column);
            if meshed.is_some_and(|meshed| meshed.running) {
                continue;
            }
            let now = meshed.map(|meshed| meshed.detail);
            let detail = detail(distance(column, position), now);
            if meshed.is_some_and(|meshed| meshed.detail == detail && !meshed.outdated) {
                continue;
            }
            let around = around(column);
            let chunks = around.map(|column| self.columns.get(&column).cloned());
            let complete = (around.iter().zip(&chunks))
                .all(|(column, chunks)| chunks.is_some() || !in_world(*column));
            if complete {
                // Nobody knows the size of a mesh before it is built.
                let most = waiting + (self.running + 1) * COLUMN_LIMIT;
                if self.running + self.ready.len() >= limit || most > self.waiting_limit {
                    self.held_back = true;
                    return;
                }
                let meshed = Meshed {
                    detail,
                    running: true,
                    outdated: false,
                };
                self.meshed.insert(column, meshed);
                self.start(Job {
                    column,
                    detail,
                    around: chunks,
                });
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
        let Ok(Ok(job)) = jobs.lock().map(|jobs| jobs.recv()) else {
            return;
        };
        if results.send(build_mesh(looks, &job)).is_err() {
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

fn build_mesh(looks: &Looks, job: &Job) -> ColumnMesh {
    let &Job { column, detail, .. } = job;
    let mut pieces = Vec::new();
    for y in 0..(WORLD_HEIGHT / CHUNK_SIZE) as i32 {
        let origin = IVec3::new(column.x, y, column.y) * CHUNK_SIZE as i32;
        let meshes = mesh::build(looks, origin, detail, |pos| {
            block(column, &job.around, origin + pos)
        });
        pieces.extend(meshes.into_iter().map(|mesh| (origin, mesh)));
    }
    ColumnMesh {
        column,
        detail,
        pieces,
    }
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

/// The places of all blocks that a straight line passes through, in order.
fn blocks_between(from: Vec3, to: Vec3) -> impl Iterator<Item = IVec3> {
    let along = to - from;
    let step = along.signum().as_ivec3();
    // The part of the way until the line enters the next block along each axis.
    let ahead = from.floor() + Vec3::select(along.cmpgt(Vec3::ZERO), Vec3::ONE, Vec3::ZERO);
    let next = |axis: usize, way: f32| {
        if along[axis] == 0.0 {
            f32::INFINITY
        } else {
            way
        }
    };
    let mut enters = [0, 1, 2].map(|axis| next(axis, (ahead[axis] - from[axis]) / along[axis]));
    let mut pos = Some(from.floor().as_ivec3());
    std::iter::from_fn(move || {
        let now = pos?;
        let axis = (0..3).min_by(|&a, &b| enters[a].total_cmp(&enters[b]))?;
        pos = (enters[axis] < 1.0).then(|| now + IVec3::AXES[axis] * step[axis]);
        enters[axis] += 1.0 / along[axis].abs();
        Some(now)
    })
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
    use std::collections::HashSet;

    use game_core::position::LocalPos;

    use super::*;
    use crate::mesh::{BlockLook, Chance, Shape};

    const VIEW: f32 = 1.5 * CHUNK;

    fn terrain() -> Terrain {
        let look = BlockLook {
            shape: Shape::Cube,
            rounding: 0.1,
            lumps: 0,
            tufts: 0.0,
            flowers: Chance::default(),
            autumn: Chance::default(),
        };
        Terrain::new(Looks(vec![look]), VIEW)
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
    fn build(
        terrain: &mut Terrain,
        position: Vec3,
    ) -> (HashMap<Column, ColumnMesh>, HashSet<Column>) {
        let mut meshes = HashMap::new();
        let mut dropped = HashSet::new();
        loop {
            dropped.extend(terrain.update(position));
            for mesh in std::iter::from_fn(|| terrain.next_mesh()) {
                assert_eq!(mesh.pieces.len(), 1);
                let earlier = meshes.insert(mesh.column, mesh);
                assert!(earlier.is_none(), "built twice");
            }
            if terrain.is_complete() {
                return (meshes, dropped);
            }
            terrain.wait();
        }
    }

    fn columns(meshes: &HashMap<Column, ColumnMesh>) -> HashSet<Column> {
        meshes.keys().copied().collect()
    }

    fn in_view(position: Vec3) -> HashSet<Column> {
        columns_in_view(position, VIEW).into_iter().collect()
    }

    #[test]
    fn a_line_passes_every_block_on_its_way() {
        let start = Vec3::new(10.3, 40.6, 20.8);
        for step in 0..200 {
            let turn = glam::Quat::from_euler(glam::EulerRot::XYZ, step as f32, step as f32, 0.0);
            let end = start + turn * Vec3::X * (0.2 * step as f32);

            let blocks: Vec<_> = blocks_between(start, end).collect();

            assert_eq!(blocks[0], start.floor().as_ivec3());
            assert_eq!(*blocks.last().unwrap(), end.floor().as_ivec3());
            for pair in blocks.windows(2) {
                assert_eq!((pair[1] - pair[0]).abs().element_sum(), 1, "{pair:?}");
            }
            let middle = start.midpoint(end).floor().as_ivec3();
            assert!(blocks.contains(&middle));
        }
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

        let (meshes, dropped) = build(&mut terrain, start);
        let near = columns(&meshes);
        assert_eq!(near, in_view(start));
        assert!(dropped.is_empty());

        // Moving back and forth a little builds nothing again.
        let beside = start + Vec3::X * 0.9 * DETAIL_SLACK;
        insert_around(&mut terrain, beside);
        let (meshes, dropped) = build(&mut terrain, beside);
        assert!(columns(&meshes).is_disjoint(&near) && dropped.is_empty());
        let (meshes, dropped) = build(&mut terrain, start);
        assert!(meshes.is_empty() && dropped.is_empty());

        let far = start + Vec3::X * 500.0;
        insert_around(&mut terrain, far);
        let (meshes, dropped) = build(&mut terrain, far);
        assert_eq!(columns(&meshes), in_view(far));
        assert!(dropped.is_superset(&near));

        // The blocks were kept, so the meshes can come back.
        let (meshes, _) = build(&mut terrain, start);
        assert!(columns(&meshes).is_superset(&near));
    }

    #[test]
    fn detail_follows_the_player_and_does_not_flicker() {
        assert_eq!(detail(0.0, None), MAX_DETAIL);
        assert_eq!(detail(VIEW_DISTANCE, None), 0);
        for limit in DETAIL_DISTANCES {
            let (near, far) = (detail(limit - 1.0, None), detail(limit + 1.0, None));
            assert_eq!(near, far + 1);
            // A step across the limit changes nothing, and a longer walk does.
            assert_eq!(detail(limit + 1.0, Some(near)), near);
            assert_eq!(detail(limit - 1.0, Some(far)), far);
            assert_eq!(detail(limit + DETAIL_SLACK, Some(near)), far);
            assert_eq!(detail(limit - DETAIL_SLACK - 1.0, Some(far)), near);
        }

        let mut terrain = terrain();
        let start = Vec3::new(1000.0, 50.0, 1000.0);
        insert_around(&mut terrain, start);
        build(&mut terrain, start);
        let there = start + Vec3::X * CHUNK;
        insert_around(&mut terrain, there);
        // Everything that came closer or fell behind is built again, once.
        let (meshes, dropped) = build(&mut terrain, there);
        assert!(dropped.is_empty());
        let details: HashSet<_> = meshes.values().map(|mesh| mesh.detail).collect();
        assert_eq!(details, HashSet::from([1, 2]));
        assert!(build(&mut terrain, there).0.is_empty());
    }

    #[test]
    fn meshes_do_not_depend_on_what_was_loaded_first() {
        let position = Vec3::new(1000.0, 50.0, 1000.0);
        let mut at_once = terrain();
        insert_around(&mut at_once, position);
        let (at_once, _) = build(&mut at_once, position);

        let mut slowly = terrain();
        let mut meshes = HashMap::new();
        for column in columns_in_view(position, VIEW + 1.5 * CHUNK)
            .into_iter()
            .rev()
        {
            slowly.insert(column, chunks(column));
            meshes.extend(build(&mut slowly, position).0);
        }

        assert_eq!(columns(&meshes), columns(&at_once));
        for (column, mesh) in at_once {
            assert_eq!(mesh.detail, meshes[&column].detail);
            assert_eq!(mesh.pieces, meshes[&column].pieces);
        }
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
        assert!(!meshes.is_empty() && !meshes.contains_key(&center));

        terrain.insert(missing, chunks(missing));
        assert!(terrain.has_land_around(position));
        let (meshes, _) = build(&mut terrain, position);
        assert!(meshes.contains_key(&center));
    }

    #[test]
    fn a_changed_block_is_built_again_wherever_it_shows() {
        let mut terrain = terrain();
        let position = Vec3::new(1000.0, 50.0, 1000.0);
        insert_around(&mut terrain, position);
        let (before, _) = build(&mut terrain, position);

        // In the middle of a column, and at a corner of it.
        let column = IVec2::new(31, 31);
        for (x, z, changed) in [(15, 15, 1), (0, 0, 4)] {
            let start = column * CHUNK_SIZE as i32;
            let pos = BlockPos::new(start.x + x, 50, start.y + z).unwrap();
            terrain.set_block(pos, 1);
            assert_eq!(terrain.block(pos), Some(1));
            let (meshes, dropped) = build(&mut terrain, position);
            assert!(dropped.is_empty());
            assert_eq!(meshes.len(), changed);
            assert_ne!(meshes[&column].pieces, before[&column].pieces);
        }
        assert!(build(&mut terrain, position).0.is_empty());

        let missing = BlockPos::new(5, 5, 5).unwrap();
        terrain.set_block(missing, 1);
        assert_eq!(terrain.block(missing), None);
    }

    #[test]
    fn a_change_during_a_build_is_built_after_it() {
        let mut terrain = terrain();
        let position = Vec3::new(1000.0, 50.0, 1000.0);
        insert_around(&mut terrain, position);
        terrain.update(position);
        let column = IVec2::new(31, 31);
        assert!(terrain.meshed[&column].running);
        let pos = BlockPos::new(31 * 32 + 15, 40, 31 * 32 + 15).unwrap();
        terrain.set_block(pos, 1);

        let mut newest = None;
        while !terrain.is_complete() {
            terrain.wait();
            terrain.update(position);
            let meshes = std::iter::from_fn(|| terrain.next_mesh());
            newest = meshes
                .filter(|mesh| mesh.column == column)
                .last()
                .or(newest);
        }

        let mut changed = self::terrain();
        insert_around(&mut changed, position);
        changed.set_block(pos, 1);
        let (meshes, _) = build(&mut changed, position);
        assert_eq!(newest.unwrap().pieces, meshes[&column].pieces);
    }

    #[test]
    fn a_column_that_comes_back_different_is_built_again() {
        let mut terrain = terrain();
        let position = Vec3::new(1000.0, 50.0, 1000.0);
        insert_around(&mut terrain, position);
        build(&mut terrain, position);

        let column = IVec2::new(31, 31);
        terrain.remove(column);
        let mut chunks = chunks(column);
        chunks[1].set(LocalPos::new(15, 15, 15).unwrap(), 1);
        terrain.insert(column, chunks);

        assert!(build(&mut terrain, position).0.contains_key(&column));
    }

    #[test]
    fn builds_the_corner_of_the_world_and_nothing_outside() {
        let mut terrain = terrain();
        insert_around(&mut terrain, Vec3::ZERO);

        let (meshes, _) = build(&mut terrain, Vec3::ZERO);
        assert_eq!(columns(&meshes), in_view(Vec3::ZERO));
        assert!(meshes.contains_key(&IVec2::ZERO));
        assert!(terrain.has_land_around(Vec3::ZERO));

        let (meshes, _) = build(&mut terrain, Vec3::splat(-1000.0));
        assert!(meshes.is_empty());
    }

    #[test]
    fn meshes_that_wait_have_a_limit() {
        let mut terrain = terrain();
        let position = Vec3::new(1000.0, 50.0, 1000.0);
        insert_around(&mut terrain, position);
        // One job at a time, until the meshes that are not taken have a few bytes.
        terrain.waiting_limit = COLUMN_LIMIT + 3000;
        for _ in 0..100 {
            terrain.update(position);
            assert!(terrain.running <= 1);
            terrain.wait();
        }

        let waiting: usize = terrain.ready.iter().map(ColumnMesh::size).sum();
        assert!(waiting > 3000 && waiting < 10_000, "{waiting}");
        assert!(!terrain.is_complete());
        // The others follow once these are taken.
        let (meshes, _) = build(&mut terrain, position);
        assert_eq!(columns(&meshes), in_view(position));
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
