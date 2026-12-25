//! Draws the terrain around spawn and a sample player, or a small house from close up, to a
//! PNG file without a window.

use std::collections::HashMap;
use std::error::Error;
use std::path::Path;

use game_core::catalog::{AIR, Catalog, ItemNumbers};
use game_core::position::BlockPos;
use game_core::worldgen::{self, WorldGenerator};
use game_core::{CHUNK_SIZE, WORLD_HEIGHT};
use glam::{IVec2, IVec3, Vec2, Vec3};
use serde::Deserialize;

use crate::camera::Camera;
use crate::overlay::{self, Contents, Name};
use crate::render::{Gpu, PlayerBox, Scene};
use crate::terrain::{Terrain, VIEW_DISTANCE, chunk_positions, columns_in_view};
use crate::world::World;

const ITEMS: &str = include_str!("../../../data/items.toml");
const RECIPES: &str = include_str!("../../../data/recipes.toml");
const WORLDGEN: &str = include_str!("../../../data/worldgen.toml");
const MOVEMENT: &str = include_str!("../../../data/movement.toml");
const SEED: u64 = 1;
const CLOSE_SCENE: &str = include_str!("close_scene.toml");

const SIZE: wgpu::Extent3d = wgpu::Extent3d {
    width: 1280,
    height: 720,
    depth_or_array_layers: 1,
};
const BYTES_PER_ROW: u32 = SIZE.width * 4;
// Otherwise rows need padding when copied out of the texture.
const _: () = assert!(BYTES_PER_ROW.is_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT));

pub fn save(path: &Path, close: bool) -> Result<(), Box<dyn Error>> {
    let png = encode_png(&draw(close)?)?;
    std::fs::write(path, png)
        .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    Ok(())
}

/// Draws the scene and returns its pixels as sRGB with alpha.
fn draw(close: bool) -> Result<Vec<u8>, Box<dyn Error>> {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let gpu = Gpu::open(&instance, None)?;
    let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("screenshot"),
        size: SIZE,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let pixels = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("screenshot pixels"),
        size: u64::from(BYTES_PER_ROW * SIZE.height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    let catalog = Catalog::parse(ITEMS, RECIPES)?;
    let mut numbers = ItemNumbers::default();
    numbers.extend(&catalog)?;
    let settings = worldgen::Settings::parse(WORLDGEN, &catalog)?;
    let generator = WorldGenerator::new(SEED, &settings, &numbers)?;
    let entries = numbers
        .entries()
        .map(|(number, id)| (number, id.to_owned()));
    let world = World::parse(ITEMS, RECIPES, MOVEMENT, entries)?;

    let spawn = generator.spawn();
    let spawn = Vec3::new(spawn.x() as f32, spawn.y() as f32, spawn.z() as f32) + 0.5;
    let (camera, edits) = if close {
        let scene = CloseScene::parse(CLOSE_SCENE)?;
        (scene.camera(), scene.blocks(&numbers)?)
    } else {
        // A little above spawn, turned to show hills, trees and plants.
        let camera = Camera::new(spawn + Vec3::Y * 7.5, 2.3, -0.15);
        (camera, HashMap::new())
    };
    let mut scene = Scene::new(&gpu, target.format(), &world.materials);
    let mut terrain = Terrain::new(world.looks, VIEW_DISTANCE);
    // Includes the neighbors of everything in view.
    let reach = VIEW_DISTANCE + 1.5 * CHUNK_SIZE as f32;
    for column in columns_in_view(camera.position, reach) {
        let chunks = chunk_positions(column).map(|pos| generator.chunk(pos));
        let mut chunks: Vec<_> = chunks.collect();
        for (pos, block) in &edits {
            let chunk = pos.chunk();
            if IVec2::new(chunk.x() as i32, chunk.z() as i32) == column {
                chunks[chunk.y() as usize].set(pos.local(), *block);
            }
        }
        terrain.insert(column, chunks);
    }

    // On the ground, in front of the camera.
    let (x, z) = (spawn.x + 9.0, spawn.z + 10.0);
    let is_ground = |y: &i32| {
        let block = BlockPos::new(x as i32, *y, z as i32).and_then(|pos| terrain.block(pos));
        world.solid.is_solid(block)
    };
    let ground = (0..WORLD_HEIGHT as i32).rev().find(is_ground);
    let feet = Vec3::new(x, ground.map_or(0, |y| y + 1) as f32, z);
    let size = Vec2::new(
        world.movement.width() as f32,
        world.movement.height() as f32,
    );
    let player = PlayerBox::new(1, feet, 0.5, size);
    let (players, names) = if close {
        (vec![], vec![])
    } else {
        (vec![player], vec![Name::above(&player, "Player")])
    };

    loop {
        scene.update(&gpu, &mut terrain, &camera, u64::MAX);
        if terrain.is_complete() {
            break;
        }
        terrain.wait();
    }

    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    scene.draw(&gpu, &mut encoder, &target, &camera, &players);
    let screen = egui::vec2(SIZE.width as f32, SIZE.height as f32);
    overlay::draw(
        &egui::Context::default(),
        &mut egui_wgpu::Renderer::new(&gpu.device, target.format(), Default::default()),
        &gpu,
        &mut encoder,
        &target,
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
            ..Default::default()
        },
        &Contents {
            camera: &camera,
            status: Vec::new(),
            message: None,
            names: &names,
        },
    );
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &pixels,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(BYTES_PER_ROW),
                rows_per_image: None,
            },
        },
        SIZE,
    );
    gpu.queue.submit([encoder.finish()]);

    // If mapping fails, so does `get_mapped_range`.
    pixels.map_async(wgpu::MapMode::Read, .., |_| {});
    gpu.device.poll(wgpu::PollType::wait_indefinitely())?;
    Ok(pixels.get_mapped_range(..)?.to_vec())
}

/// Where the camera is and which blocks are placed by hand, from `close_scene.toml`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CloseScene {
    position: Vec3,
    yaw: f32,
    pitch: f32,
    /// The item ID for each letter.
    blocks: HashMap<char, String>,
    fill: Vec<Fill>,
    build: Vec<Build>,
}

/// A box full of one block, or of air.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fill {
    at: IVec3,
    size: IVec3,
    block: Option<String>,
}

/// Layers from the bottom up, each with rows from north to south.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Build {
    at: IVec3,
    layers: Vec<String>,
}

impl CloseScene {
    fn parse(text: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(text)
    }

    fn camera(&self) -> Camera {
        Camera::new(self.position, self.yaw, self.pitch)
    }

    fn blocks(&self, numbers: &ItemNumbers) -> Result<HashMap<BlockPos, u16>, String> {
        let number = |id: &str| numbers.number(id).ok_or(format!("no item {id:?}"));
        let position = |pos: IVec3| {
            BlockPos::new(pos.x, pos.y, pos.z).ok_or(format!("{pos} is outside the world"))
        };
        let mut blocks = HashMap::new();
        for Fill { at, size, block } in &self.fill {
            let block = block.as_deref().map_or(Ok(AIR), number)?;
            for y in 0..size.y {
                for z in 0..size.z {
                    for x in 0..size.x {
                        blocks.insert(position(at + IVec3::new(x, y, z))?, block);
                    }
                }
            }
        }
        for Build { at, layers } in &self.build {
            for (y, layer) in (0..).zip(layers) {
                for (z, row) in (0..).zip(layer.lines()) {
                    for (x, letter) in (0..).zip(row.chars()) {
                        let block = match (letter, self.blocks.get(&letter)) {
                            ('.', _) => continue,
                            ('_', _) => AIR,
                            (_, Some(id)) => number(id)?,
                            (_, None) => return Err(format!("no block for letter {letter:?}")),
                        };
                        blocks.insert(position(at + IVec3::new(x, y, z))?, block);
                    }
                }
            }
        }
        Ok(blocks)
    }
}

fn encode_png(pixels: &[u8]) -> Result<Vec<u8>, png::EncodingError> {
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, SIZE.width, SIZE.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(pixels)?;
    writer.finish()?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_close_scene_uses_blocks_that_exist() {
        let mut numbers = ItemNumbers::default();
        let catalog = Catalog::parse(ITEMS, RECIPES).unwrap();
        numbers.extend(&catalog).unwrap();

        let blocks = CloseScene::parse(CLOSE_SCENE).unwrap().blocks(&numbers);

        assert!(blocks.unwrap().values().any(|block| *block != AIR));
    }
}
