//! The blocks around the player, and which of them to draw. Meshes are built on background
//! threads.
//!
//! The world comes in columns: all chunks above each other.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use game_core::block::BlockState;
use game_core::catalog::{AIR, MAX_LIGHT};
use game_core::chunk::Chunk;
use game_core::position::{BlockPos, ChunkPos, LocalPos};
use game_core::slope::{self, Role, Slope};
use game_core::{CHUNK_SIZE, WORLD_HEIGHT};
use glam::{IVec2, IVec3, Vec3, Vec3Swizzles};

use crate::glow::{self, Brick, Passing, Source};
use crate::mesh::{self, CHUNK_LIMIT, Looks, MAX_DETAIL, Mesh, REACH, Shape, places};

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
/// How many chunks to build at the same time after a change.
const PATCH_THREADS: usize = 4;

/// Most bytes that the mesh of a column can have.
const COLUMN_LIMIT: usize = CHUNK_LIMIT * (WORLD_HEIGHT / CHUNK_SIZE) as usize;
/// Most bytes for all meshes that are being built or wait to be taken.
const WAITING_LIMIT: usize = 8 * COLUMN_LIMIT;

/// A column of the world, counted in chunks along x and z.
pub type Column = IVec2;
/// From the bottom up.
type Chunks = Arc<Vec<Chunk>>;

/// The column of the chunk with this lowest corner.
fn column_of(origin: IVec3) -> Column {
    origin.xz() >> CHUNK_SIZE.ilog2()
}

/// The lowest corners of all chunks with a block that is up to `far` blocks away from `place`
/// along each axis. None are above or below the world.
fn chunks_near(place: IVec3, far: i32) -> impl Iterator<Item = IVec3> {
    let bits = CHUNK_SIZE.ilog2();
    let [low, high] = [place - far, place + far].map(|end| end >> bits);
    let top = (WORLD_HEIGHT / CHUNK_SIZE) as i32 - 1;
    let [low, high] = [low.with_y(low.y.max(0)), high.with_y(high.y.min(top))];
    places(low, high).map(move |chunk| chunk << bits)
}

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

/// What to draw for some chunks after blocks in them or next to them changed. They have to
/// change together, or there would be holes between them for a moment.
pub type Patch = Vec<ChunkMesh>;

/// What is new to draw for one chunk. The rest stays as it is.
pub struct ChunkMesh {
    /// The lowest corner in blocks.
    pub origin: IVec3,
    pub pieces: Option<Vec<Mesh>>,
    pub glow: Option<Vec<Brick>>,
}

impl ChunkMesh {
    pub fn column(&self) -> Column {
        column_of(self.origin)
    }
}

/// What to draw for one column.
pub struct ColumnMesh {
    pub column: Column,
    pub detail: u8,
    /// Pieces of limited size, with the position of the lowest corner of their chunk in
    /// blocks. A chunk can have any number of them.
    pub pieces: Vec<(IVec3, Mesh)>,
    /// The light of blocks in the column. Where there is no cube, it is dark.
    pub glow: Vec<Brick>,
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
    around: Around,
    sources: Vec<Source>,
}

/// The chunks of the 3 x 3 columns around and including one, or `None` outside the world.
type Around = [Option<Chunks>; 9];

/// What to build again for a chunk.
#[derive(Clone, Copy, Default)]
struct Change {
    mesh: bool,
    glow: bool,
}

/// A chunk to build again.
struct PatchJob {
    origin: IVec3,
    change: Change,
    detail: u8,
    around: Around,
    sources: Vec<Source>,
}

/// A column whose mesh is built or being built.
#[derive(Clone, Copy, Default)]
struct Meshed {
    /// The level of detail of the newest mesh that was built.
    built: Option<u8>,
    running: bool,
    /// The blocks are not those of the newest mesh, or of the one being built.
    outdated: bool,
}

/// Keeps the blocks and builds the meshes around the camera, nearest first.
pub struct Terrain {
    looks: Arc<Looks>,
    view_distance: f32,
    /// Everything that was inserted and not removed.
    columns: HashMap<Column, Chunks>,
    /// For the same columns, a number that is higher after each change.
    changes: HashMap<Column, u64>,
    last_change: u64,
    /// What shines, for the same columns. Those where nothing does are left out.
    sources: HashMap<Column, Vec<Source>>,
    meshed: HashMap<Column, Meshed>,
    /// Meshes that are built but not taken yet.
    ready: VecDeque<ColumnMesh>,
    /// Jobs handed out that have not come back.
    running: usize,
    /// The chunks that show changed blocks or their light, by their lowest corner, and are not
    /// being built yet.
    changed: HashMap<IVec3, Change>,
    /// The columns of the patch that is being built. Only one at a time, so that patches come in
    /// order.
    patching: HashSet<Column>,
    patches: VecDeque<Patch>,
    /// Whether some jobs were held back because there are enough for now.
    held_back: bool,
    /// Most jobs handed out and meshes not taken yet.
    job_limit: usize,
    waiting_limit: usize,
    threads: Vec<JoinHandle<()>>,
    /// Only `None` while dropping.
    channels: Option<Channels>,
}

struct Channels {
    jobs: Sender<Job>,
    results: Receiver<ColumnMesh>,
    /// To a thread of their own, so that a change never waits for columns.
    patch_jobs: Sender<Vec<PatchJob>>,
    patches: Receiver<Patch>,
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
        let mut threads: Vec<_> = (0..(cores / 2).max(1))
            .map(|_| {
                let (looks, jobs, done) = (looks.clone(), job_queue.clone(), done.clone());
                std::thread::spawn(move || work(&looks, &jobs, &done))
            })
            .collect();
        let job_limit = threads.len() * JOBS_PER_THREAD;
        let (patch_jobs, patch_queue) = channel();
        let (patch_done, patches) = channel();
        let patch_looks = looks.clone();
        threads.push(std::thread::spawn(move || {
            build_patches(&patch_looks, &patch_queue, &patch_done);
        }));
        Self {
            looks,
            view_distance,
            columns: HashMap::new(),
            changes: HashMap::new(),
            last_change: 0,
            sources: HashMap::new(),
            meshed: HashMap::new(),
            ready: VecDeque::new(),
            running: 0,
            changed: HashMap::new(),
            patching: HashSet::new(),
            patches: VecDeque::new(),
            held_back: false,
            job_limit,
            waiting_limit: WAITING_LIMIT,
            threads,
            channels: Some(Channels {
                jobs,
                results,
                patch_jobs,
                patches,
            }),
        }
    }

    /// Adds the chunks of a column, from the bottom up.
    pub fn insert(&mut self, column: Column, chunks: Vec<Chunk>) {
        let sources = find_sources(&self.looks, column, &chunks);
        if sources.is_empty() {
            self.sources.remove(&column);
        } else {
            self.sources.insert(column, sources);
        }
        self.count_change(column);
        let chunks = Arc::new(chunks);
        let earlier = self.columns.insert(column, chunks.clone());
        // Meshes can be left from before the column was removed, and its blocks may have changed
        // since.
        if earlier.is_none_or(|earlier| earlier != chunks) {
            for column in around(column) {
                if let Some(meshed) = self.meshed.get_mut(&column) {
                    meshed.outdated = true;
                }
            }
        }
    }

    /// Changes a block. Does nothing if its column is not here.
    pub fn set_block(&mut self, pos: BlockPos, block: u16) {
        let chunk = pos.chunk();
        let column = IVec2::new(chunk.x() as i32, chunk.z() as i32);
        let Some(chunks) = self.columns.get(&column) else {
            return;
        };
        let place = IVec3::new(pos.x() as i32, pos.y() as i32, pos.z() as i32);
        let earlier = chunks[chunk.y() as usize].get(pos.local());
        let hung = self.hanging_around(place);
        // Meshes being built keep the blocks they started with.
        let chunks = self.columns.get_mut(&column).expect("it was here before");
        Arc::make_mut(chunks)[chunk.y() as usize].set(pos.local(), block);
        self.count_change(column);
        self.outdate_around(place);
        // Light goes through the place of a block that hangs.
        for place in hung.symmetric_difference(&self.hanging_around(place)) {
            self.outdate_glow(*place, true);
        }

        let looks = self.looks.clone();
        let changes_light = passing(&looks, earlier) != passing(&looks, block);
        if looks.light(earlier) == looks.light(block) && !changes_light {
            return;
        }
        // What shone before counts, and what shines now.
        self.outdate_glow(place, changes_light);
        let sources = self.sources.entry(column).or_default();
        sources.retain(|(there, _)| *there != place);
        if looks.light(block) > 0 {
            sources.push((place, looks.light(block)));
        }
        if sources.is_empty() {
            self.sources.remove(&column);
        }
        self.outdate_glow(place, changes_light);
    }

    /// The blocks that [hang](Self::is_hanging) where a change at `place` can have a say in it.
    fn hanging_around(&self, place: IVec3) -> HashSet<IVec3> {
        places(place - slope::REACH, place + slope::REACH)
            .filter(|place| self.is_hanging(*place))
            .collect()
    }

    /// Whether the place of a block looks empty, because only what hangs from the one above is
    /// left of it.
    pub(crate) fn is_hanging(&self, place: IVec3) -> bool {
        is_hanging(&self.looks, place, |pos| {
            BlockPos::new(pos.x, pos.y, pos.z).and_then(|pos| self.block(pos))
        })
    }

    /// Has the light of all chunks worked out again that a change at `place` can reach.
    /// `changes_way` is whether the block there now lets more or less light through.
    fn outdate_glow(&mut self, place: IVec3, changes_way: bool) {
        let near = self.sources_around(column_of(place));
        // The border of a chunk is part of its light.
        for origin in chunks_near(place, i32::from(MAX_LIGHT) + 2) {
            if near.iter().any(|source| {
                (changes_way || source.0 == place) && glow::reaches_through(*source, place, origin)
            }) {
                self.outdate(origin, |change| change.glow = true);
            }
        }
    }

    /// Everything that shines in the 3 x 3 columns around and including one, and so all that can
    /// be seen in it.
    fn sources_around(&self, column: Column) -> Vec<Source> {
        let sources = around(column).map(|column| self.sources.get(&column));
        sources.into_iter().flatten().flatten().copied().collect()
    }

    /// Has a chunk built again. `mark` says what of it.
    fn outdate(&mut self, origin: IVec3, mark: impl Fn(&mut Change)) {
        let Some(meshed) = self.meshed.get_mut(&column_of(origin)) else {
            return;
        };
        // The mesh being built comes too late, and is built again.
        meshed.outdated |= meshed.running;
        if meshed.built.is_some() {
            mark(self.changed.entry(origin).or_default());
        }
    }

    /// Has all chunks built again that show a change at `place`.
    fn outdate_around(&mut self, place: IVec3) {
        for origin in chunks_near(place, REACH) {
            if self.shows_change(origin, place) {
                self.outdate(origin, |change| change.mesh = true);
            }
        }
    }

    /// Whether a change at `place` can be seen in the mesh of a chunk not far away. Leaves and
    /// doors in it look [`REACH`] far. All other blocks look only at those next to them, corners
    /// too, and at the slopes there. They also look at slopes two blocks above them, because those
    /// can hang down to the edges of the block in between. The shape of a slope changes with
    /// the blocks up to [`slope::REACH`] around it.
    fn shows_change(&self, origin: IVec3, place: IVec3) -> bool {
        let last = origin + CHUNK_SIZE as i32 - 1;
        let [first_seen, last_seen] = [origin - 1, last + 1 + IVec3::Y];
        // Also where a slope was until now.
        if place.clamp(first_seen, last_seen) == place {
            return true;
        }
        let low = (place - REACH).max(first_seen);
        let high = (place + REACH).min(last_seen);
        places(low, high).any(|pos| {
            let block = BlockPos::new(pos.x, pos.y, pos.z).and_then(|pos| self.block(pos));
            block.is_some_and(|block| match self.looks.shape(block) {
                Some(Shape::Clump | Shape::Door) => pos.clamp(origin, last) == pos,
                _ => {
                    let away = (pos - place).abs().max_element();
                    self.looks.role(block).is_slope() && away <= slope::REACH
                }
            })
        })
    }

    /// Forgets the blocks of a column. Its mesh stays until it is too far away.
    pub fn remove(&mut self, column: Column) {
        self.columns.remove(&column);
        self.changes.remove(&column);
        self.sources.remove(&column);
    }

    /// How many columns there are.
    pub fn columns(&self) -> usize {
        self.columns.len()
    }

    /// The block at a position, or `None` if its column is not here.
    pub fn block(&self, pos: BlockPos) -> Option<u16> {
        let chunk = pos.chunk();
        let chunks = (self.columns).get(&IVec2::new(chunk.x() as i32, chunk.z() as i32))?;
        Some(chunks.get(chunk.y() as usize)?.get(pos.local()))
    }

    fn count_change(&mut self, column: Column) {
        self.last_change += 1;
        self.changes.insert(column, self.last_change);
    }

    /// A number that is another one after each change in a column, or `None` if it is not here.
    pub fn last_change(&self, column: Column) -> Option<u64> {
        self.changes.get(&column).copied()
    }

    /// All blocks above each other at `x` and `z`, from the highest down, and how high each is. None
    /// if their column is not here.
    pub fn blocks_below_sky(&self, place: IVec2) -> impl Iterator<Item = (i32, u16)> {
        let size = CHUNK_SIZE as i32;
        let chunks = self.columns.get(&place.div_euclid(IVec2::splat(size)));
        let [x, z] = [place.x, place.y].map(|at| at.rem_euclid(size));
        chunks.into_iter().flat_map(move |chunks| {
            (0..chunks.len() as i32 * size).rev().map(move |y| {
                let pos = LocalPos::new(x, y % size, z).expect("it is in the chunk");
                (y, chunks[(y / size) as usize].get(pos))
            })
        })
    }

    /// `None` for air.
    pub(crate) fn shape(&self, block: u16) -> Option<Shape> {
        self.looks.shape(block)
    }

    /// What is cut off the block at a position.
    pub(crate) fn slope(&self, pos: BlockPos) -> Slope {
        let slope = Slope::at(pos, |pos| {
            (self.block(pos)).map_or(Role::Solid, |block| self.looks.role(block))
        });
        slope.unwrap_or(Slope::WHOLE)
    }

    /// Whether no block hides `to` from `from`. Glass and plants hide nothing, and neither does
    /// land that is not here.
    pub fn can_see(&self, from: Vec3, to: Vec3) -> bool {
        !blocks_between(from, to).any(|pos| {
            let block = BlockPos::new(pos.x, pos.y, pos.z).and_then(|pos| self.block(pos));
            let is_open = block.is_some_and(|block| BlockState::of(block).open);
            let shape = block.and_then(|block| self.looks.shape(block));
            matches!(shape, Some(Shape::Cube | Shape::Clump)) && !self.is_hanging(pos)
                || shape == Some(Shape::Door) && !is_open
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
    pub(crate) fn update(&mut self, position: Vec3) -> Vec<Column> {
        while let Some(channels) = &self.channels
            && let Ok(done) = channels.results.try_recv()
        {
            self.finish(done);
        }
        while let Some(channels) = &self.channels
            && let Ok(patch) = channels.patches.try_recv()
        {
            self.finish_patch(patch);
        }

        let limit = self.view_distance + SLACK;
        let far = |column: &Column| distance(*column, position) > limit;
        let dropped = self.meshed.extract_if(|column, _| far(column));
        let dropped = dropped.map(|(column, _)| column).collect();
        self.ready.retain(|mesh| !far(&mesh.column));

        self.start_patch();
        self.hand_out_jobs(position);
        dropped
    }

    /// Takes the next change of what is drawn. Take all of them before each frame, and before
    /// [`next_mesh`](Self::next_mesh). They also count for columns that were taken but are not
    /// drawn yet.
    pub(crate) fn next_patch(&mut self) -> Option<Patch> {
        self.patches.pop_front()
    }

    /// Takes the next column to draw. It replaces an earlier one at the same place.
    pub(crate) fn next_mesh(&mut self) -> Option<ColumnMesh> {
        self.ready.pop_front()
    }

    /// Whether everything in view that could be built at the last update is built and taken.
    pub fn is_complete(&self) -> bool {
        self.running == 0
            && self.ready.is_empty()
            && !self.held_back
            && self.changed.is_empty()
            && self.patching.is_empty()
            && self.patches.is_empty()
    }

    /// Waits until another job is done, if one is running.
    pub fn wait(&mut self) {
        let Some(channels) = &self.channels else {
            return;
        };
        if !self.patching.is_empty() {
            let patch = channels.patches.recv();
            self.finish_patch(patch.expect("the terrain threads have stopped"));
        } else if self.running > 0 {
            let done = channels.results.recv();
            self.finish(done.expect("the terrain threads have stopped"));
        }
    }

    fn finish(&mut self, mesh: ColumnMesh) {
        self.running -= 1;
        // It may be too far away by now.
        if let Some(meshed) = self.meshed.get_mut(&mesh.column) {
            meshed.running = false;
            // Drawing it would bring back a block that is gone. It is built again instead.
            if !meshed.outdated {
                meshed.built = Some(mesh.detail);
                self.ready.push_back(mesh);
            }
        }
    }

    fn finish_patch(&mut self, mut patch: Patch) {
        self.patching.clear();
        // The camera may be far away by now.
        patch.retain(|chunk| self.meshed.contains_key(&chunk.column()));
        for chunk in &patch {
            // What is drawn before a column that waits here must change too.
            for waiting in (self.ready.iter_mut()).filter(|mesh| mesh.column == chunk.column()) {
                if let Some(pieces) = &chunk.pieces {
                    waiting.pieces.retain(|(origin, _)| *origin != chunk.origin);
                    let pieces = pieces.iter().map(|mesh| (chunk.origin, mesh.clone()));
                    waiting.pieces.extend(pieces);
                }
                if let Some(glow) = &chunk.glow {
                    glow::replace_chunk(&mut waiting.glow, chunk.origin, glow);
                }
            }
        }
        self.patches.push_back(patch);
    }

    /// Builds all chunks again that changed, unless a patch is still being built. Then the next
    /// one has them.
    fn start_patch(&mut self) {
        if !self.patching.is_empty() || self.changed.is_empty() {
            return;
        }
        let mut jobs = Vec::new();
        for (origin, change) in std::mem::take(&mut self.changed) {
            let column = column_of(origin);
            // Without a mesh, or without all land around it, the column is built later as a
            // whole.
            let Some(meshed) = self.meshed.get_mut(&column) else {
                continue;
            };
            let Some(detail) = meshed.built else {
                continue;
            };
            let Some(around) = neighborhood(&self.columns, column) else {
                meshed.outdated = true;
                continue;
            };
            self.patching.insert(column);
            jobs.push(PatchJob {
                origin,
                change,
                detail,
                around,
                sources: self.sources_around(column),
            });
        }
        if let (false, Some(channels)) = (jobs.is_empty(), &self.channels) {
            let sent = channels.patch_jobs.send(jobs);
            sent.expect("the terrain threads have stopped");
        }
    }

    fn hand_out_jobs(&mut self, position: Vec3) {
        let waiting: usize = self.ready.iter().map(ColumnMesh::size).sum();
        self.held_back = false;
        let changed = self.changed.keys().map(|origin| column_of(*origin));
        let changing = changed.chain(self.patching.iter().copied());
        let changing: HashSet<_> = changing.flat_map(around).collect();
        for column in columns_in_view(position, self.view_distance) {
            // One at a time for each column, so that the newest mesh is the last to come.
            let meshed = self.meshed.get(&column);
            if meshed.is_some_and(|meshed| meshed.running) {
                continue;
            }
            let built = meshed.and_then(|meshed| meshed.built);
            let detail = detail(distance(column, position), built);
            if built == Some(detail) && !meshed.is_some_and(|meshed| meshed.outdated) {
                continue;
            }
            // It would show a change before what is next to it does, with a hole between them.
            if changing.contains(&column) {
                self.held_back = true;
                continue;
            }
            if let Some(around) = neighborhood(&self.columns, column) {
                // Nobody knows the size of a mesh before it is built.
                let most = waiting + (self.running + 1) * COLUMN_LIMIT;
                if self.running + self.ready.len() >= self.job_limit || most > self.waiting_limit {
                    self.held_back = true;
                    return;
                }
                let meshed = Meshed {
                    built,
                    running: true,
                    outdated: false,
                };
                self.meshed.insert(column, meshed);
                self.start(Job {
                    column,
                    detail,
                    around,
                    sources: self.sources_around(column),
                });
            }
        }
    }

    fn start(&mut self, job: Job) {
        if let Some(channels) = &self.channels {
            let sent = channels.jobs.send(job);
            sent.expect("the terrain threads have stopped");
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

/// Builds the changed chunks until the other side is gone.
fn build_patches(looks: &Looks, jobs: &Receiver<Vec<PatchJob>>, patches: &Sender<Patch>) {
    let build = |job: &PatchJob| ChunkMesh {
        origin: job.origin,
        pieces: (job.change.mesh).then(|| build_chunk(looks, job.origin, job.detail, &job.around)),
        glow: (job.change.glow).then(|| build_glow(looks, job.origin, &job.around, &job.sources)),
    };
    for jobs in jobs {
        // Next to a corner, up to 8 chunks change at once.
        let part = jobs.len().div_ceil(PATCH_THREADS);
        let patch = std::thread::scope(|scope| {
            let threads: Vec<_> = (jobs.chunks(part))
                .map(|jobs| scope.spawn(move || jobs.iter().map(build).collect::<Vec<_>>()))
                .collect();
            let parts = threads.into_iter().map(|thread| thread.join());
            parts.collect::<Result<Vec<_>, _>>()
        });
        // A panic was already printed.
        let Ok(patch) = patch else { return };
        if patches.send(patch.into_iter().flatten().collect()).is_err() {
            return;
        }
    }
}

/// The chunks around a column, or `None` while some are not here.
fn neighborhood(columns: &HashMap<Column, Chunks>, column: Column) -> Option<Around> {
    let places = around(column);
    let chunks = places.map(|column| columns.get(&column).cloned());
    let is_complete =
        (places.iter().zip(&chunks)).all(|(column, chunks)| chunks.is_some() || !in_world(*column));
    is_complete.then_some(chunks)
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
    let mut glow = Vec::new();
    for y in 0..(WORLD_HEIGHT / CHUNK_SIZE) as i32 {
        let origin = IVec3::new(column.x, y, column.y) * CHUNK_SIZE as i32;
        let meshes = build_chunk(looks, origin, detail, &job.around);
        pieces.extend(meshes.into_iter().map(|mesh| (origin, mesh)));
        glow.extend(build_glow(looks, origin, &job.around, &job.sources));
    }
    ColumnMesh {
        column,
        detail,
        pieces,
        glow,
    }
}

/// The light in a chunk. `sources` has at least all that can reach it.
fn build_glow(looks: &Looks, origin: IVec3, around: &Around, sources: &[Source]) -> Vec<Brick> {
    let column = column_of(origin);
    let block_at = |pos| block(column, around, pos);
    glow::light_chunk(origin, sources, |pos| {
        let Some(block) = block_at(pos) else {
            return Passing::Never;
        };
        // Asked very often, so the quick question comes first.
        if looks.role(block).is_slope() && is_hanging(looks, pos, block_at) {
            Passing::Free
        } else {
            passing(looks, block)
        }
    })
}

fn is_hanging(looks: &Looks, place: IVec3, block_at: impl Fn(IVec3) -> Option<u16>) -> bool {
    Slope::is_hanging(|there| {
        block_at(place + IVec3::from(there)).map_or(Role::Solid, |block| looks.role(block))
    })
}

/// How light gets through a block.
fn passing(looks: &Looks, block: u16) -> Passing {
    let is_open = BlockState::of(block).open;
    (looks.shape(block)).map_or(Passing::Free, |shape| Passing::through(shape, is_open))
}

/// All blocks of a column that shine.
fn find_sources(looks: &Looks, column: Column, chunks: &[Chunk]) -> Vec<Source> {
    let size = CHUNK_SIZE as i32;
    let mut sources = Vec::new();
    for (y, chunk) in (0..).zip(chunks) {
        if !chunk.may_have(|block| looks.light(block) > 0) {
            continue;
        }
        let origin = IVec3::new(column.x, y, column.y) * size;
        for index in 0..size.pow(3) {
            let at = IVec3::new(index % size, index / size % size, index / size.pow(2));
            let block = LocalPos::new(at.x, at.y, at.z).map_or(AIR, |at| chunk.get(at));
            if looks.light(block) > 0 {
                sources.push((origin + at, looks.light(block)));
            }
        }
    }
    sources
}

fn build_chunk(looks: &Looks, origin: IVec3, detail: u8, around: &Around) -> Vec<Mesh> {
    let column = column_of(origin);
    mesh::build(looks, origin, detail, |pos| {
        block(column, around, origin + pos)
    })
}

/// The block at a position in the world, in one of the 3 x 3 columns around `column`.
/// `None` outside the world, except above it, where there is air.
fn block(column: Column, around: &Around, pos: IVec3) -> Option<u16> {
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
pub mod tests {
    use std::collections::HashSet;

    use game_core::block::Facing;

    use super::*;
    use crate::mesh::{BlockLook, Chance, Shape};

    const VIEW: f32 = 1.5 * CHUNK;

    fn terrain() -> Terrain {
        let look = BlockLook {
            shape: Shape::Cube,
            is_wood: false,
            rounding: 0.1,
            lumps: 0,
            tufts: 0.0,
            flowers: Chance::default(),
            autumn: Chance::default(),
            light: 0,
            role: Role::Solid,
            inside: 0,
            is_wall: true,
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
    fn chunks_near_the_ends_of_the_world_are_in_it() {
        let near = |y| chunks_near(IVec3::new(40, y, 40), 2).collect::<Vec<_>>();
        let top = WORLD_HEIGHT as i32;
        assert_eq!(near(top - 1), [IVec3::new(32, top - 32, 32)]);
        assert_eq!(near(0), [IVec3::new(32, 0, 32)]);
        assert_eq!(near(top - 33).len(), 2);
    }

    /// What is drawn of a chunk: its pieces and its light.
    type Drawn = (Vec<Mesh>, Vec<Brick>);

    /// Builds everything and draws it as the scene does.
    fn draw(terrain: &mut Terrain, position: Vec3, drawn: &mut HashMap<IVec3, Drawn>) {
        loop {
            terrain.update(position);
            while let Some(patch) = terrain.next_patch() {
                for ChunkMesh {
                    origin,
                    pieces,
                    glow,
                } in patch
                {
                    assert!(pieces.is_some() || glow.is_some());
                    let chunk = drawn.entry(origin).or_default();
                    chunk.0 = pieces.unwrap_or(std::mem::take(&mut chunk.0));
                    chunk.1 = glow.unwrap_or(std::mem::take(&mut chunk.1));
                }
            }
            while let Some(mesh) = terrain.next_mesh() {
                drawn.retain(|origin, _| column_of(*origin) != mesh.column);
                for (origin, piece) in mesh.pieces {
                    drawn.entry(origin).or_default().0.push(piece);
                }
                for brick in mesh.glow {
                    drawn.entry(brick.chunk()).or_default().1.push(brick);
                }
            }
            if terrain.is_complete() {
                drawn.retain(|_, (pieces, glow)| !pieces.is_empty() || !glow.is_empty());
                return;
            }
            terrain.wait();
        }
    }

    #[test]
    fn a_changed_block_is_built_again_wherever_it_shows() {
        let mut terrain = terrain();
        let position = Vec3::new(1000.0, 50.0, 1000.0);
        insert_around(&mut terrain, position);
        build(&mut terrain, position);

        // In the middle of a chunk, and at a corner of it.
        for (place, changed) in [([15, 50, 15], 1), ([0, 32, 0], 8), ([0, 50, 31], 4)] {
            let [x, y, z] = place;
            let pos = BlockPos::new(31 * 32 + x, y, 31 * 32 + z).unwrap();
            terrain.set_block(pos, 1);
            assert_eq!(terrain.block(pos), Some(1));

            // All of it comes together.
            terrain.update(position);
            terrain.wait();
            assert_eq!(terrain.next_patch().unwrap().len(), changed);
            assert!(terrain.next_patch().is_none());
            assert!(build(&mut terrain, position).0.is_empty());
        }

        let missing = BlockPos::new(5, 5, 5).unwrap();
        terrain.set_block(missing, 1);
        assert_eq!(terrain.block(missing), None);
    }

    #[test]
    fn a_slope_in_the_next_chunk_is_built_again_when_its_shape_changes() {
        let mut terrain = terrain_of_many_kinds();
        let position = Vec3::splat(1000.0);
        let at = |x, y, z| BlockPos::new(31 * 32 + x, y, 31 * 32 + z).unwrap();
        // A valley starts at the first one, as soon as the one next to it goes down to the south.
        let valley = at(-1, 50, 15);
        for pos in [valley, at(0, 50, 15), at(-1, 50, 16), at(-2, 51, 16)] {
            terrain.set_block(pos, 8);
        }
        draw(&mut terrain, position, &mut HashMap::new());
        let before = terrain.slope(valley);

        terrain.set_block(at(1, 51, 14), 8);
        assert_ne!(terrain.slope(valley), before);
        terrain.update(position);
        terrain.wait();
        assert_eq!(terrain.next_patch().unwrap().len(), 2);
    }

    /// Seven walls without slopes and with rounded edges around the corner of a chunk with slopes: beside it, along its
    /// edges and at its corner, below and above it. After every single change, so that no later one can make up for a
    /// chunk that was not built again.
    #[test]
    fn walls_next_to_a_chunk_with_slopes_are_built_again_when_those_change() {
        const WALL: u16 = 2;
        let position = Vec3::splat(1000.0);
        for is_above in [false, true] {
            let corner = IVec3::new(31 * 32, 64, 31 * 32);
            let mut terrain = terrain_of_many_kinds();
            let place = |terrain: &mut Terrain, offset: IVec3, block| {
                let up = if is_above { -1 - offset.y } else { offset.y };
                let at = corner + offset.with_y(up);
                terrain.set_block(BlockPos::new(at.x, at.y, at.z).unwrap(), block);
            };
            let range = || -4..4;
            for (x, y, z) in
                range().flat_map(|x| range().flat_map(move |y| range().map(move |z| (x, y, z))))
            {
                let offset = IVec3::new(x, y, z);
                if offset.max_element() >= 0 {
                    place(&mut terrain, offset, WALL);
                }
            }
            let mut drawn = HashMap::new();
            draw(&mut terrain, position, &mut drawn);
            for step in 0..400 {
                let random = |salt| mesh::hash(IVec3::new(step, 0, 0), salt);
                let offset = (Vec3::new(random(1), random(2), random(3)) * 6.0 - 4.0).floor();
                let is_wall = offset.max_element() >= 0.0;
                let block = if random(4) < 0.4 {
                    0
                } else if is_wall {
                    WALL
                } else {
                    8
                };
                place(&mut terrain, offset.as_ivec3(), block);
                draw(&mut terrain, position, &mut drawn);
                for index in 0..8 {
                    let origin = corner - (IVec3::new(index, index >> 1, index >> 2) & 1) * 32;
                    let column = column_of(origin);
                    let around = neighborhood(&terrain.columns, column).unwrap();
                    let detail = terrain.meshed[&column].built.unwrap();
                    let expected = build_chunk(&terrain.looks, origin, detail, &around);
                    let pieces = drawn.get(&origin).map_or(&[][..], |(pieces, _)| pieces);
                    assert!(
                        pieces == expected,
                        "{origin} after change {step} at {offset}, above: {is_above}"
                    );
                }
            }
        }
    }

    /// A post on the ground beside the lowest row of a roof, at all places around the corner where
    /// 8 chunks meet, also with tiles below others. There is nothing else that has the same chunks built again.
    #[test]
    fn a_chunk_that_is_not_built_again_shows_no_change() {
        let corner = IVec3::new(31 * 32, 64, 31 * 32);
        let origins = [0, 1, 2, 3, 4, 5, 6, 7].map(|index| {
            corner - (IVec3::new(index, index >> 1, index >> 2) & 1) * CHUNK_SIZE as i32
        });
        let mut terrain = terrain_of_many_kinds();
        let set = |terrain: &mut Terrain, at: IVec3, block| {
            terrain.set_block(BlockPos::new(at.x, at.y, at.z).unwrap(), block);
        };
        let places = (-3..2).flat_map(|y| (-2..1).map(move |side| IVec3::new(side, y, side)));
        let places = places.flat_map(|place| [(place, 0..=0), (place, -1..=1)]);
        for ((place, rows), layers) in places.flat_map(|place| [(place.clone(), 1), (place, 2)]) {
            let post = corner + place;
            let steps = rows.flat_map(|z| (1..4).map(move |x| post + IVec3::new(x, x, z)));
            let tiles =
                steps.flat_map(|step| (0..layers).map(move |down| (step - IVec3::Y * down, 8)));
            let blocks: Vec<_> = tiles.chain([(post, 2), (post - IVec3::Y, 1)]).collect();
            for &(at, block) in &blocks {
                set(&mut terrain, at, block);
            }
            let build = |terrain: &Terrain| {
                origins.map(|origin| {
                    let around = neighborhood(&terrain.columns, column_of(origin)).unwrap();
                    build_chunk(&terrain.looks, origin, 2, &around)
                })
            };
            let before = build(&terrain);
            for (step, down) in (1..3).flat_map(|step| (0..layers).map(move |down| (step, down))) {
                let tile = post + IVec3::new(step, step - down, 0);
                set(&mut terrain, tile, 0);
                for ((origin, before), after) in origins.iter().zip(&before).zip(build(&terrain)) {
                    assert!(
                        *before == after || terrain.shows_change(*origin, tile),
                        "{origin} shows that {tile} is gone"
                    );
                }
                set(&mut terrain, tile, 8);
            }
            for (at, _) in blocks {
                set(&mut terrain, at, 0);
            }
        }
    }

    /// Block 7 when it is open and faces west.
    const OPEN_DOOR: u16 = 7 | 7 << 13;

    /// Air, and blocks of many kinds: 1 and 2 are cubes, 3 is leaves, 4 is glass, 5 is a cube that
    /// shines, 6 a plant that shines a little, 7 a door and 8
    /// forms slopes.
    pub fn terrain_of_many_kinds() -> Terrain {
        let look = |shape, rounding| BlockLook {
            shape,
            is_wood: false,
            rounding,
            lumps: 0,
            tufts: 0.0,
            flowers: Chance::default(),
            autumn: Chance {
                part: 0.5,
                colors: 3,
            },
            light: 0,
            role: Role::Solid,
            inside: 0,
            is_wall: true,
        };
        let shining = |shape, light| BlockLook {
            light,
            ..look(shape, 0.0)
        };
        let looks = vec![
            look(Shape::Cube, 0.0),
            look(Shape::Cube, 0.1),
            look(Shape::Cube, 0.4),
            look(Shape::Clump, 0.0),
            look(Shape::Pane, 0.03),
            shining(Shape::Cube, MAX_LIGHT),
            shining(Shape::Plant, 4),
            look(Shape::Door, 0.0),
            BlockLook {
                role: Role::Slope(0.7),
                ..look(Shape::Cube, 0.08)
            },
        ];
        let mut terrain = Terrain::new(Looks(looks), VIEW);
        for column in columns_in_view(Vec3::splat(1000.0), VIEW + 1.5 * CHUNK) {
            terrain.insert(column, vec![Chunk::default(); 4]);
        }
        terrain
    }

    /// Changes in quick succession, also of leaves and at corners, end up exactly as if the
    /// blocks had always been like that.
    #[test]
    fn changes_give_the_same_meshes_as_building_everything() {
        let position = Vec3::splat(1000.0);
        let corner = IVec3::new(31 * 32, 64, 31 * 32);
        let mut changed = terrain_of_many_kinds();
        let mut drawn = HashMap::new();
        let mut blocks = HashMap::new();
        for step in 0..150 {
            let random = |salt| mesh::hash(IVec3::new(step, 0, 0), salt);
            let offset = Vec3::new(random(1), random(2), random(3)) * 12.0 - 6.0;
            let place = corner + offset.floor().as_ivec3();
            let pos = BlockPos::new(place.x, place.y, place.z).unwrap();
            // Slopes need many blocks of their kind.
            let block = (random(4) * 12.0).min(8.0) as u16;
            changed.set_block(pos, block);
            blocks.insert(pos, block);
            // Often while the changes before are still being built.
            if step % 7 == 0 {
                draw(&mut changed, position, &mut drawn);
            } else {
                changed.update(position);
            }
            if step % 50 != 49 {
                continue;
            }

            draw(&mut changed, position, &mut drawn);
            let mut at_once = terrain_of_many_kinds();
            for (pos, block) in &blocks {
                at_once.set_block(*pos, *block);
            }
            let mut expected = HashMap::new();
            draw(&mut at_once, position, &mut expected);
            assert_eq!(drawn.len(), expected.len());
            for (origin, pieces) in &expected {
                assert!(drawn[origin] == *pieces, "{origin} after {step} changes");
            }
        }
    }

    /// The light in all chunks of a terrain that are drawn, worked out from nothing.
    pub fn light_from_nothing(terrain: &Terrain) -> HashMap<IVec3, Vec<Brick>> {
        let mut light = HashMap::new();
        for &column in terrain.meshed.keys() {
            let around = neighborhood(&terrain.columns, column).unwrap();
            let sources: Vec<_> = (self::around(column).into_iter())
                .filter_map(|column| {
                    let chunks = terrain.columns.get(&column)?;
                    Some(find_sources(&terrain.looks, column, chunks))
                })
                .flatten()
                .collect();
            for y in 0..4 {
                let origin = IVec3::new(column.x, y, column.y) * CHUNK_SIZE as i32;
                let bricks = build_glow(&terrain.looks, origin, &around, &sources);
                if !bricks.is_empty() {
                    light.insert(origin, bricks);
                }
            }
        }
        light
    }

    /// After every single change, so that no later one can make up for light that was not worked
    /// out again. In the open and inside rock, around the corner of 8 chunks.
    #[test]
    fn every_change_updates_all_light_that_it_reaches() {
        let position = Vec3::splat(1000.0);
        let corner = IVec3::new(31 * 32, 64, 31 * 32);
        for is_rock in [false, true] {
            let mut terrain = terrain_of_many_kinds();
            if is_rock {
                for column in columns_in_view(position, VIEW + 1.5 * CHUNK) {
                    terrain.insert(column, vec![Chunk::filled(1); 4]);
                }
            }
            let mut drawn = HashMap::new();
            draw(&mut terrain, position, &mut drawn);
            let mut lit_chunks = 0;
            for step in 0..60 {
                let random = |salt| mesh::hash(IVec3::new(step, i32::from(is_rock), 7), salt);
                // Close together in rock, so that there are caves.
                let reach = if is_rock { 5.0 } else { 28.0 };
                let offset = Vec3::new(random(1), random(2), random(3)) * reach - reach / 2.0;
                let place = corner + offset.floor().as_ivec3();
                let pos = BlockPos::new(place.x, place.y, place.z).unwrap();
                let kinds = if is_rock {
                    [0, 0, 0, 0, 1, 3, 5, 6, 7, OPEN_DOOR]
                } else {
                    [0, 1, 1, 2, 3, 4, 5, 6, 7, OPEN_DOOR]
                };
                // Take away what shines now and then, or it would be bright everywhere.
                let sources = terrain.sources_around(column_of(corner));
                if sources.len() > 3 {
                    let (there, _) = sources[(random(5) * sources.len() as f32) as usize];
                    let pos = BlockPos::new(there.x, there.y, there.z).unwrap();
                    terrain.set_block(pos, kinds[(random(6) * 6.0) as usize]);
                } else {
                    terrain.set_block(pos, kinds[(random(4) * 10.0) as usize]);
                }
                // All of it in one patch.
                terrain.update(position);
                if !terrain.patching.is_empty() {
                    terrain.wait();
                }
                assert!(terrain.patches.len() <= 1 && terrain.changed.is_empty());

                draw(&mut terrain, position, &mut drawn);
                let light: HashMap<_, _> = (drawn.iter())
                    .filter(|(_, (_, glow))| !glow.is_empty())
                    .map(|(origin, (_, glow))| (*origin, glow.clone()))
                    .collect();
                let expected = light_from_nothing(&terrain);
                assert!(
                    light == expected,
                    "after change {step} at {place}, rock: {is_rock}"
                );
                lit_chunks = lit_chunks.max(light.len());
            }
            assert!(lit_chunks >= 8);
        }
    }

    /// A roof around the corner of 8 chunks with a light below it. Tiles below others change
    /// nothing, and all other changes are the same as working everything out again.
    #[test]
    fn light_goes_through_tiles_below_a_roof() {
        const TILE: u16 = 8;
        let position = Vec3::splat(1000.0);
        let corner = IVec3::new(31 * 32, 64, 31 * 32);
        let mut terrain = terrain_of_many_kinds();
        let set = |terrain: &mut Terrain, at: IVec3, block| {
            let at = corner + at;
            terrain.set_block(BlockPos::new(at.x, at.y, at.z).unwrap(), block);
        };
        let level = |x: i32| 2 - x.abs();
        let steps = || (-3..4).flat_map(|x| (-3..4).map(move |z| IVec3::new(x, level(x), z)));
        for step in steps() {
            set(&mut terrain, step, TILE);
        }
        set(&mut terrain, IVec3::new(0, -4, 0), 5);
        let mut drawn = HashMap::new();
        draw(&mut terrain, position, &mut drawn);
        let bare = light_from_nothing(&terrain);
        for step in steps() {
            set(&mut terrain, step - IVec3::Y, TILE);
        }
        draw(&mut terrain, position, &mut drawn);
        assert!(bare == light_from_nothing(&terrain));

        let mut opened = 0;
        for step in 0..120 {
            let random = |salt| mesh::hash(IVec3::new(step, 5, 7), salt);
            let [x, z] = [1, 2].map(|salt| (random(salt) * 7.0) as i32 - 3);
            let down = (random(3) * 4.0) as i32 - 1;
            let place = IVec3::new(x, level(x) - down, z);
            let before = terrain.hanging_around(corner + place);
            let block = [TILE, 0, 1][(random(4) * 3.0) as usize];
            set(&mut terrain, place, block);
            opened += usize::from(before != terrain.hanging_around(corner + place));
            draw(&mut terrain, position, &mut drawn);
            let expected = light_from_nothing(&terrain);
            let light: HashMap<_, _> = (drawn.iter())
                .filter(|(_, (_, glow))| !glow.is_empty())
                .map(|(origin, (_, glow))| (*origin, glow.clone()))
                .collect();
            assert!(light == expected, "after change {step} at {place}");
        }
        assert!(opened > 20, "{opened}");
    }

    /// Opening and closing a wall changes the light on the other side, in a chunk that shows
    /// nothing of the wall.
    #[test]
    fn a_door_lets_light_into_the_next_chunk() {
        let position = Vec3::splat(1000.0);
        let mut terrain = terrain_of_many_kinds();
        for column in columns_in_view(position, VIEW + 1.5 * CHUNK) {
            terrain.insert(column, vec![Chunk::filled(1); 4]);
        }
        let border = IVec3::new(31 * 32, 80, 31 * 32 + 16);
        let at = |x: i32| {
            let place = border + IVec3::X * x;
            BlockPos::new(place.x, place.y, place.z).unwrap()
        };
        // A tunnel through the border with a wall 4 blocks before it.
        for x in (-7..8).filter(|x| *x != -4) {
            terrain.set_block(at(x), 0);
        }
        terrain.set_block(at(-7), 5);
        let next = IVec3::new(31, 2, 31) * CHUNK_SIZE as i32;
        let mut drawn = HashMap::new();
        draw(&mut terrain, position, &mut drawn);
        assert!(drawn[&next].1.is_empty());
        for (block, is_lit) in [
            (0, true),
            (2, false),
            (4, true),
            (3, true),
            (1, false),
            (OPEN_DOOR, true),
            (7, false),
        ] {
            terrain.set_block(at(-4), block);
            draw(&mut terrain, position, &mut drawn);
            assert_eq!(!drawn[&next].1.is_empty(), is_lit, "{block}");
        }
    }

    #[test]
    fn the_strongest_light_shows_as_far_away_as_it_reaches() {
        let position = Vec3::splat(1000.0);
        let next = IVec3::new(31, 2, 31) * CHUNK_SIZE as i32;
        let mut terrain = terrain_of_many_kinds();
        let mut drawn = HashMap::new();
        draw(&mut terrain, position, &mut drawn);
        // The border around a chunk is part of its light.
        for (away, is_lit) in [(MAX_LIGHT, true), (MAX_LIGHT + 1, false)] {
            let pos = BlockPos::new(next.x - i32::from(away), next.y + 9, next.z + 9).unwrap();
            for (block, is_lit) in [(5, is_lit), (AIR, false)] {
                terrain.set_block(pos, block);
                draw(&mut terrain, position, &mut drawn);
                assert_eq!(drawn.contains_key(&next), is_lit, "{away} {block}");
            }
        }
    }

    #[test]
    fn light_comes_and_goes_with_columns() {
        let position = Vec3::splat(1000.0);
        let mut terrain = terrain_of_many_kinds();
        let column = IVec2::new(31, 31);
        // Next to the border, so that it lights the next column too.
        let mut chunks = vec![Chunk::default(); 4];
        chunks[2].set(LocalPos::new(0, 3, 3).unwrap(), 5);
        terrain.insert(column, chunks);
        let mut drawn = HashMap::new();
        draw(&mut terrain, position, &mut drawn);
        let is_lit = |drawn: &HashMap<IVec3, Drawn>, x| {
            let chunk = drawn.get(&(IVec3::new(x, 2, 31) * CHUNK_SIZE as i32));
            chunk.is_some_and(|(_, glow)| !glow.is_empty())
        };
        assert!(is_lit(&drawn, 30) && is_lit(&drawn, 31) && !is_lit(&drawn, 32));

        // The server sends it again without the light, once also after it was forgotten.
        let lit = terrain.columns[&column].clone();
        for is_forgotten in [false, true] {
            if is_forgotten {
                terrain.remove(column);
            }
            terrain.insert(column, vec![Chunk::default(); 4]);
            draw(&mut terrain, position, &mut drawn);
            assert!(drawn.is_empty());
            terrain.insert(column, lit.to_vec());
            draw(&mut terrain, position, &mut drawn);
            assert!(is_lit(&drawn, 30) && is_lit(&drawn, 31));
        }
        terrain.remove(column);
        assert!(terrain.sources.is_empty());
    }

    /// How high a door is shows in its lowest part, also two blocks below in the next chunk.
    #[test]
    fn a_change_of_a_tall_door_shows_across_the_border_of_a_chunk() {
        let position = Vec3::splat(1000.0);
        let at = |y| BlockPos::new(1000, y, 1000).unwrap();
        let mut terrain = terrain_of_many_kinds();
        let mut at_once = terrain_of_many_kinds();
        for terrain in [&mut terrain, &mut at_once] {
            for y in [63, 64] {
                terrain.set_block(at(y), 7);
            }
        }
        let mut drawn = HashMap::new();
        draw(&mut terrain, position, &mut drawn);
        let before = drawn.clone();

        terrain.set_block(at(65), 7);
        draw(&mut terrain, position, &mut drawn);

        at_once.set_block(at(65), 7);
        let mut expected = HashMap::new();
        draw(&mut at_once, position, &mut expected);
        let lowest = IVec3::new(31, 1, 31) * CHUNK_SIZE as i32;
        assert!(expected[&lowest] != before[&lowest]);
        assert!(drawn == expected);
    }

    #[test]
    fn a_door_hides_what_is_behind_it_until_it_opens() {
        let mut terrain = terrain_of_many_kinds();
        let [from, to] = [997.5, 1003.5].map(|z| Vec3::new(1000.5, 80.5, z));
        let mut door = BlockState::of(7);
        for facing in Facing::ALL {
            for open in [false, true] {
                (door.facing, door.open) = (facing, open);
                terrain.set_block(BlockPos::new(1000, 80, 1000).unwrap(), door.value());
                assert_eq!(terrain.can_see(from, to), open);
            }
        }
    }

    /// Leaves bend away from blocks near them, also from those in the next chunk that do not
    /// touch the chunk of the leaves.
    #[test]
    fn a_change_near_leaves_shows_across_the_border_of_a_chunk() {
        let position = Vec3::splat(1000.0);
        let border = IVec3::new(31 * 32, 80, 31 * 32 + 16);
        let at = |offset: IVec3| {
            let place = border + offset;
            BlockPos::new(place.x, place.y, place.z).unwrap()
        };
        let mut terrain = terrain_of_many_kinds();
        let mut at_once = terrain_of_many_kinds();
        for terrain in [&mut terrain, &mut at_once] {
            for index in 0..27 {
                terrain.set_block(at(IVec3::new(index % 3, index / 3 % 3, index / 9)), 3);
            }
        }
        let mut drawn = HashMap::new();
        draw(&mut terrain, position, &mut drawn);
        let before = drawn.clone();

        let change = at(IVec3::new(-2, 1, 1));
        terrain.set_block(change, 1);
        draw(&mut terrain, position, &mut drawn);

        at_once.set_block(change, 1);
        let mut expected = HashMap::new();
        draw(&mut at_once, position, &mut expected);
        let leaves = IVec3::new(31, 2, 31) * CHUNK_SIZE as i32;
        assert!(
            expected[&leaves] != before[&leaves],
            "the change does not show"
        );
        assert!(drawn == expected);
    }

    #[test]
    fn a_change_of_a_column_that_waits_to_be_drawn_loses_nothing() {
        // The second one shines.
        for (create, block) in [(terrain as fn() -> Terrain, 1), (terrain_of_many_kinds, 5)] {
            let mut terrain = create();
            let position = Vec3::new(1000.0, 50.0, 1000.0);
            insert_around(&mut terrain, position);
            let column = IVec2::new(31, 31);
            let waits = |terrain: &Terrain| terrain.ready.iter().any(|mesh| mesh.column == column);
            terrain.update(position);
            while !waits(&terrain) {
                terrain.wait();
            }
            let pos = BlockPos::new(31 * 32 + 15, 40, 31 * 32 + 15).unwrap();
            terrain.set_block(pos, block);
            terrain.update(position);
            terrain.wait();
            assert!(waits(&terrain) && !terrain.patches.is_empty());

            let mut drawn = HashMap::new();
            draw(&mut terrain, position, &mut drawn);

            let mut at_once = create();
            insert_around(&mut at_once, position);
            at_once.set_block(pos, block);
            let mut expected = HashMap::new();
            draw(&mut at_once, position, &mut expected);
            assert_eq!(drawn.len(), expected.len());
            assert!(drawn == expected);
        }
    }

    #[test]
    fn a_column_never_shows_a_change_before_its_neighbors() {
        let mut terrain = terrain();
        let position = Vec3::new(1000.0, 50.0, 1000.0);
        insert_around(&mut terrain, position);
        build(&mut terrain, position);

        // At the border to a column that now needs more detail.
        let pos = BlockPos::new(32 * 32 - 1, 50, 31 * 32 + 15).unwrap();
        terrain.set_block(pos, 1);
        let there = position + Vec3::X * CHUNK;
        insert_around(&mut terrain, there);
        terrain.update(there);
        assert!(!terrain.patching.is_empty());
        assert!(!terrain.meshed[&IVec2::new(32, 31)].running);
        terrain.wait();
        terrain.update(there);
        assert!(terrain.next_patch().is_some());
        assert!(terrain.meshed[&IVec2::new(32, 31)].running);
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

        let mut drawn = HashMap::new();
        draw(&mut terrain, position, &mut drawn);

        let mut changed = self::terrain();
        insert_around(&mut changed, position);
        changed.set_block(pos, 1);
        let mut expected = HashMap::new();
        draw(&mut changed, position, &mut expected);
        assert!(drawn == expected);
    }

    /// Not even for a moment, because a block that is gone would come back.
    #[test]
    fn a_mesh_from_before_a_change_is_never_handed_out() {
        let position = Vec3::new(1000.0, 50.0, 1000.0);
        let column = IVec2::new(31, 31);
        let pos = BlockPos::new(31 * 32 + 15, 40, 31 * 32 + 15).unwrap();
        let mut at_once = terrain();
        insert_around(&mut at_once, position);
        at_once.set_block(pos, 1);
        let (expected, _) = build(&mut at_once, position);

        let mut terrain = terrain();
        insert_around(&mut terrain, position);
        terrain.update(position);
        assert!(terrain.meshed[&column].running);
        terrain.set_block(pos, 1);

        // This fails if the column comes twice.
        let (handed_out, _) = build(&mut terrain, position);
        assert!(handed_out[&column].pieces == expected[&column].pieces);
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
