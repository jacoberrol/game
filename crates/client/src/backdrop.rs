//! The land behind the page to choose a server. No server is needed for it.

use std::error::Error;
use std::time::{Duration, Instant};
use std::vec::IntoIter;

use game_core::catalog::{Catalog, ItemNumbers};
use game_core::clock;
use game_core::worldgen::{Settings, WorldGenerator};
use game_draw::{
    Camera, Column, Daylight, Gpu, Scene, Terrain, VIEW_DISTANCE, chunk_positions, columns_in_view,
};
use game_server::built_in_items;
use glam::Vec3;

use crate::game::world::World;
use crate::screenshot::{CLOCK, MOVEMENT, SEED, WORLDGEN};

/// Time to make new land in one frame. More could make the frame late.
pub const WORK_TIME: Duration = Duration::from_millis(4);

pub struct Backdrop {
    camera: Camera,
    daylight: Daylight,
    pub terrain: Terrain,
    generator: WorldGenerator,
    /// The columns that are still to come, nearest first.
    columns: IntoIter<Column>,
}

impl Backdrop {
    /// Shows the land in `scene`, which is empty at first.
    pub fn new(gpu: &Gpu, scene: &mut Scene) -> Result<Self, Box<dyn Error>> {
        let items = built_in_items();
        let catalog = Catalog::parse(&items)?;
        let mut numbers = ItemNumbers::default();
        numbers.extend(&catalog)?;
        let settings = Settings::parse(WORLDGEN, &catalog)?;
        let generator = WorldGenerator::new(SEED, &settings, &numbers)?;
        let entries = (numbers.entries()).map(|(number, id)| (number, id.to_owned()));
        let world = World::parse(&items, MOVEMENT, entries)?;
        scene.start_world(gpu, &world.materials);

        let spawn = generator.spawn();
        let spawn = Vec3::new(spawn.x() as f32, spawn.y() as f32, spawn.z() as f32);
        let camera = Camera::new(spawn + Vec3::new(0.5, 9.0, 0.5), 2.3, -0.1);
        let clock = clock::Settings::parse(CLOCK)?.test_clock("05-10".parse()?, None, None);
        Ok(Self {
            daylight: Daylight::at(&clock::Clock { time: 0.7, ..clock }),
            terrain: Terrain::new(world.looks, VIEW_DISTANCE),
            columns: columns_in_view(camera.position, VIEW_DISTANCE).into_iter(),
            camera,
            generator,
        })
    }

    /// Makes more of the land, until `work_time` is over or all of it is there.
    pub fn grow(&mut self, work_time: Duration) {
        let start = Instant::now();
        while start.elapsed() < work_time
            && let Some(column) = self.columns.next()
        {
            let chunks = chunk_positions(column).map(|pos| self.generator.chunk(pos));
            self.terrain.insert(column, chunks.collect());
        }
    }

    /// Replaces everything in `target` with the land. Takes in at most `upload_limit` bytes of it.
    pub fn draw(
        &mut self,
        gpu: &Gpu,
        scene: &mut Scene,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::Texture,
        upload_limit: u64,
    ) {
        scene.update(gpu, &mut self.terrain, &self.camera, upload_limit);
        scene.draw(gpu, encoder, target, &self.camera, &self.daylight, &[]);
    }
}
