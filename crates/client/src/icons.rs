//! Pictures of items for the overlay, drawn like the blocks in the world. An item that is not
//! a block looks like small pieces of a block that gives it.

use game_core::catalog::{Catalog, Item, Look, Pattern};
use glam::{I16Vec3, IVec3, Mat3, Vec3};

use crate::camera::Camera;
use crate::light::Daylight;
use crate::mesh::{self, Looks, MAX_DETAIL, Mesh, Vertex};
use crate::render::{Gpu, Scene};
use crate::world::look_of;

/// Width and height of a picture, twice as many as it has points on the screen.
const SIZE: u32 = 128;
/// The camera is far away, so that cubes look almost flat. Only the middle of what it sees is
/// used, one part of this many.
const ZOOM: u32 = 3;
const DISTANCE: f32 = 4.75;
/// How thick outlines are, in blocks for each block of distance.
const INK_WIDTH: f32 = 0.0105;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// The part of the texture to show.
pub const PART: egui::Rect = egui::Rect {
    min: egui::pos2(1.0 / ZOOM as f32, 1.0 / ZOOM as f32),
    max: egui::pos2(
        (ZOOM - 1) as f32 / ZOOM as f32,
        (ZOOM - 1) as f32 / ZOOM as f32,
    ),
};

/// Where the pieces of a heap are: the middle of the foot, the size and the turn.
const HEAP: [([f32; 3], [f32; 3], f32); 3] = [
    ([-0.27, 0.0, 0.20], [0.62, 0.56, 0.62], 0.35),
    ([0.30, 0.0, -0.06], [0.58, 0.66, 0.58], -0.5),
    ([0.16, 0.0, 0.46], [0.40, 0.36, 0.40], 0.9),
];
const BUNDLE: [([f32; 3], [f32; 3], f32); 3] = [
    ([-0.22, 0.0, -0.18], [0.50, 1.00, 0.50], 0.2),
    ([0.32, 0.0, -0.10], [0.46, 0.80, 0.46], -0.1),
    ([-0.02, 0.0, 0.36], [0.46, 0.58, 0.46], 0.1),
];

/// Draws all items of the catalog, in the same order.
pub fn draw(
    gpu: &Gpu,
    renderer: &mut egui_wgpu::Renderer,
    catalog: &Catalog,
) -> Vec<egui::TextureId> {
    let drawn: Vec<(Look, bool)> = catalog
        .items()
        .iter()
        .map(|item| picture(catalog, item))
        .collect();
    let (looks, materials): (_, Vec<_>) = drawn.iter().map(|(look, _)| look_of(look)).unzip();
    let looks = Looks(looks);
    let mut scene = Scene::new(gpu, FORMAT);
    scene.start_world(gpu, &materials);

    // Any place, but the same for all.
    let origin = IVec3::new(0, 64, 0);
    let place = IVec3::splat(8);
    let middle = (origin + place).as_vec3() + 0.5;
    let mut camera = Camera::new(middle, -0.72, -0.52);
    camera.position -= camera.direction() * DISTANCE;
    let daylight = Daylight::new(Vec3::new(-0.35, 0.8, 0.6).normalize());

    let mut ids = Vec::new();
    for (number, (look, is_whole)) in drawn.iter().enumerate() {
        // Number 0 is air, but `Looks` also uses its look for numbers it does not know.
        let block = if number == 0 { u16::MAX } else { number as u16 };
        let mut meshes = mesh::build(&looks, origin, MAX_DETAIL, |pos| {
            Some(if pos == place { block } else { 0 })
        });
        if !is_whole {
            let pieces = if look.pattern == Pattern::Log {
                &BUNDLE
            } else {
                &HEAP
            };
            let foot = place.as_vec3() + Vec3::new(0.5, 0.08, 0.5);
            meshes = meshes.iter().map(|mesh| heap(mesh, foot, pieces)).collect();
        }
        scene.show_only(gpu, origin, &meshes);

        let size = wgpu::Extent3d {
            width: SIZE * ZOOM,
            height: SIZE * ZOOM,
            depth_or_array_layers: 1,
        };
        // What egui reads must not be converted to linear colors.
        let plain = FORMAT.remove_srgb_suffix();
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("item"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[plain],
        });
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        scene.draw_icon(gpu, &mut encoder, &texture, &camera, &daylight, INK_WIDTH);
        gpu.queue.submit([encoder.finish()]);
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(plain),
            usage: Some(wgpu::TextureUsages::TEXTURE_BINDING),
            ..Default::default()
        });
        ids.push(renderer.register_native_texture(&gpu.device, &view, wgpu::FilterMode::Linear));
    }
    ids
}

/// How to draw an item, and whether as a whole block.
fn picture(catalog: &Catalog, item: &Item) -> (Look, bool) {
    if let Some(block) = &item.block {
        return (block.look.clone().unwrap_or_default(), true);
    }
    let source = catalog.items().iter().find_map(|other| {
        let block = other.block.as_ref()?;
        let gives = &block.dig.as_ref()?.gives;
        gives.contains_key(&item.id).then_some(block.look.as_ref()?)
    });
    match source {
        Some(look) if look.pattern == Pattern::Plant => (look.clone(), true),
        // What sticks out of the block is what it gives.
        Some(Look {
            lumps: Some(lumps), ..
        }) => {
            let look = Look {
                pattern: Pattern::Rock,
                colors: vec![lumps.color],
                rounding: 0.3,
                ..Look::default()
            };
            (look, false)
        }
        Some(look) => {
            let rounding = look.rounding.max(0.28);
            (
                Look {
                    rounding,
                    ..look.clone()
                },
                false,
            )
        }
        None => (Look::default(), false),
    }
}

/// Several smaller copies of a block around the middle of its foot.
fn heap(mesh: &Mesh, foot: Vec3, pieces: &[([f32; 3], [f32; 3], f32)]) -> Mesh {
    let mut all = Mesh::default();
    for &(at, size, turn) in pieces {
        let (at, size, turn) = (
            Vec3::from(at),
            Vec3::from(size),
            Mat3::from_rotation_y(turn),
        );
        let first = all.vertices.len() as u16;
        all.indices
            .extend(mesh.indices.iter().map(|index| first + index));
        all.vertices.extend(mesh.vertices.iter().map(|vertex| {
            let from = I16Vec3::from(vertex.position).as_vec3() / Vertex::STEPS - foot;
            let to = foot + at + turn * (from * size);
            let [x, y, z, light] = vertex.normal;
            let normal = turn * (Vec3::new(x.into(), y.into(), z.into()) / size).normalize();
            let normal = (normal * 127.0).as_ivec3();
            let mut moved = *vertex;
            moved.position = (to * Vertex::STEPS).as_i16vec3().to_array();
            moved.normal = [normal.x as i8, normal.y as i8, normal.z as i8, light];
            moved
        }));
    }
    all
}
