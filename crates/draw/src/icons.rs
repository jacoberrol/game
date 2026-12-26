//! Pictures of items, drawn like the blocks in the world. An item that is not
//! a block looks like small pieces of a block that gives it.

use std::f32::consts::TAU;

use game_core::catalog::{Catalog, Item, Look, Pattern};
use glam::{I16Vec3, IVec3, Mat3, Vec2, Vec3};

use crate::camera::Camera;
use crate::looks::{Material, colored_look, look_of};
use crate::mesh::{self, Looks, MAX_DETAIL, Mesh, Shape, Vertex};
use crate::render::{Gpu, Picture, PictureView, Scene};

/// Width and height of a picture in pixels. Enough for screens with two pixels per point.
const SIZE: u32 = 128;
/// How many pictures are next to each other.
const COLUMNS: u32 = 8;

/// The chunk that the meshes are in, and the place of the block there. Any will do, but the
/// patterns depend on it.
const ORIGIN: IVec3 = IVec3::new(0, 64, 0);
const PLACE: IVec3 = IVec3::splat(8);
/// From far away and zoomed in, so that cubes look almost flat.
const DISTANCE: f32 = 4.75;
const ZOOM: f32 = 3.0;

/// The middle of the foot of a piece, its size, and how far it is turned.
type Placed = ([f32; 3], [f32; 3], f32);

/// Pieces that lie on a heap.
const HEAP: [Placed; 3] = [
    ([-0.27, 0.08, 0.20], [0.62, 0.56, 0.62], 0.35),
    ([0.30, 0.08, -0.06], [0.58, 0.66, 0.58], -0.5),
    ([0.16, 0.08, 0.46], [0.40, 0.36, 0.40], 0.9),
];
/// Pieces that stand next to each other.
const BUNDLE: [Placed; 3] = [
    ([-0.22, 0.08, -0.18], [0.50, 1.00, 0.50], 0.2),
    ([0.32, 0.08, -0.10], [0.46, 0.80, 0.46], -0.1),
    ([-0.02, 0.08, 0.36], [0.46, 0.58, 0.46], 0.1),
];
/// One small thing, for an item that nothing says anything about.
const PARCEL: [Placed; 1] = [([0.0, 0.0, 0.0], [0.72, 0.62, 0.72], 0.25)];
const WHOLE: [Placed; 1] = [([0.0, 0.0, 0.0], [1.0; 3], 0.0)];
/// What is behind the panes of glass. A little smaller, so that all of the glass is in front.
const INSIDE: [Placed; 1] = [([0.0, 0.02, 0.0], [0.96; 3], 0.0)];

/// Two blocks high, so smaller, and turned to show the front.
const DOOR: [Placed; 1] = [([-0.13, -0.31, -0.26], [0.72; 3], 0.45)];
const LADDER: [Placed; 1] = [([0.04, -0.36, 0.15], [0.72; 3], 0.45)];

/// Draws the pictures of all items of a catalog into one texture, with the pipelines of the scene.
pub fn draw_items(gpu: &Gpu, scene: &Scene, catalog: &Catalog) -> wgpu::TextureView {
    let items = catalog.items();
    let (meshes, materials) = meshes_of(catalog, items);
    let pictures = (0..).zip(meshes).map(|(number, meshes)| Picture {
        corner: place(number).map(|pictures| pictures * SIZE),
        meshes,
    });
    let pictures: Vec<_> = pictures.collect();

    let format = scene.format();
    // What the overlay reads must not be converted to linear colors.
    let plain = format.remove_srgb_suffix();
    let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("items"),
        size: wgpu::Extent3d {
            width: SIZE * COLUMNS,
            height: SIZE * rows(items),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[plain],
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    let view = view(SIZE, 0.0);
    scene.draw_pictures(gpu, &mut encoder, &texture, &materials, &view, &pictures);
    gpu.queue.submit([encoder.finish()]);
    texture.create_view(&wgpu::TextureViewDescriptor {
        format: Some(plain),
        usage: Some(wgpu::TextureUsages::TEXTURE_BINDING),
        ..Default::default()
    })
}

/// One item from close up, as in its picture, but it can turn.
pub struct Model {
    picture: Picture,
    materials: Vec<Material>,
    zoom: f32,
}

impl Model {
    /// The item must be in the catalog.
    pub fn new(catalog: &Catalog, item: &Item) -> Self {
        let (mut meshes, materials) = meshes_of(catalog, std::slice::from_ref(item));
        let picture = Picture {
            corner: [0; 2],
            meshes: meshes.pop().unwrap_or_default(),
        };
        // Leaves stick out of their block. A little room is for the outline.
        let zoom = ZOOM * (0.96 / reach(&picture.meshes)).min(1.0);
        Self {
            picture,
            materials,
            zoom,
        }
    }

    /// Replaces everything in `target` with the item in the middle, turned to the left by an angle
    /// in radians. `around` is the color of what is around it.
    pub fn draw(
        &mut self,
        gpu: &Gpu,
        scene: &Scene,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::Texture,
        turn: f32,
        around: wgpu::Color,
    ) {
        let (width, height) = (target.width(), target.height());
        // Leaves room for text above and below.
        let size = width.min(height) * 7 / 10;
        self.picture.corner = [(width - size) / 2, (height - size) / 2];
        let pictures = std::slice::from_ref(&self.picture);
        let view = PictureView {
            // Thinner than in small pictures.
            ink_width: 0.006,
            zoom: self.zoom,
            around,
            ..view(size, turn)
        };
        scene.draw_pictures(gpu, encoder, target, &self.materials, &view, pictures);
    }
}

/// The meshes of each of the items, and the materials of all of them.
fn meshes_of(catalog: &Catalog, items: &[Item]) -> (Vec<Vec<Mesh>>, Vec<Material>) {
    // The first look is for unknown numbers, and number 0 is air.
    let mut looks = vec![Look::default()];
    let layers: Vec<Vec<_>> = (items.iter())
        .map(|item| {
            (layers(catalog, item).into_iter())
                .map(|(look, pieces)| {
                    looks.push(look);
                    (looks.len() as u16 - 1, pieces)
                })
                .collect()
        })
        .collect();
    let (shapes, materials) = looks.iter().map(look_of).unzip();
    let shapes = Looks(shapes);
    let meshes = layers.into_iter().map(|layers| {
        let meshes = layers.into_iter().flat_map(|(block, pieces)| {
            // They look like themselves only from two blocks on.
            let is_tall = matches!(shapes.shape(block), Some(Shape::Door | Shape::Ladder));
            let only = |pos| {
                let is_here = pos == PLACE || is_tall && pos == PLACE + IVec3::Y;
                Some(if is_here { block } else { 0 })
            };
            let meshes = mesh::build(&shapes, ORIGIN, MAX_DETAIL, only);
            meshes.into_iter().map(|mesh| arrange(&mesh, pieces))
        });
        meshes.collect()
    });
    (meshes.collect(), materials)
}

/// How far the meshes reach from the middle of their picture while they turn around once. The
/// border is at 1.
fn reach(meshes: &[Mesh]) -> f32 {
    let vertices = || meshes.iter().flat_map(|mesh| &mesh.vertices);
    let reach = (0..32).flat_map(|step| {
        let to_picture = view(SIZE, step as f32 / 32.0 * TAU)
            .camera
            .view_projection(1.0);
        vertices().map(move |vertex| {
            let position = I16Vec3::from(vertex.position).as_vec3() / Vertex::STEPS;
            let place = to_picture.project_point3(ORIGIN.as_vec3() + position);
            place.truncate().abs().max_element() * ZOOM
        })
    });
    reach.fold(0.0, f32::max)
}

/// How to look at an item that is turned to the left. The camera and the sun go around it instead.
fn view(size: u32, turn: f32) -> PictureView {
    let mut camera = Camera::new((ORIGIN + PLACE).as_vec3() + 0.5, turn - 0.72, -0.52);
    camera.position -= camera.direction() * DISTANCE;
    PictureView {
        origin: ORIGIN,
        camera,
        zoom: ZOOM,
        sun: Mat3::from_rotation_y(-turn) * Vec3::new(-0.35, 0.8, 0.6).normalize(),
        ink_width: 0.0105,
        size,
        around: wgpu::Color::TRANSPARENT,
    }
}

fn rows(items: &[Item]) -> u32 {
    (items.len() as u32).div_ceil(COLUMNS).max(1)
}

/// The column and row of a picture.
fn place(number: u32) -> [u32; 2] {
    [number % COLUMNS, number / COLUMNS]
}

/// The upper left and the lower right corner of a picture, as parts of the texture. `number` is the
/// place of the item in the catalog.
pub fn item_corners(items: &[Item], number: u32) -> [Vec2; 2] {
    let size = Vec2::new(1.0 / COLUMNS as f32, 1.0 / rows(items) as f32);
    let [column, row] = place(number);
    let corner = Vec2::new(column as f32 * size.x, row as f32 * size.y);
    // Without the outermost pixels, where the picture next to it would shine through.
    let border = size / SIZE as f32;
    [corner + border, corner + size - border]
}

/// What to draw for an item: blocks, and which pieces to make of each.
fn layers(catalog: &Catalog, item: &Item) -> Vec<(Look, &'static [Placed])> {
    if let Some(block) = &item.block {
        let look = colored_look(block.look.as_ref(), &item.id);
        if look.pattern == Pattern::Door {
            return vec![(look, &DOOR)];
        }
        if look.pattern == Pattern::Ladder {
            return vec![(look, &LADDER)];
        }
        if look.pattern != Pattern::Glass {
            return vec![(look, &WHOLE)];
        }
        // Clear glass would hardly show on paper. The panes get their own color, only deeper.
        let behind = look.colors[0]
            .0
            .map(|channel| (f32::from(channel) * 0.72) as u8);
        let behind = Look {
            pattern: Pattern::Plain,
            colors: vec![game_core::catalog::Color(behind); 3],
            rounding: look.rounding,
            ..Look::default()
        };
        return vec![(behind, &INSIDE), (look, &WHOLE)];
    }

    let source = catalog.items().iter().find_map(|other| {
        let block = other.block.as_ref()?;
        let gives = &block.dig.as_ref()?.gives;
        let look = || colored_look(block.look.as_ref(), &other.id);
        gives.contains_key(&item.id).then(look)
    });
    let Some(look) = source else {
        let look = Look {
            rounding: 0.2,
            ..colored_look(None, &item.id)
        };
        return vec![(look, &PARCEL)];
    };
    if let Some(lumps) = look.lumps {
        // What sticks out of the block is what it gives.
        let look = Look {
            pattern: Pattern::Rock,
            colors: vec![lumps.color],
            rounding: 0.3,
            ..Look::default()
        };
        return vec![(look, &HEAP)];
    }
    let pieces: &[Placed] = match look.pattern {
        Pattern::Plant => &WHOLE,
        Pattern::Log => &BUNDLE,
        _ => &HEAP,
    };
    let rounding = look.rounding.max(0.28);
    vec![(Look { rounding, ..look }, pieces)]
}

/// Copies of a block around the middle of its foot.
fn arrange(mesh: &Mesh, pieces: &[Placed]) -> Mesh {
    let foot = PLACE.as_vec3() + Vec3::new(0.5, 0.0, 0.5);
    let mut all = Mesh::default();
    for &(at, size, turn) in pieces {
        let (at, size, turn) = (
            Vec3::from(at),
            Vec3::from(size),
            Mat3::from_rotation_y(turn),
        );
        let first = all.vertices.len() as u16;
        (all.indices).extend(mesh.indices.iter().map(|index| first + index));
        (all.glass).extend(mesh.glass.iter().map(|index| first + index));
        all.vertices.extend(mesh.vertices.iter().map(|vertex| {
            let from = I16Vec3::from(vertex.position).as_vec3() / Vertex::STEPS - foot;
            let to = foot + at + turn * (from * size);
            let [x, y, z, light] = vertex.normal;
            let normal =
                turn * (Vec3::new(x.into(), y.into(), z.into()) / size).normalize_or_zero();
            let [x, y, z] = (normal * 127.0).to_array().map(|part| part.round() as i8);
            let mut moved = *vertex;
            moved.position = (to * Vertex::STEPS).round().as_i16vec3().to_array();
            moved.normal = [x, y, z, light];
            moved
        }));
    }
    all
}

#[cfg(test)]
mod tests {
    use game_core::catalog::ITEMS;

    use super::*;

    #[test]
    fn items_fit_in_the_window_while_they_turn() {
        let catalog = Catalog::parse(&ITEMS).unwrap();
        for item in catalog.items() {
            let model = Model::new(&catalog, item);
            let reach = reach(&model.picture.meshes) * model.zoom / ZOOM;
            assert!(reach <= 0.97, "{} reaches to {reach}", item.id);
        }
    }

    #[test]
    fn every_item_has_a_picture_of_its_own() {
        let catalog = Catalog::parse(&ITEMS).unwrap();
        let pictures: Vec<_> = (catalog.items().iter())
            .map(|item| (&item.id, format!("{:?}", layers(&catalog, item))))
            .collect();
        for (index, (id, picture)) in pictures.iter().enumerate() {
            for (other, there) in &pictures[..index] {
                assert_ne!(picture, there, "{id} and {other}");
            }
        }
    }
}
