//! Draws a fixed scene to PNG files without a window: the terrain around spawn with a sample
//! player, a small house from close up, or a group of people. A series of files shows what flickers.

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::f32::consts::{FRAC_PI_2, PI};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use egui::ecolor::{gamma_u8_from_linear_f32, linear_f32_from_gamma_u8};
use game_core::block::{BlockState, Facing};
use game_core::building::{self, BlockRules};
use game_core::catalog::{AIR, Catalog, ItemNumbers};
use game_core::clock::{self, Clock, Date};
use game_core::inventory::Inventory;
use game_core::position::BlockPos;
use game_core::worldgen::{self, WorldGenerator};
use game_core::{CHUNK_SIZE, PLOT_SIZE, WORLD_HEIGHT};
use game_draw::{
    Bearing, Camera, Daylight, Figure, Gpu, Highlight, Model, PEOPLE, Scene, Terrain,
    VIEW_DISTANCE, Walk, chunk_positions, columns_in_view, looks,
};
use game_proto::Refusal;
use game_server::{ItemFiles, built_in_items};
use glam::{IVec2, IVec3, Vec2, Vec3, Vec3Swizzles, Vec4, vec2};
use serde::Deserialize;

use crate::app_icon;
use crate::backdrop::Backdrop;
use crate::game::animals::flake;
use crate::game::bar::Bar;
use crate::game::notices::Notices;
use crate::game::session::{Land, Owners};
use crate::game::world::World;
use crate::preview::{self, Preview};
use crate::screens::hud::{self, Hud};
use crate::screens::icons::Icons;
use crate::screens::inventory::InventoryPage;
use crate::screens::land::LandPage;
use crate::screens::map::{Map, ZOOMS};
use crate::screens::menu::Menu;
use crate::screens::overlay::{self, Contents, Name};
use crate::screens::page::{self, Page};
use crate::screens::start_page::StartPage;
use crate::screens::storage::StoragePage;

pub const WORLDGEN: &str = include_str!("../../../data/worldgen.toml");
pub const MOVEMENT: &str = include_str!("../../../data/movement.toml");
const BUILDING: &str = include_str!("../../../data/building.toml");
pub const CLOCK: &str = include_str!("../../../data/clock.toml");
pub const SEED: u64 = 1;
const CLOSE_SCENE: &str = include_str!("close_scene.toml");
const DOORS_SCENE: &str = include_str!("doors_scene.toml");
const ROOFS_SCENE: &str = include_str!("roofs_scene.toml");
const LINE_UP: &str = include_str!("line_up.toml");

/// People who look unlike each other, for the pictures.
const NAMES: [&str; 12] = [
    "Thistle", "Ash", "Pine", "Merlin", "Vetch", "Aspen", "Basil", "Hazel", "Martin", "Mallow",
    "Cypress", "Lark",
];

const SIZE: wgpu::Extent3d = wgpu::Extent3d {
    width: 1920,
    height: 1080,
    depth_or_array_layers: 1,
};
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const BYTES_PER_ROW: u32 = SIZE.width * 4;
// Otherwise rows need padding when copied out of the texture.
const _: () = assert!(BYTES_PER_ROW.is_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT));

/// How many pictures are in a series, and how many show one second of walking or turning.
const SERIES: u32 = 60;
const SERIES_RATE: f32 = 60.0;
/// How fast the camera moves, in blocks a second. Players walk this fast.
const WALK_SPEED: f32 = 4.5;
/// How fast the camera turns, in degrees a second.
const TURN_SPEED: f32 = 20.0;
/// Time between the pictures of a moving sun, because it is so slow.
const SUN_TIME: Duration = Duration::from_millis(200);

/// What to draw.
#[derive(clap::Args)]
pub struct Options {
    /// Draw a small house from close up instead
    #[arg(long, requires = "screenshot")]
    close: bool,
    /// Draw doors, ladders and chests from close up instead
    #[arg(long, requires = "screenshot", conflicts_with = "close")]
    doors: bool,
    /// Draw roofs of all shapes from close up instead
    #[arg(long, requires = "screenshot", conflicts_with_all = ["close", "doors"])]
    roofs: bool,
    /// Draw what a player sees who stands on the ground
    #[arg(long, requires = "screenshot", conflicts_with = "close")]
    eye: bool,
    /// Draw people instead of one sample player
    #[arg(long, requires = "screenshot", conflicts_with_all = ["close", "eye"])]
    figures: Option<Group>,
    /// The month and day, such as 06-21
    #[arg(
        long,
        value_name = "DATE",
        requires = "screenshot",
        default_value = "05-10"
    )]
    date: Date,
    /// The time of day from 00:00 to 23:59, where the sun is in the south at 12:00
    #[arg(long, value_name = "TIME", requires = "screenshot", default_value = "13:54",
        value_parser = parse_time)]
    time: f64,
    /// Where to look, in degrees: 0 is north and 90 is east
    #[arg(
        long,
        value_name = "DEGREES",
        requires = "screenshot",
        allow_negative_numbers = true, value_parser = parse_look
    )]
    look: Option<f32>,
    /// How far to look up, in degrees
    #[arg(
        long,
        value_name = "DEGREES",
        requires = "screenshot",
        allow_negative_numbers = true, value_parser = parse_look
    )]
    pitch: Option<f32>,
    /// Show what a player sees while building, with a block that is dug this far, from 0 to 1
    #[arg(long, value_name = "PART", requires = "screenshot")]
    building: Option<f32>,
    /// Show the menu for crafting, with this text in the search field
    #[arg(long, value_name = "SEARCH", requires = "building", num_args = 0..=1,
        default_missing_value = "")]
    menu: Option<String>,
    /// Show the inventory, with this text in the search field
    #[arg(long, value_name = "SEARCH", requires = "building", num_args = 0..=1,
        default_missing_value = "", conflicts_with = "menu")]
    inventory: Option<String>,
    /// Add this many made-up items with recipes
    #[arg(long, value_name = "COUNT", requires = "building", default_value_t = 0)]
    recipes: u32,
    /// Scroll the menu or the inventory down by this many points
    #[arg(
        long,
        value_name = "POINTS",
        requires = "building",
        default_value_t = 0.0
    )]
    scroll: f32,
    /// Put the pointer here, in points from the top left, such as 930,175
    #[arg(
        long,
        value_name = "X,Y",
        requires = "building",
        value_delimiter = ',',
        num_args = 1
    )]
    pointer: Option<Vec<f32>>,
    /// Drag what is under the pointer to here
    #[arg(
        long,
        value_name = "X,Y",
        requires = "pointer",
        value_delimiter = ',',
        num_args = 1
    )]
    drag: Option<Vec<f32>>,
    /// Show the page of a storage block, which is this item
    #[arg(
        long,
        value_name = "ITEM",
        requires = "building",
        conflicts_with_all = ["menu", "inventory"]
    )]
    storage: Option<String>,
    /// How many made-up items are stored in it
    #[arg(
        long,
        value_name = "COUNT",
        requires = "storage",
        default_value_t = 1240
    )]
    stored: u32,
    /// Let the player carry as much as possible
    #[arg(long, requires = "building")]
    full: bool,
    /// Let the player have every item without limit
    #[arg(long, requires = "building", conflicts_with = "full")]
    everything: bool,
    /// Show that this many kinds of items were just picked up
    #[arg(long, value_name = "COUNT", requires = "building", default_value_t = 0)]
    pickups: usize,
    /// Look from this place, such as 1004.6,61.7,1061.2
    #[arg(
        long,
        value_name = "X,Y,Z",
        requires = "screenshot",
        value_delimiter = ',',
        num_args = 1
    )]
    from: Option<Vec<f32>>,
    /// Add a person who stands at a place and looks this way, in degrees
    #[arg(
        long,
        value_name = "X,Y,Z,DEGREES",
        requires = "screenshot",
        value_delimiter = ',',
        num_args = 1,
        allow_negative_numbers = true
    )]
    person: Option<Vec<f32>>,
    /// How many pixels each point of the overlay has, as on a screen with small pixels. The
    /// picture stays as large, so more also shows a smaller window
    #[arg(long, value_name = "PIXELS", requires = "screenshot", default_value_t = 1.0,
        value_parser = parse_scale)]
    scale: f32,
    /// Show the small map, with made-up owners and players
    #[arg(long, requires = "screenshot")]
    map: bool,
    /// Show the large map in the same way, where the chosen plot is this many plots from the camera
    #[arg(
        long,
        value_name = "X,Z",
        requires = "screenshot",
        value_delimiter = ',',
        num_args = 1,
        allow_negative_numbers = true
    )]
    land: Option<Vec<i32>>,
    /// Zoom the large map out so many times, where 3 shows the whole world. The land of a few made-up
    /// walks is explored
    #[arg(long, value_name = "TIMES", requires = "land",
        value_parser = clap::value_parser!(u32).range(1..=i64::from(ZOOMS)))]
    zoom: Option<u32>,
    /// Show whose land the camera is on, as on entering it
    #[arg(long, requires = "screenshot")]
    entered: bool,
    /// Draw the page to choose a server
    #[arg(long, requires = "screenshot")]
    start: Option<Start>,
    /// Draw the item of --preview as the icon of the app
    #[arg(long, requires = "preview")]
    icon: bool,
    /// Draw a series of 60 files, with their number in the name
    #[arg(long, requires = "screenshot")]
    motion: Option<Motion>,
}

/// Made-up land: how many plots from the one of the camera, and whose.
const SAMPLE_LAND: [(IVec2, &str, Land); 6] = [
    (IVec2::new(1, 0), "Oliver", Land::Other),
    (IVec2::new(2, 0), "Player", Land::Own),
    (IVec2::new(3, 0), "Player", Land::Own),
    (IVec2::new(4, 1), "Oliver", Land::Other),
    (IVec2::new(4, 0), "Merlin", Land::Other),
    (IVec2::new(4, -1), "Merlin", Land::Other),
];

/// Made-up walks through places, counted in blocks from the start. The first was before the game
/// remembered how land looks.
const WALKS: [&[[f32; 2]]; 5] = [
    &[
        [0.0, 0.0],
        [-260.0, 330.0],
        [-190.0, 640.0],
        [-420.0, 830.0],
    ],
    &[
        [0.0, 0.0],
        [240.0, -130.0],
        [330.0, -420.0],
        [640.0, -560.0],
        [890.0, -380.0],
    ],
    &[
        [330.0, -420.0],
        [290.0, -770.0],
        [-110.0, -830.0],
        [-300.0, -560.0],
        [0.0, 0.0],
    ],
    &[
        [0.0, 0.0],
        [310.0, 190.0],
        [560.0, 170.0],
        [700.0, 420.0],
        [430.0, 600.0],
    ],
    &[
        [0.0, 0.0],
        [-330.0, -90.0],
        [-640.0, 60.0],
        [-800.0, -190.0],
    ],
];

/// Which people to draw, and what they do.
#[derive(Clone, Copy, PartialEq, clap::ValueEnum)]
enum Group {
    /// Twelve people from the front, the side and the back
    LineUp,
    /// The same twelve people while they walk
    Walking,
    /// A few people in the landscape
    Landscape,
    /// Two animals beside a person, one of them just shorn
    Animals,
    /// A herd in a meadow
    Herd,
}

/// What happened before the page to choose a server is shown.
#[derive(Clone, Copy, clap::ValueEnum)]
pub enum Start {
    /// Nothing
    First,
    /// The player has joined a server
    Later,
    /// A server did not let the player in
    Refused,
}

fn parse_look(text: &str) -> Result<f32, &'static str> {
    let degrees = text
        .parse()
        .ok()
        .filter(|degrees: &f32| degrees.is_finite());
    degrees.ok_or("must be a number")
}

fn parse_scale(text: &str) -> Result<f32, &'static str> {
    let scale = text.parse().ok();
    scale
        .filter(|scale| (0.5..=8.0).contains(scale))
        .ok_or("must be from 0.5 to 8")
}

/// Returns the part of the day since midnight.
fn parse_time(text: &str) -> Result<f64, &'static str> {
    let read = || {
        let (hours, minutes) = text.split_once(':')?;
        let (hours, minutes): (u32, u32) = (hours.parse().ok()?, minutes.parse().ok()?);
        (hours < 24 && minutes < 60).then(|| f64::from(hours * 60 + minutes) / (24.0 * 60.0))
    };
    read().ok_or("must be from 00:00 to 23:59")
}

/// What changes in a series. All but the last are at 60 pictures a second.
#[derive(Clone, Copy, clap::ValueEnum)]
enum Motion {
    /// Walk forward
    Forward,
    /// Walk to the right
    Sideways,
    /// Turn to the right
    Turn,
    /// Keep still while the sun moves, at 5 pictures a second
    Sun,
}

pub fn save(path: &Path, options: &Options) -> Result<(), Box<dyn Error>> {
    if let Some(start) = options.start {
        return save_start(path, start, options.scale);
    }
    let mut studio = Studio::new(options)?;
    if let Some(search) = options.menu.as_ref().or(options.inventory.as_ref()) {
        studio.use_menu(search, options)?;
    }
    if options.storage.is_some() {
        // How far there is to scroll is only known after drawing once.
        studio.draw()?;
    }
    let Some(motion) = options.motion else {
        return write(path, &studio.draw()?, SIZE.width);
    };
    for number in 0..SERIES {
        write(&numbered(path, number), &studio.draw()?, SIZE.width)?;
        let Studio { camera, clock, .. } = &mut studio;
        let (sin, cos) = camera.yaw.sin_cos();
        let step = WALK_SPEED / SERIES_RATE;
        match motion {
            Motion::Forward => camera.position += Vec3::new(sin, 0.0, -cos) * step,
            Motion::Sideways => camera.position += Vec3::new(cos, 0.0, sin) * step,
            Motion::Turn => camera.yaw += (TURN_SPEED / SERIES_RATE).to_radians(),
            Motion::Sun => *clock = clock.after(SUN_TIME),
        }
    }
    Ok(())
}

/// Draws what the window of an item's preview shows at first.
pub fn save_preview(path: &Path, item: &str, options: &Options) -> Result<(), Box<dyn Error>> {
    if options.icon {
        return save_icon(path, item);
    }
    let gpu = open_gpu()?;
    let paper = Paper::new(&gpu);
    let scene = Scene::new(&gpu, FORMAT);
    let mut overlay = egui_wgpu::Renderer::new(&gpu.device, FORMAT, Default::default());
    let mut preview = Preview::new(item.to_owned(), Path::new(preview::DATA));
    let context = egui::Context::default();
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    // How large the message is, is only known after drawing once.
    for _ in 0..2 {
        preview.draw(
            &gpu,
            &scene,
            &context,
            &mut overlay,
            &mut encoder,
            &paper.target,
            overlay_input(options.scale, Vec::new()),
            0.0,
        );
    }
    write(path, &paper.finish(&gpu, encoder)?, SIZE.width)
}

/// Draws the window of a player who has not joined a server yet.
fn save_start(path: &Path, start: Start, scale: f32) -> Result<(), Box<dyn Error>> {
    let gpu = open_gpu()?;
    let paper = Paper::new(&gpu);
    let mut scene = Scene::new(&gpu, FORMAT);
    let mut overlay = egui_wgpu::Renderer::new(&gpu.device, FORMAT, Default::default());
    let mut backdrop = Backdrop::new(&gpu, &mut scene)?;
    backdrop.grow(Duration::MAX);
    let mut page = StartPage::sample(start);
    let context = egui::Context::default();
    loop {
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        backdrop.draw(&gpu, &mut scene, &mut encoder, &paper.target, u64::MAX);
        if backdrop.terrain.is_complete() {
            let input = overlay_input(scale, Vec::new());
            let (overlay, target) = (&mut overlay, &paper.target);
            overlay::paint(&context, overlay, &gpu, &mut encoder, target, input, |ui| {
                page.draw(ui, ui.ctx().content_rect());
            });
            return write(path, &paper.finish(&gpu, encoder)?, SIZE.width);
        }
        gpu.queue.submit([encoder.finish()]);
        backdrop.terrain.wait();
    }
}

/// Draws the icon of the app.
fn save_icon(path: &Path, item: &str) -> Result<(), Box<dyn Error>> {
    let catalog = Catalog::parse(&built_in_items())?;
    let item = catalog.item(item).ok_or("there is no such item")?;
    let gpu = open_gpu()?;
    let paper = Paper::new(&gpu);
    let scene = Scene::new(&gpu, FORMAT);
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    let around = wgpu::Color::TRANSPARENT;
    Model::new(&catalog, item).draw(&gpu, &scene, &mut encoder, &paper.target, 0.0, around);
    let drawn = paper.finish(&gpu, encoder)?;
    // The item is in the middle.
    let [left, top] = [SIZE.width, SIZE.height].map(|size| (size - app_icon::SIZE) / 2);
    let icon = app_icon::draw(|x, y| {
        let first = ((y + top) * BYTES_PER_ROW + (x + left) * 4) as usize;
        let [red, green, blue, alpha] = drawn[first..first + 4] else {
            unreachable!("a pixel has 4 bytes")
        };
        let [red, green, blue] = [red, green, blue].map(linear_f32_from_gamma_u8);
        Vec4::new(red, green, blue, f32::from(alpha) / 255.0)
    });
    // Files have colors that are not multiplied by their alpha.
    let pixels = icon.iter().flat_map(|color| {
        let [red, green, blue] = [color.x, color.y, color.z]
            .map(|part| gamma_u8_from_linear_f32(part / color.w.max(1e-6)));
        [red, green, blue, (color.w * 255.0).round() as u8]
    });
    let pixels: Vec<u8> = pixels.collect();
    write(path, &pixels, app_icon::SIZE)
}

/// `picture.png` becomes `picture-07.png`.
fn numbered(path: &Path, number: u32) -> PathBuf {
    let mut name = path.file_stem().unwrap_or_default().to_owned();
    name.push(format!("-{number:02}"));
    if let Some(extension) = path.extension() {
        name.push(".");
        name.push(extension);
    }
    path.with_file_name(name)
}

fn write(path: &Path, pixels: &[u8], width: u32) -> Result<(), Box<dyn Error>> {
    std::fs::write(path, encode_png(pixels, width)?)
        .map_err(|error| format!("cannot write {}: {error}", path.display()).into())
}

fn open_gpu() -> Result<Gpu, Box<dyn Error>> {
    let descriptor = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    let instance = game_draw::instance(descriptor);
    Gpu::open(&instance, None)
}

/// What the overlay gets instead of input from a window, with this many pixels for each point.
fn overlay_input(scale: f32, events: Vec<egui::Event>) -> egui::RawInput {
    let screen = egui::vec2(SIZE.width as f32, SIZE.height as f32) / scale;
    let mut input = egui::RawInput {
        events,
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
        ..Default::default()
    };
    let viewport = input.viewports.entry(input.viewport_id).or_default();
    viewport.native_pixels_per_point = Some(scale);
    input
}

/// What a picture is drawn on.
struct Paper {
    target: wgpu::Texture,
    pixels: wgpu::Buffer,
}

impl Paper {
    fn new(gpu: &Gpu) -> Self {
        let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("screenshot"),
            size: SIZE,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let pixels = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("screenshot pixels"),
            size: u64::from(BYTES_PER_ROW * SIZE.height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        Self { target, pixels }
    }

    /// Runs what `encoder` has drawn and returns the pixels as sRGB with alpha.
    fn finish(
        &self,
        gpu: &Gpu,
        mut encoder: wgpu::CommandEncoder,
    ) -> Result<Vec<u8>, Box<dyn Error>> {
        let pixels = &self.pixels;
        encoder.copy_texture_to_buffer(
            self.target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: pixels,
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
        let image = pixels.get_mapped_range(..)?.to_vec();
        pixels.unmap();
        Ok(image)
    }
}

/// Everything that is needed to draw a picture.
struct Studio {
    gpu: Gpu,
    paper: Paper,
    terrain: Terrain,
    scene: Scene,
    context: egui::Context,
    overlay: egui_wgpu::Renderer,
    camera: Camera,
    clock: Clock,
    players: Vec<Figure>,
    /// Shown above the players, if any.
    name: Option<&'static str>,
    hud: Option<Hud>,
    page: Option<Page>,
    map: Map,
    /// Whose land the player just walked onto.
    sign: Option<String>,
    /// What the pointer does in the next picture.
    events: Vec<egui::Event>,
    /// Pixels for each point of the overlay.
    scale: f32,
}

impl Studio {
    fn new(options: &Options) -> Result<Self, Box<dyn Error>> {
        let gpu = open_gpu()?;
        let items = with_more_items(options.recipes);
        let catalog = Catalog::parse(&items)?;
        let mut numbers = ItemNumbers::default();
        numbers.extend(&catalog)?;
        let settings = worldgen::Settings::parse(WORLDGEN, &catalog)?;
        let generator = WorldGenerator::new(SEED, &settings, &numbers)?;
        let entries = numbers
            .entries()
            .map(|(number, id)| (number, id.to_owned()));
        let world = World::parse(&items, MOVEMENT, entries)?;

        let spawn = generator.spawn();
        let spawn = Vec3::new(spawn.x() as f32, spawn.y() as f32, spawn.z() as f32) + 0.5;
        let built = match options.figures {
            Some(Group::LineUp | Group::Walking) => Some(LINE_UP),
            _ if options.doors => Some(DOORS_SCENE),
            _ if options.roofs => Some(ROOFS_SCENE),
            _ => options.close.then_some(CLOSE_SCENE),
        };
        let (mut camera, edits) = if let Some(built) = built {
            let scene = BuiltScene::parse(built)?;
            (scene.camera(), scene.blocks(&numbers)?)
        } else {
            // A little above spawn, turned to show hills, trees and plants.
            let camera = Camera::new(spawn + Vec3::Y * 7.5, 2.3, -0.15);
            (camera, HashMap::new())
        };
        if let Some(&[x, y, z]) = options.from.as_deref() {
            // Here and not only below, so that the land there is built.
            camera.position = Vec3::new(x, y, z);
        }
        let mut terrain = Terrain::new(world.looks, VIEW_DISTANCE);
        // Includes the neighbors of everything in view, also a few steps from here.
        let reach = VIEW_DISTANCE + 2.0 * CHUNK_SIZE as f32;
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

        let on_ground = |x: f32, z: f32| {
            let is_ground = |y: &i32| {
                let block =
                    BlockPos::new(x as i32, *y, z as i32).and_then(|pos| terrain.block(pos));
                world.spaces.is_solid(block)
            };
            let ground = (0..WORLD_HEIGHT as i32).rev().find(is_ground);
            Vec3::new(x, ground.map_or(0, |y| y + 1) as f32, z)
        };
        let mut name = None;
        let mut players = match options.figures {
            Some(Group::Landscape) => {
                camera.position = on_ground(spawn.x + 5.0, spawn.z + 5.0) + Vec3::Y * 1.7;
                (camera.yaw, camera.pitch) = (2.2, -0.13);
                people_in_landscape(on_ground, &camera)
            }
            Some(Group::Animals) => {
                // Nearer to the meadow that is in front of the camera.
                let ahead = camera.direction().with_y(0.0).normalize();
                let at = camera.position + ahead * 14.3;
                camera.position = on_ground(at.x, at.z) + Vec3::Y * 1.4;
                camera.pitch = -0.10;
                animals(on_ground, &camera)
            }
            Some(Group::Herd) => herd(on_ground, &camera),
            Some(group) => line_up(&camera, group == Group::Walking),
            None if options.close || options.doors || options.roofs => Vec::new(),
            None => {
                name = Some("Player");
                let feet = on_ground(spawn.x + 9.0, spawn.z + 10.0);
                let look = PEOPLE.look_of("Player");
                vec![Figure::new(look, feet, 0.5, &Walk::default())]
            }
        };
        if let Some(&[x, y, z, turn]) = options.person.as_deref() {
            let look = PEOPLE.look_of(NAMES[0]);
            let feet = Vec3::new(x, y, z);
            players.push(Figure::new(look, feet, turn.to_radians(), &Walk::default()));
        }
        if options.eye {
            camera.position = on_ground(spawn.x + 5.0, spawn.z + 5.0) + Vec3::Y * 1.7;
            (camera.yaw, camera.pitch) = (2.2, 0.0);
        }

        if let Some(degrees) = options.look {
            camera.yaw = degrees.to_radians();
        }
        if let Some(degrees) = options.pitch {
            camera.pitch = degrees.to_radians();
        }
        if options.building.is_some() && options.close {
            // Near the blocks on their own.
            camera.position = Vec3::new(1004.6, 61.7, 1061.2);
        }
        if let Some(&[x, y, z]) = options.from.as_deref() {
            camera.position = Vec3::new(x, y, z);
            if options.eye {
                camera.position.y = on_ground(x, z).y + 1.7;
            }
        }
        let clock = Clock {
            time: options.time,
            ..clock::Settings::parse(CLOCK)?.test_clock(options.date, None, None)
        };
        let mut scene = Scene::new(&gpu, FORMAT);
        scene.start_world(&gpu, &world.materials);
        let mut overlay = egui_wgpu::Renderer::new(&gpu.device, FORMAT, Default::default());
        let (mut hud, mut page) = (None, None);
        let mut sign = None;
        let mut map = Map::new(None);
        if options.map || options.land.is_some() || options.entered {
            let plot_of = |at: Vec3| (at.xz() / PLOT_SIZE as f32).floor().as_ivec2();
            let start = plot_of(camera.position);
            let owner = |plot: IVec2| {
                let found = SAMPLE_LAND.iter().find(|(away, ..)| start + *away == plot);
                found.map(|(_, owner, _)| *owner)
            };
            let number = |name| SAMPLE_LAND.iter().position(|(_, owner, _)| *owner == name);
            let sample = SAMPLE_LAND.map(|(away, name, land)| {
                let number = number(name).unwrap_or_default() as u32;
                (start + away, (number, land))
            });
            let sample = Owners::from(sample);
            if options.map || options.land.is_some() {
                map.start(&catalog, &numbers);
                if options.zoom.is_some() {
                    let mut land = Terrain::new(looks(&catalog, &numbers, &world.spaces).0, 0.0);
                    walk_far(&mut map, &mut land, &generator, &sample);
                    map.enter(0, spawn.xz());
                }
                let here = camera.position.xz();
                // The player came from the southwest.
                for away in [vec2(-60.0, 90.0), vec2(-20.0, 40.0), Vec2::ZERO] {
                    map.explore(here + away, Instant::now());
                }
                let others = [(30.0, 45.0), (-70.0, 12.0), (190.0, -160.0)];
                let others = others.map(|(x, z)| here + vec2(x, z));
                map.explored.meet(generator.herds().iter().copied());
                map.show(&terrain, &sample, camera.yaw, others.into(), usize::MAX);
            }
            if options.entered {
                sign = Some(match owner(plot_of(camera.position)) {
                    Some(owner) => format!("Land of {owner}"),
                    None => "Open land".to_owned(),
                });
            }
            if let Some(&[x, z]) = options.land.as_deref() {
                let chosen = start + IVec2::new(x, z);
                let refusal = options.full.then(|| hud::reason(Refusal::PlotApart));
                let mut land = LandPage::sample(chosen, owner(chosen), refusal);
                land.zoom = options.zoom.unwrap_or(0);
                page = Some(Page::Land(Box::new(land)));
            }
        }
        if let Some(progress) = options.building {
            let settings = building::Settings::parse(BUILDING)?;
            let limit = settings.carry_limit();
            let rules = BlockRules::new(settings, &catalog, &numbers);
            let eye = camera.position.as_dvec3().to_array();
            let (yaw, pitch) = (camera.yaw.into(), camera.pitch.into());
            let target = rules.find_target(eye, yaw, pitch, |pos| terrain.block(pos));
            scene.highlighted =
                target.map(|target| Highlight::new(&terrain, target.block, progress));
            let icons = Icons::new(&gpu, &scene, &mut overlay, &catalog);
            // Nothing is dug where nothing is looked at.
            let progress = target.and((progress > 0.0).then_some(progress));
            let mut notices = Notices::default();
            let now = Instant::now();
            let raw = catalog.items().iter().filter(|item| item.raw).rev();
            for (item, count) in raw.zip([2, 12, 1, 3, 40]).take(options.pickups) {
                let picked_up = Inventory::with_items(limit, [(item.id.clone(), count)]);
                let picked_up = picked_up.expect("the counts are small");
                notices.carries(&Inventory::new(limit), &picked_up, |_| false, now);
            }
            if options.full {
                notices.refused(Refusal::InventoryFull, now);
            }
            let inventory = sample_inventory(&catalog, limit, options);
            let everything = options.everything.then_some(&inventory);
            let bar;
            (hud, bar) = sample_hud(&catalog, &icons, progress, &notices, everything);
            if let (Some(hud), Some(Group::Animals)) = (&mut hud, options.figures) {
                let regrows = (options.building == Some(0.0)).then_some(Duration::from_secs(700));
                hud.hint = Some(hud::shear_hint(regrows));
            }
            if let Some(search) = &options.menu {
                let menu = Menu::new(&icons, &catalog, &inventory, search.clone());
                page = Some(Page::Crafting(menu));
            }
            if let Some(search) = &options.inventory {
                let mut open = InventoryPage::new(&icons, &catalog, &inventory, &bar);
                open.search = search.clone();
                page = Some(Page::Inventory(Box::new(open)));
            }
            if let Some(item) = &options.storage {
                let item = catalog.item(item).ok_or("there is no such item")?;
                let limit = item
                    .storage
                    .as_ref()
                    .ok_or("this item is no storage")?
                    .limit;
                let stored = sample_stored(&catalog, limit, options.stored);
                let block = BlockPos::new(0, 0, 0).expect("the world starts there");
                let (name, items) = (&item.name, &inventory);
                let storage =
                    StoragePage::new(&icons, &catalog, &numbers, block, name, items, &stored);
                page = Some(Page::Storage(storage));
            }
        }
        Ok(Self {
            scene,
            context: egui::Context::default(),
            sign,
            overlay,
            hud,
            page,
            map,
            events: Vec::new(),
            scale: options.scale,
            paper: Paper::new(&gpu),
            gpu,
            terrain,
            camera,
            clock,
            players,
            name,
        })
    }

    /// Brings the menu into the state to show.
    fn use_menu(&mut self, search: &str, options: &Options) -> Result<(), Box<dyn Error>> {
        if !search.is_empty() {
            let field = page::search_field();
            (self.context).memory_mut(|memory| memory.request_focus(field));
        }
        // How far there is to scroll is only known after drawing once.
        self.draw()?;
        if options.scroll != 0.0 {
            let size = egui::vec2(SIZE.width as f32, SIZE.height as f32) / self.scale;
            let over_recipes = (size * egui::vec2(0.6, 0.6)).to_pos2();
            self.events = vec![
                egui::Event::PointerMoved(over_recipes),
                egui::Event::MouseWheel {
                    source: egui::MouseWheelSource::Wheel,
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, -options.scroll),
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::default(),
                },
            ];
            // Scrolling takes a while.
            for _ in 0..30 {
                self.draw()?;
            }
        }
        if let Some(&[x, y]) = options.pointer.as_deref() {
            let at = egui::pos2(x, y);
            self.events = vec![egui::Event::PointerMoved(at)];
            self.draw()?;
            if let Some(&[x, y]) = options.drag.as_deref() {
                self.events = vec![egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::default(),
                }];
                self.draw()?;
                self.events = vec![egui::Event::PointerMoved(egui::pos2(x, y))];
                self.draw()?;
            }
        }
        Ok(())
    }

    /// Draws the scene and returns its pixels as sRGB with alpha.
    fn draw(&mut self) -> Result<Vec<u8>, Box<dyn Error>> {
        let Self {
            gpu,
            paper,
            terrain,
            scene,
            camera,
            ..
        } = self;
        loop {
            scene.update(gpu, terrain, camera, u64::MAX);
            // Starts the uploads, so that their copies do not pile up.
            gpu.queue.submit([]);
            if terrain.is_complete() {
                break;
            }
            terrain.wait();
        }

        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        let players = &self.players;
        let names = (self.name.iter())
            .flat_map(|name| (players.iter()).map(move |player| (player, name)))
            .filter_map(|(player, name)| Name::above(player, name, camera, terrain));
        scene.draw(
            gpu,
            &mut encoder,
            &paper.target,
            camera,
            &Daylight::at(&self.clock),
            players,
        );
        let events = std::mem::take(&mut self.events);
        overlay::draw(
            &self.context,
            &mut self.overlay,
            gpu,
            &mut encoder,
            &paper.target,
            overlay_input(self.scale, events),
            &mut Contents {
                camera,
                status: Vec::new(),
                message: None,
                names: &names.collect::<Vec<_>>(),
                hud: self.hud.as_ref(),
                page: self.page.as_mut(),
                map: &mut self.map,
                sign: self.sign.as_deref().map(|text| (text, 1.0)),
            },
        );
        paper.finish(gpu, encoder)
    }
}

/// Explores the land of the made-up walks, which are never quite straight.
fn walk_far(map: &mut Map, land: &mut Terrain, generator: &WorldGenerator, owners: &Owners) {
    let start = generator.spawn();
    let start = vec2(start.x() as f32, start.z() as f32);
    let mut columns = HashSet::new();
    for (number, places) in WALKS.iter().enumerate() {
        for ends in places.windows(2) {
            let [from, to] = [0, 1].map(|end| start + Vec2::from(ends[end]));
            let along = to - from;
            let steps = (along.length() / 16.0).ceil();
            for step in 0..=steps as u32 {
                let part = step as f32 / steps;
                let aside = 28.0 * (part * 9.0).sin() + 17.0 * (part * 23.0).sin();
                let here = from + part * along + aside * along.normalize().perp();
                map.explore(here, Instant::now());
                if number == 0 {
                    continue;
                }
                for column in columns_in_view(here.extend(0.0).xzy(), 150.0) {
                    if columns.insert(column) {
                        let chunks = chunk_positions(column).map(|pos| generator.chunk(pos));
                        land.insert(column, chunks.collect());
                    }
                }
                map.show(land, owners, 0.0, Vec::new(), usize::MAX);
            }
        }
    }
}

/// A bar full of made-up counts of what can be placed and got back, one of which ran out, or with
/// everything.
fn sample_hud(
    catalog: &Catalog,
    icons: &Icons,
    progress: Option<f32>,
    notices: &Notices,
    everything: Option<&Inventory>,
) -> (Option<Hud>, Bar) {
    let counts = [64, 7, 120, 23, 5, 212, 48, 16, 999, 3];
    let built = catalog.items().iter().filter(|item| {
        (item.block.as_ref().and_then(|block| block.dig.as_ref()))
            .is_some_and(|dig| dig.gives.contains_key(&item.id))
    });
    let items = built.map(|item| item.id.clone()).zip(counts);
    let mut inventory = Inventory::with_items(u32::MAX, items).expect("the counts are small");
    if let Some(everything) = everything {
        inventory = everything.clone();
    }
    let mut bar = Bar::default();
    bar.update(catalog, &inventory);
    bar.choose(2);
    let last = bar.places().nth(4).flatten().map(str::to_owned);
    if let (Some(last), None) = (last, everything) {
        let left = inventory.counts().filter(|(id, _)| *id != last);
        let left: Vec<_> = left.map(|(id, count)| (id.to_owned(), count)).collect();
        inventory = Inventory::with_items(u32::MAX, left).expect("the counts are small");
    }
    let now = Instant::now();
    let hud = Hud::new(&bar, icons, catalog, &inventory, progress, notices, now);
    (Some(hud), bar)
}

/// Enough to make some things and not others, or as the options say.
fn sample_inventory(catalog: &Catalog, limit: u32, options: &Options) -> Inventory {
    if options.everything {
        return Inventory::endless(catalog);
    }
    let counts = [34, 52, 13, 3, 9, 23, 7];
    let gathered = catalog.items().iter().take(counts.len());
    let made = catalog.recipes().iter().step_by(2).take(4);
    let mut items: Vec<_> = (gathered.map(|item| item.id.clone()).zip(counts))
        .chain((made.map(|recipe| recipe.output.item.clone())).zip([64, 16, 28, 5]))
        .collect();
    if options.full {
        let total: u32 = items.iter().map(|(_, count)| count).sum();
        items[6].1 += limit - total;
    }
    Inventory::with_items(limit, items).expect("the counts are small")
}

/// Many kinds of items, `total` together.
fn sample_stored(catalog: &Catalog, limit: u32, total: u32) -> Inventory {
    let raw = catalog.items().iter().filter(|item| item.raw);
    let made = catalog.recipes().iter().map(|recipe| &recipe.output.item);
    let mut left = total;
    let mut items: Vec<_> = (raw.map(|item| &item.id).chain(made))
        .zip([25, 30, 8, 5, 12, 9, 4, 1, 2, 1, 1])
        .map(|(item, percent)| {
            let count = (u64::from(total) * percent / 100) as u32;
            left -= count;
            (item.clone(), count)
        })
        .collect();
    items[0].1 += left;
    Inventory::with_items(limit, items).expect("all of them together are a u32")
}

/// The files of all items, and of some with recipes that are made up.
fn with_more_items(count: u32) -> ItemFiles {
    let mut items = built_in_items();
    let kinds = [
        "Bench",
        "Fence",
        "Curtain with a very long name",
        "Shelf",
        "Vase",
    ];
    for number in 1..=count {
        let kind = kinds[number as usize % kinds.len()];
        let category = ["furniture", "garden", "building"][number as usize % 3];
        // Some cannot be placed.
        let block = ["", "block.solid = true\n"][usize::from(number % 4 != 0)];
        let text = format!(
            "name = \"{kind} {number}\"\ncategory = \"{category}\"\n{block}\
             [[recipe]]\ncount = {}\ninputs = {{ wood = {}, stone = {} }}",
            number % 4 + 1,
            number % 50 + 1,
            number * 7 % 60 + 1
        );
        items.push((format!("sample_{number}"), text));
    }
    items
}

/// Twelve people on three steps: from the front, the side and the back.
fn line_up(camera: &Camera, walking: bool) -> Vec<Figure> {
    let rows = [
        (0.0, 60.0, 1072.0),
        (1.0, 62.0, 1070.45),
        (2.0, 64.0, 1069.45),
    ];
    let mut players = Vec::new();
    for (row, height, z) in rows {
        // Further away, so that everyone is above their own picture in front.
        let spread = 0.92 * (camera.position.z - z) / (camera.position.z - rows[0].2);
        for (index, name) in (0..).zip(NAMES) {
            let x = (index as f32 - 5.5) * spread;
            let yaw = PI - row * FRAC_PI_2;
            let walk = if walking {
                Walk::striding((index as f32 * 5.0 / 12.0).fract())
            } else {
                Walk::default()
            };
            let feet = Vec3::new(camera.position.x + x, height, z);
            players.push(Figure::new(PEOPLE.look_of(name), feet, yaw, &walk));
        }
    }
    players
}

/// Some people who talk, and some who walk by.
fn people_in_landscape(on_ground: impl Fn(f32, f32) -> Vec3, camera: &Camera) -> Vec<Figure> {
    // How far ahead of the camera and to its right, where they look, and how far through two
    // steps those who walk are.
    let people = [
        (3.9, -1.25, 1.9, None),
        (4.6, -0.35, 3.6, None),
        (5.6, -1.55, 0.6, None),
        (4.9, 1.75, 2.6, Some(0.12)),
        (8.2, 4.1, 2.2, Some(0.55)),
        (9.0, 0.5, 0.2, Some(0.95)),
        (8.4, -3.9, 5.0, None),
    ];
    let ahead = camera.direction().with_y(0.0).normalize();
    let place = |(away, right, turn, phase): (f32, f32, f32, Option<f32>), name| {
        let at = camera.position + ahead * away + camera.right() * right;
        let walk = phase.map_or(Walk::default(), Walk::striding);
        let look = PEOPLE.look_of(name);
        Figure::new(look, on_ground(at.x, at.z), camera.yaw + turn, &walk)
    };
    (people.into_iter().zip(NAMES))
        .map(|(person, name)| place(person, name))
        .collect()
}

/// Animals on both sides of a person, in front of the camera.
fn animals(on_ground: impl Fn(f32, f32) -> Vec3, camera: &Camera) -> Vec<Figure> {
    let ahead = camera.direction().with_y(0.0).normalize();
    let place = |away: f32, right: f32| {
        let at = camera.position + ahead * away + camera.right() * right;
        on_ground(at.x, at.z)
    };
    let look = PEOPLE.look_of(NAMES[0]);
    let mut figures = vec![Figure::new(
        look,
        place(3.2, 0.0),
        camera.yaw + 2.9,
        &Walk::default(),
    )];
    for (right, turn) in [(-1.2, -2.2), (1.2, 2.2)] {
        let bearing = Bearing {
            size: 1.0,
            turn: 0.0,
            grazing: 0.0,
            phase: 0.0,
            pace: 0.0,
        };
        let feet = place(3.0, right);
        figures.push(Figure::animal(feet, camera.yaw + turn, &bearing));
    }
    // The one on the right was shorn just now.
    let from = place(3.0, 1.2) + Vec3::Y * 0.6;
    figures.extend((0..9).map(|index| flake(from, index, 0.35)));
    figures
}

/// Six animals about 20 blocks in front of the camera. Some graze or walk.
fn herd(on_ground: impl Fn(f32, f32) -> Vec3, camera: &Camera) -> Vec<Figure> {
    // How far ahead of the camera and to its right, where they look, how far the head
    // is down, and how large the steps are.
    let animals = [
        (18.5, -3.2, 1.3, 1.0, 0.0),
        (20.5, -0.8, -1.8, 0.0, 0.0),
        (18.8, 1.2, 1.9, 0.0, 1.0),
        (21.5, 3.4, -1.2, 1.0, 0.0),
        (16.4, 3.3, -1.0, 1.0, 0.0),
        (19.4, 5.2, -2.3, 0.0, 1.0),
    ];
    let ahead = camera.direction().with_y(0.0).normalize();
    let place = |(index, (away, right, turn, grazing, pace)): (u8, (f32, f32, f32, f32, f32))| {
        let at = camera.position + ahead * away + camera.right() * right;
        let other = (f32::from(index) * 0.37).fract();
        let bearing = Bearing {
            size: 0.94 + 0.1 * other,
            turn: other * 1.6 - 0.8,
            grazing,
            phase: other,
            pace,
        };
        let feet = on_ground(at.x, at.z);
        Figure::animal(feet, camera.yaw + turn, &bearing)
    };
    (0..).zip(animals).map(place).collect()
}

/// Where the camera is and which blocks are placed by hand, from a file like
/// `close_scene.toml`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BuiltScene {
    position: Vec3,
    yaw: f32,
    pitch: f32,
    /// The item ID for each letter.
    blocks: HashMap<char, String>,
    fill: Vec<Fill>,
    #[serde(default)]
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

impl BuiltScene {
    fn parse(text: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(text)
    }

    fn camera(&self) -> Camera {
        Camera::new(self.position, self.yaw, self.pitch)
    }

    fn blocks(&self, numbers: &ItemNumbers) -> Result<HashMap<BlockPos, u16>, String> {
        // Such as `door`, or `door east open`.
        let number = |text: &str| {
            let mut words = text.split(' ');
            let id = words.next().unwrap_or_default();
            let mut state = BlockState::of(numbers.number(id).ok_or(format!("no item {id:?}"))?);
            for word in words {
                match word {
                    "south" => state.facing = Facing::South,
                    "east" => state.facing = Facing::East,
                    "north" => state.facing = Facing::North,
                    "west" => state.facing = Facing::West,
                    "open" => state.open = true,
                    _ => return Err(format!("no state {word:?}")),
                }
            }
            Ok(state.value())
        };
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

fn encode_png(pixels: &[u8], width: u32) -> Result<Vec<u8>, png::EncodingError> {
    let height = pixels.len() as u32 / 4 / width;
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(pixels)?;
    writer.finish()?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use game_core::catalog::{ITEMS, Pattern};

    use super::*;

    #[test]
    fn the_built_scenes_use_blocks_that_exist() {
        let mut numbers = ItemNumbers::default();
        let catalog = Catalog::parse(&ITEMS).unwrap();
        numbers.extend(&catalog).unwrap();

        for scene in [CLOSE_SCENE, LINE_UP] {
            let blocks = BuiltScene::parse(scene).unwrap().blocks(&numbers);
            assert!(blocks.unwrap().values().any(|block| *block != AIR));
        }
    }

    /// How long a changed block takes to appear with 120 frames a second, and how long the frames
    /// work on it. The frames are not drawn.
    /// Run it alone, with `cargo test -p game-client -- --ignored --nocapture change_times`.
    #[test]
    #[ignore = "measures how fast changes appear, and needs a graphics device"]
    fn change_times() {
        use clap::Parser;
        use std::time::Instant;

        #[derive(Parser)]
        struct Args {
            #[arg(long)]
            screenshot: bool,
            #[command(flatten)]
            options: Options,
        }
        let args = Args::parse_from(["test", "--screenshot", "--eye"]);
        let mut studio = Studio::new(&args.options).unwrap();
        studio.draw().unwrap();
        let near = studio.camera.position.floor().as_ivec3();
        // The highest block at places around, which are ground and tree tops.
        let mut places = Vec::new();
        for (x, z) in (-24..24).flat_map(|x| (-24..24).map(move |z| (near.x + x, near.z + z))) {
            let top = (0..WORLD_HEIGHT as i32).rev().find_map(|y| {
                let pos = BlockPos::new(x, y, z)?;
                let block = studio.terrain.block(pos).filter(|block| *block != AIR)?;
                Some((pos, block))
            });
            places.extend(top);
        }
        let at_border = |(pos, _): &(BlockPos, u16)| {
            [pos.x(), pos.z()]
                .iter()
                .all(|at| matches!(at % CHUNK_SIZE, 0 | 31))
        };
        let catalog = Catalog::parse(&ITEMS).unwrap();
        let mut numbers = ItemNumbers::default();
        numbers.extend(&catalog).unwrap();
        let is_leaf = |(_, block): &(BlockPos, u16)| {
            let item = numbers.id(*block).and_then(|id| catalog.item(id));
            let look = item.and_then(|item| item.block.as_ref()?.look.as_ref());
            look.is_some_and(|look| look.pattern == Some(Pattern::Leaves))
        };
        let (leaves, ground): (Vec<_>, Vec<_>) = places.iter().copied().partition(is_leaf);
        let corners: Vec<_> = places.iter().copied().filter(at_border).collect();
        let shines = |id: &str| (catalog.item(id)).is_some_and(|item| item.light.is_some());
        let mut entries = numbers.entries();
        let (light, _) = entries.find(|(_, id)| shines(id)).unwrap();
        // In the air above, where they shine furthest.
        let up = |pos: BlockPos| BlockPos::new(pos.x() as i32, pos.y() as i32 + 3, pos.z() as i32);
        let lights: Vec<_> = (corners.iter())
            .filter_map(|(pos, _)| Some((up(*pos)?, light)))
            .collect();
        // Blocks between about 100 lights that stay.
        let lit = (places.iter())
            .filter(|(pos, _)| pos.x() % 5 == 0 && pos.z() % 5 == 0)
            .filter_map(|(pos, _)| up(*pos));
        let lit: Vec<_> = lit.collect();
        let frame = Duration::from_secs(1) / 120;
        for (name, places) in [
            ("ground", ground),
            ("leaves", leaves),
            ("corners", corners.clone()),
            ("lights", lights),
            ("corners near lights", corners),
        ] {
            if name == "corners near lights" {
                println!("{} lights", lit.len());
                for pos in &lit {
                    studio.terrain.set_block(*pos, light);
                }
                studio.draw().unwrap();
            }
            let (mut shown, mut updates) = (Vec::new(), Vec::new());
            let step = (places.len() / 50).max(1);
            for &(pos, block) in places.iter().step_by(step).cycle().take(100) {
                let new = if studio.terrain.block(pos) == Some(AIR) {
                    block
                } else {
                    AIR
                };
                let start = Instant::now();
                studio.terrain.set_block(pos, new);
                loop {
                    let update = Instant::now();
                    let Studio {
                        gpu,
                        terrain,
                        camera,
                        scene,
                        ..
                    } = &mut studio;
                    scene.update(gpu, terrain, camera, 512 * 1024);
                    gpu.queue.submit([]);
                    updates.push(update.elapsed());
                    if terrain.is_complete() {
                        break;
                    }
                    std::thread::sleep(frame.saturating_sub(update.elapsed()));
                }
                shown.push(start.elapsed());
            }
            let show = |what: &str, mut times: Vec<Duration>| {
                times.sort_unstable();
                println!(
                    "{name}: {what} median {:?}, worst {:?}",
                    times[times.len() / 2],
                    times[times.len() - 1]
                );
            };
            show("until all is new", shown);
            show("work in a frame", updates);
        }
    }
}
