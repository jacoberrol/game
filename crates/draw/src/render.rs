//! Draws the terrain and players. Used by both the window and `--screenshot`.
//!
//! First come the shadow maps, as seen from the sun. Then, in one pass with antialiasing: all
//! that is solid, the sky, the outlines, and glass from far to near. Outlines are the back of
//! the same triangles, moved outwards a little, so that they stick out behind the front.

use std::collections::{HashMap, VecDeque};
use std::error::Error;
use std::fmt::Display;
use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use game_core::catalog::MAX_LIGHT;
use game_core::{CHUNK_SIZE, WORLD_HEIGHT};
use glam::{IVec3, Mat4, Vec3, Vec4};
use wgpu::util::{BufferInitDescriptor, DeviceExt};

use crate::body::Corner;
use crate::camera::Camera;
use crate::figure::{Figure, Placed, Shape};
use crate::glow::{self, BRICK, Brick, INDEX_HEIGHT, INDEX_WIDTH, PADDED_BRICK, Slots};
use crate::highlight::{self, Highlight};
use crate::light::{
    Daylight, SHADOW_REACH, SHADOW_SIZE, ShadowSteps, shadow_center, shadow_projection,
    shadow_region,
};
use crate::looks::Material;
use crate::mesh::{Mesh, Vertex};
use crate::region::Region;
use crate::shaders::Source;
use crate::terrain::{self, ChunkMesh, Column, ColumnMesh, Terrain, VIEW_DISTANCE};

/// Also for the shadow maps. With 16 bits, they would take half the memory, but small shadows
/// on people and dark edges of walls get ragged.
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// How many places in each pixel are looked at, for smooth edges.
const SAMPLES: u32 = 4;
/// A sharp and a wide map for the new direction, and both for the old one.
const SHADOW_MAPS: usize = 4;

/// Nearer than this, people have the finer shape, in blocks.
const FINE_DISTANCE: f32 = 12.0;
/// How much detail the simpler shape has.
const SIMPLE: f32 = 0.5;

/// How far outlines stick out at most, in blocks. Those far away are the widest.
const OUTLINE_REACH: f32 = 0.5;
/// The part of the view distance from where outlines cannot be seen. Also for the shaders.
const OUTLINE_END: f32 = 0.95;

/// Starts the graphics. On Windows, it uses DirectX 12, which is what the tests there use, unless no
/// graphics card supports it. The shader compiler DXC is part of the program. FXC, which is part of
/// Windows, can take more than a minute, but also works with old drivers. `WGPU_BACKEND` and
/// `WGPU_DX12_COMPILER` choose something else.
pub fn instance(descriptor: wgpu::InstanceDescriptor) -> wgpu::Instance {
    let all = descriptor.backends;
    let compilers = [
        wgpu::Dx12Compiler::default().with_env(),
        wgpu::Dx12Compiler::Fxc,
    ];
    let mut tries = Vec::new();
    if cfg!(windows) {
        for (backends, needs_card) in [(all & wgpu::Backends::DX12, true), (all, false)] {
            tries.extend(compilers.clone().map(|it| (backends, needs_card, it)));
        }
    }
    for (backends, needs_card, compiler) in tries {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
        descriptor.backends = backends;
        descriptor.backend_options.dx12.shader_compiler = compiler;
        let instance = wgpu::Instance::new(descriptor);
        // It has none if the compiler cannot start, or if it does not fit the driver. Windows
        // itself has one that draws on the processor.
        let adapters = pollster::block_on(instance.enumerate_adapters(backends));
        let is_card =
            |adapter: &wgpu::Adapter| adapter.get_info().device_type != wgpu::DeviceType::Cpu;
        if adapters
            .iter()
            .any(|adapter| !needs_card || is_card(adapter))
        {
            return instance;
        }
    }
    wgpu::Instance::new(descriptor)
}

/// What to tell a player whose computer has no graphics that the game can use.
pub fn cannot_draw(details: impl Display) -> String {
    let needed = if cfg!(windows) {
        " It needs DirectX 12. An update of Windows or of the driver for the graphics card can help."
    } else {
        ""
    };
    format!("The game found no graphics device that it can use.{needed} ({details})")
}

/// An open graphics device.
pub struct Gpu {
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

impl Gpu {
    /// Opens a device, one that can draw to `surface` if given.
    pub fn open(
        instance: &wgpu::Instance,
        surface: Option<&wgpu::Surface>,
    ) -> Result<Self, Box<dyn Error>> {
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: surface,
            ..Default::default()
        }))
        .map_err(cannot_draw)?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))
            .map_err(|error| format!("cannot open the graphics device: {error}"))?;
        Ok(Self {
            adapter,
            device,
            queue,
        })
    }
}

/// Values for the shaders that change every frame. See `common.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct View {
    view_projection: Mat4,
    inverse: Mat4,
    shadow: [Mat4; SHADOW_MAPS],
    camera: Vec4,
    sun: Vec4,
    sunlit: Vec4,
    shade: Vec4,
    above: Vec4,
    haze: Vec4,
    horizon: Vec4,
    zenith: Vec4,
    glow: Vec4,
    sun_color: Vec4,
    cloud: Vec4,
    cloud_foot: Vec4,
}

impl View {
    fn new(
        from_camera: Mat4,
        camera: Vec4,
        daylight: &Daylight,
        shadow: [Mat4; SHADOW_MAPS],
        part: f32,
    ) -> Self {
        let colors = &daylight.colors;
        Self {
            view_projection: from_camera,
            inverse: from_camera.inverse(),
            shadow,
            camera,
            sun: daylight.direction.extend(VIEW_DISTANCE),
            sunlit: (colors.shade.lerp(colors.sunlit, daylight.direct)).extend(part),
            shade: colors.shade.extend(daylight.direct),
            above: colors.above.extend(0.0),
            haze: colors.haze.extend(colors.ink),
            horizon: colors.horizon.extend(colors.stars),
            zenith: colors.zenith.extend(0.0),
            glow: colors.glow.extend(colors.glow_part),
            sun_color: colors.sun.extend(0.0),
            cloud: colors.cloud.extend(0.0),
            cloud_foot: colors.cloud_foot.extend(0.0),
        }
    }
}

/// How to look at the things in small pictures. See [`Scene::draw_pictures`].
pub struct PictureView {
    /// The lowest corner of the chunk that the meshes are in.
    pub origin: IVec3,
    pub camera: Camera,
    /// How many times larger things are than for a player.
    pub zoom: f32,
    pub sun: Vec3,
    /// How thick outlines are at least, in blocks for each block of distance.
    pub ink_width: f32,
    /// Width and height of a picture in pixels.
    pub size: u32,
    /// The color of what is around the things.
    pub around: wgpu::Color,
}

impl PictureView {
    fn view(&self) -> View {
        let turned = Camera::new(Vec3::ZERO, self.camera.yaw, self.camera.pitch);
        let zoom = Mat4::from_scale(Vec3::new(self.zoom, self.zoom, 1.0));
        // Everything is far outside of the shadow maps, and so in the sun.
        let outside = Mat4::from_translation(Vec3::splat(1e4));
        View::new(
            zoom * turned.view_projection(1.0),
            self.camera.position.extend(self.ink_width),
            &Daylight::new(self.sun),
            [outside; SHADOW_MAPS],
            1.0,
        )
    }
}

/// One of the pictures in a texture.
pub struct Picture {
    /// Where its upper left corner is, in pixels.
    pub corner: [u32; 2],
    pub meshes: Vec<Mesh>,
}

/// The first part of a [`Piece`]'s buffer, its position as 4 numbers. Then come its vertices
/// and its indices.
const ORIGIN_SIZE: u64 = size_of::<Vec4>() as u64;

/// Part of a chunk, or all of it, that can be drawn.
struct Piece {
    /// The lowest corner of the chunk.
    origin: Vec3,
    /// The lowest and the highest corner of what there is to draw.
    bounds: [Vec3; 2],
    buffer: wgpu::Buffer,
    /// Where the indices start in the buffer.
    indices: u64,
    /// The first indices are of what is solid, and the others of glass.
    solid_count: u32,
    index_count: u32,
}

impl Piece {
    fn new(device: &wgpu::Device, origin: IVec3, mesh: &Mesh) -> Self {
        let origin = origin.as_vec3();
        let position = origin.extend(0.0);
        let vertices: &[u8] = bytemuck::cast_slice(&mesh.vertices);
        let contents: [&[u8]; 4] = [
            bytemuck::bytes_of(&position),
            vertices,
            bytemuck::cast_slice(&mesh.indices),
            bytemuck::cast_slice(&mesh.glass),
        ];
        let size: usize = contents.iter().map(|part| part.len()).sum();
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("chunk"),
            size: (size as u64).next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT),
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::INDEX,
            mapped_at_creation: true,
        });
        // Each part goes straight to its place, without a joined copy.
        let mut mapped = (buffer.get_mapped_range_mut(..)).expect("a new buffer is mapped");
        let mut start = 0;
        for part in contents {
            let end = start + part.len();
            mapped.slice(start..end).copy_from_slice(part);
            start = end;
        }
        drop(mapped);
        buffer.unmap();
        Self {
            origin,
            bounds: mesh.bounds().map(|corner| origin + corner),
            buffer,
            indices: ORIGIN_SIZE + vertices.len() as u64,
            solid_count: mesh.indices.len() as u32,
            index_count: (mesh.indices.len() + mesh.glass.len()) as u32,
        }
    }

    fn draw(&self, pass: &mut wgpu::RenderPass, indices: Range<u32>) {
        if !indices.is_empty() {
            let buffer = &self.buffer;
            pass.set_vertex_buffer(0, buffer.slice(..ORIGIN_SIZE));
            pass.set_vertex_buffer(1, buffer.slice(ORIGIN_SIZE..self.indices));
            pass.set_index_buffer(buffer.slice(self.indices..), wgpu::IndexFormat::Uint16);
            pass.draw_indexed(indices, 0, 0..1);
        }
    }

    /// The middle of the chunk sideways, at the height of the highest vertex.
    fn top(&self) -> Vec3 {
        let middle = self.origin + CHUNK_SIZE as f32 / 2.0;
        middle.with_y(self.bounds[1].y)
    }

    /// Always the same order for pieces that are equally far away.
    fn key(&self) -> [i32; 3] {
        self.origin.as_ivec3().to_array()
    }

    fn solid(&self) -> Range<u32> {
        0..self.solid_count
    }

    fn glass(&self) -> Range<u32> {
        self.solid_count..self.index_count
    }
}

/// A column of which some pieces are on the graphics device and others are not yet.
struct Upload {
    column: Column,
    waiting: VecDeque<(IVec3, Mesh)>,
    glow: Vec<Brick>,
    done: Vec<Piece>,
}

/// How to draw one kind of thing at each stage of a frame.
struct Pipelines {
    shadow: wgpu::RenderPipeline,
    solid: wgpu::RenderPipeline,
    outline: wgpu::RenderPipeline,
}

impl Pipelines {
    fn new(create: impl Fn(Stage) -> wgpu::RenderPipeline) -> Self {
        Self {
            shadow: create(Stage::Shadow),
            solid: create(Stage::Solid),
            outline: create(Stage::Outline),
        }
    }
}

/// The triangles of one person, or of all animals that look the same.
struct Body {
    corners: wgpu::Buffer,
    indices: wgpu::Buffer,
    index_count: u32,
}

impl Body {
    fn new(device: &wgpu::Device, shape: Shape, detail: f32) -> Self {
        let (corners, indices) = shape.mesh(detail);
        let buffer = |contents: &[u8], usage| {
            device.create_buffer_init(&BufferInitDescriptor {
                label: Some("player"),
                contents,
                usage,
            })
        };
        Self {
            corners: buffer(bytemuck::cast_slice(&corners), wgpu::BufferUsages::VERTEX),
            indices: buffer(bytemuck::cast_slice(&indices), wgpu::BufferUsages::INDEX),
            index_count: indices.len() as u32,
        }
    }
}

/// The people in one frame.
struct People<'a> {
    figures: &'a [Figure],
    /// For each figure, the simpler and the finer shape.
    bodies: Vec<&'a [Body; 2]>,
    /// Where each figure is and its pose.
    group: wgpu::BindGroup,
}

impl People<'_> {
    /// Draws who is at least partly in `region`. `is_fine` chooses the shape.
    fn draw(
        &self,
        pass: &mut wgpu::RenderPass,
        pipeline: &wgpu::RenderPipeline,
        region: &Region,
        is_fine: impl Fn(&Figure) -> Option<bool>,
    ) {
        pass.set_pipeline(pipeline);
        pass.set_bind_group(3, &self.group, &[]);
        for ((number, figure), bodies) in (0..).zip(self.figures).zip(&self.bodies) {
            if let Some(is_fine) = is_fine(figure)
                && region.touches(figure.bounds())
            {
                let body = &bodies[usize::from(is_fine)];
                pass.set_vertex_buffer(0, body.corners.slice(..));
                pass.set_index_buffer(body.indices.slice(..), wgpu::IndexFormat::Uint16);
                pass.draw_indexed(0..body.index_count, 0, number..number + 1);
            }
        }
    }
}

/// A part of the shadow texture that can be drawn to.
struct ShadowMap {
    view: wgpu::TextureView,
    projection: wgpu::Buffer,
    projection_group: wgpu::BindGroup,
}

/// How many cubes of light are next to each other in a page along x and y, and along z.
const GLOW_ROW: u32 = 8;
const GLOW_LAYERS: u32 = 16;
/// The cubes of light in a page.
const GLOW_PAGE: u32 = GLOW_ROW * GLOW_ROW * GLOW_LAYERS;
/// Most pages, the same as in `common.wgsl`. Together, they have room for almost all land in
/// view, up to the sky.
const GLOW_PAGES: usize = 8;

/// Lets tests read back the light on the graphics device.
const READ_IN_TESTS: (wgpu::BufferUsages, wgpu::TextureUsages) = if cfg!(test) {
    (wgpu::BufferUsages::COPY_SRC, wgpu::TextureUsages::COPY_SRC)
} else {
    (wgpu::BufferUsages::empty(), wgpu::TextureUsages::empty())
};

/// The light of blocks on the graphics device. New pages are added without touching those before,
/// so that this never takes long.
struct GlowMap {
    slots: Slots,
    index: wgpu::Buffer,
    pages: Vec<wgpu::TextureView>,
    textures: Vec<wgpu::Texture>,
    /// In place of pages that are not needed yet.
    empty: wgpu::TextureView,
    sampler: wgpu::Sampler,
}

impl GlowMap {
    fn new(device: &wgpu::Device) -> Self {
        let slots = Slots::new(GLOW_PAGE * GLOW_PAGES as u32);
        Self {
            index: device.create_buffer_init(&BufferInitDescriptor {
                label: Some("glow index"),
                contents: bytemuck::cast_slice(slots.index()),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | READ_IN_TESTS.0,
            }),
            slots,
            pages: Vec::new(),
            textures: Vec::new(),
            empty: create_glow_texture(device, [1; 3]).create_view(&Default::default()),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
        }
    }

    /// Replaces the light in a chunk. Returns whether there is a new page. When all are full, the
    /// rest stays dark.
    fn replace(&mut self, gpu: &Gpu, chunk: IVec3, bricks: &[&Brick]) -> bool {
        let slots = self.slots.replace(chunk, bricks, |at, value| {
            (gpu.queue).write_buffer(&self.index, 4 * at as u64, bytemuck::bytes_of(&value));
        });
        let before = self.pages.len();
        let size = PADDED_BRICK as u32;
        for (brick, slot) in bricks.iter().zip(slots) {
            let Some(slot) = slot else { continue };
            let page = (slot / GLOW_PAGE) as usize;
            while self.textures.len() <= page {
                let blocks = [GLOW_ROW, GLOW_ROW, GLOW_LAYERS].map(|bricks| bricks * size);
                let texture = create_glow_texture(&gpu.device, blocks);
                self.pages.push(texture.create_view(&Default::default()));
                self.textures.push(texture);
            }
            let slot = slot % GLOW_PAGE;
            gpu.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    origin: wgpu::Origin3d {
                        x: slot % GLOW_ROW * size,
                        y: slot / GLOW_ROW % GLOW_ROW * size,
                        z: slot / GLOW_ROW.pow(2) * size,
                    },
                    ..self.textures[page].as_image_copy()
                },
                bytemuck::cast_slice(&brick.texels),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(size * 2),
                    rows_per_image: Some(size),
                },
                wgpu::Extent3d {
                    width: size,
                    height: size,
                    depth_or_array_layers: size,
                },
            );
        }
        self.pages.len() > before
    }
}

fn create_glow_texture(device: &wgpu::Device, [x, y, z]: [u32; 3]) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("glow"),
        size: wgpu::Extent3d {
            width: x,
            height: y,
            depth_or_array_layers: z,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rg8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | READ_IN_TESTS.1,
        view_formats: &[],
    })
}

/// The graphics resources of the terrain and players, for one color format.
pub struct Scene {
    format: wgpu::TextureFormat,
    blocks: Pipelines,
    /// The parts of glass that cannot be seen through, and then the others.
    glass: [wgpu::RenderPipeline; 2],
    players: Pipelines,
    figure_layout: wgpu::BindGroupLayout,
    /// The simpler and the finer shape of everyone in the last frame.
    bodies: HashMap<Shape, [Body; 2]>,
    sky: wgpu::RenderPipeline,
    highlight: wgpu::RenderPipeline,
    /// Set to show which block the player looks at.
    pub highlighted: Option<Highlight>,
    view: wgpu::Buffer,
    view_layout: wgpu::BindGroupLayout,
    materials: wgpu::Buffer,
    glow: GlowMap,
    /// The view, the light of blocks and the materials.
    view_group: wgpu::BindGroup,
    shadow_maps: Vec<ShadowMap>,
    shadow_group: wgpu::BindGroup,
    /// Set while the sun throws shadows.
    shadow_steps: Option<ShadowSteps>,
    /// Color and depth of the pass with antialiasing. Set by the first draw.
    targets: Option<[wgpu::Texture; 2]>,
    columns: HashMap<Column, Vec<Piece>>,
    /// The next column to draw. An earlier one at the same place is drawn until then.
    upload: Option<Upload>,
}

impl Scene {
    /// An empty scene. `format` must be sRGB, because the shader works with linear colors.
    pub fn new(gpu: &Gpu, format: wgpu::TextureFormat) -> Self {
        let device = &gpu.device;
        let both = wgpu::ShaderStages::VERTEX_FRAGMENT;
        let buffer = |ty| wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let uniform = buffer(wgpu::BufferBindingType::Uniform);
        let page = wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D3,
            multisampled: false,
        };
        let storage = buffer(wgpu::BufferBindingType::Storage { read_only: true });
        let sampler = wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering);
        let mut view_types = vec![uniform, storage, storage, sampler];
        view_types.extend([page; GLOW_PAGES]);
        let view_layout = create_layout(device, both, &view_types);
        let shadow_layout = create_layout(
            device,
            wgpu::ShaderStages::FRAGMENT,
            &[
                wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                    multisampled: false,
                },
                wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
            ],
        );
        let projection_layout = create_layout(device, wgpu::ShaderStages::VERTEX, &[uniform]);
        let figure_layout = create_layout(
            device,
            wgpu::ShaderStages::VERTEX,
            &[buffer(wgpu::BufferBindingType::Storage { read_only: true })],
        );
        // Shadow maps cannot be read while they are drawn.
        let to_shadow = [Some(&view_layout), None, Some(&projection_layout)];
        let to_scene = [Some(&view_layout), Some(&shadow_layout), None];
        let with_figures = |[a, b, c]: [_; 3]| [a, b, c, Some(&figure_layout)];
        let pipeline_layout = |groups: &[Option<&wgpu::BindGroupLayout>]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("scene"),
                bind_group_layouts: groups,
                immediate_size: 0,
            })
        };
        let player_layouts =
            [to_shadow, to_scene].map(|groups| pipeline_layout(&with_figures(groups)));
        let layouts = [&to_shadow[..], &to_scene[..2]].map(pipeline_layout);

        let chunk_buffers = [
            Some(wgpu::VertexBufferLayout {
                array_stride: ORIGIN_SIZE,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3],
            }),
            Some(wgpu::VertexBufferLayout {
                array_stride: size_of::<Vertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![
                    1 => Sint16x4, 2 => Snorm8x4, 3 => Uint32, 4 => Unorm8x4
                ],
            }),
        ];
        let player_buffers = [Some(wgpu::VertexBufferLayout {
            array_stride: size_of::<Corner>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![
                0 => Float32x3, 1 => Float32x3, 2 => Float32x3, 3 => Unorm16x4,
                4 => Unorm16x4, 5 => Uint8x4, 6 => Unorm8x4, 7 => Uint32
            ],
        })];
        let [block_shader, player_shader, sky_shader, highlight_shader] =
            sources().map(|source| create_shader(device, &source));
        let highlight_buffers = [Some(wgpu::VertexBufferLayout {
            array_stride: size_of::<highlight::Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &highlight::Vertex::ATTRIBUTES,
        })];
        let for_blocks = |stage| {
            create_pipeline(
                device,
                format,
                &layouts,
                &block_shader,
                &chunk_buffers,
                stage,
            )
        };
        let for_players = |stage| {
            create_pipeline(
                device,
                format,
                &player_layouts,
                &player_shader,
                &player_buffers,
                stage,
            )
        };

        let view = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("view"),
            size: size_of::<View>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shadow maps"),
            size: wgpu::Extent3d {
                width: SHADOW_SIZE,
                height: SHADOW_SIZE,
                depth_or_array_layers: SHADOW_MAPS as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let shadow_maps = (0..SHADOW_MAPS as u32).map(|layer| {
            let projection = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("shadow projection"),
                size: size_of::<Mat4>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            ShadowMap {
                view: texture.create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_array_layer: layer,
                    array_layer_count: Some(1),
                    ..Default::default()
                }),
                projection_group: create_group(
                    device,
                    &projection_layout,
                    &[projection.as_entire_binding()],
                ),
                projection,
            }
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let materials = create_materials(device, &[Material::zeroed()]);
        let glow = GlowMap::new(device);
        Self {
            format,
            blocks: Pipelines::new(for_blocks),
            glass: [Stage::Frame, Stage::Glass].map(for_blocks),
            players: Pipelines::new(for_players),
            figure_layout,
            bodies: HashMap::new(),
            sky: create_pipeline(device, format, &layouts, &sky_shader, &[], Stage::Solid),
            highlight: create_pipeline(
                device,
                format,
                &layouts,
                &highlight_shader,
                &highlight_buffers,
                Stage::Glass,
            ),
            highlighted: None,
            view_group: create_view_group(device, &view_layout, &view, &materials, &glow),
            view_layout,
            materials,
            glow,
            view,
            shadow_maps: shadow_maps.collect(),
            shadow_group: create_group(
                device,
                &shadow_layout,
                &[
                    wgpu::BindingResource::TextureView(&texture.create_view(&Default::default())),
                    wgpu::BindingResource::Sampler(&sampler),
                ],
            ),
            shadow_steps: None,
            targets: None,
            columns: HashMap::new(),
            upload: None,
        }
    }

    pub(crate) fn format(&self) -> wgpu::TextureFormat {
        self.format
    }

    /// Forgets the terrain of the world before. `materials` has the colors of each block number
    /// in the new one, and must not be empty.
    pub fn start_world(&mut self, gpu: &Gpu, materials: &[Material]) {
        self.materials = create_materials(&gpu.device, materials);
        self.glow = GlowMap::new(&gpu.device);
        self.update_view_group(gpu);
        self.shadow_steps = None;
        self.columns.clear();
        self.upload = None;
    }

    fn update_view_group(&mut self, gpu: &Gpu) {
        self.view_group = create_view_group(
            &gpu.device,
            &self.view_layout,
            &self.view,
            &self.materials,
            &self.glow,
        );
    }

    /// Replaces the light of blocks in some chunks.
    fn replace_glow(&mut self, gpu: &Gpu, chunks: impl Iterator<Item = IVec3>, bricks: &[Brick]) {
        let mut has_new_page = false;
        for chunk in chunks {
            let inside = bricks.iter().filter(|brick| brick.chunk() == chunk);
            has_new_page |= self.glow.replace(gpu, chunk, &inside.collect::<Vec<_>>());
        }
        if has_new_page {
            self.update_view_group(gpu);
        }
    }

    /// Builds the terrain around the camera and forgets what is far away. Stops taking new
    /// meshes after `upload_limit` bytes, so that one frame does not take too long.
    pub fn update(&mut self, gpu: &Gpu, terrain: &mut Terrain, camera: &Camera, upload_limit: u64) {
        for column in terrain.update(camera.position) {
            self.columns.remove(&column);
            self.replace_glow(gpu, chunks_of(column), &[]);
            self.upload.take_if(|upload| upload.column == column);
        }
        // All at once and without a limit, because parts of a change would leave holes.
        while let Some(patch) = terrain.next_patch() {
            for chunk in patch {
                self.replace(gpu, chunk);
            }
        }
        let mut uploaded = 0;
        while uploaded < upload_limit
            && let Some(mut upload) = (self.upload.take()).or_else(|| next_upload(terrain))
        {
            if let Some((origin, mesh)) = upload.waiting.pop_front() {
                let piece = Piece::new(&gpu.device, origin, &mesh);
                uploaded += piece.buffer.size();
                upload.done.push(piece);
                self.upload = Some(upload);
            } else {
                self.replace_glow(gpu, chunks_of(upload.column), &upload.glow);
                uploaded += upload.glow.iter().map(Brick::size).sum::<u64>();
                self.columns.insert(upload.column, upload.done);
            }
        }
    }

    /// Replaces the pieces of one chunk, wherever its column is.
    fn replace(&mut self, gpu: &Gpu, chunk: ChunkMesh) {
        let column = chunk.column();
        let ChunkMesh {
            origin,
            pieces,
            glow,
        } = chunk;
        let is_other = |piece: &Piece| piece.origin != origin.as_vec3();
        let mut upload = (self.upload.as_mut()).filter(|upload| upload.column == column);
        if let Some(pieces) = pieces {
            let build = || {
                pieces
                    .iter()
                    .map(|mesh| Piece::new(&gpu.device, origin, mesh))
            };
            if let Some(drawn) = self.columns.get_mut(&column) {
                drawn.retain(is_other);
                drawn.extend(build());
            }
            if let Some(upload) = &mut upload {
                upload.waiting.retain(|(there, _)| *there != origin);
                upload.done.retain(is_other);
                upload.done.extend(build());
            }
        }
        if let Some(glow) = glow {
            if let Some(upload) = upload {
                glow::replace_chunk(&mut upload.glow, origin, &glow);
            }
            // Before the first mesh of a column is drawn, there is nothing to light.
            if self.columns.contains_key(&column) {
                self.replace_glow(gpu, std::iter::once(origin), &glow);
            }
        }
    }

    /// Draws small pictures next to each other, seen from the same place in the light of day.
    /// They get no shadows, so this needs no shadow maps. `target` must have the format of the scene.
    pub(crate) fn draw_pictures(
        &self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::Texture,
        materials: &[Material],
        view: &PictureView,
        pictures: &[Picture],
    ) {
        let device = &gpu.device;
        let buffer = device.create_buffer_init(&BufferInitDescriptor {
            label: Some("picture view"),
            contents: bytemuck::bytes_of(&view.view()),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let materials = create_materials(device, materials);
        // No light but that of day.
        let dark = GlowMap::new(device);
        let group = create_view_group(device, &self.view_layout, &buffer, &materials, &dark);
        let [color, depth] =
            [self.format, DEPTH_FORMAT].map(|format| create_target(device, target.size(), format));
        let mut pass = begin_scene(encoder, &color, &depth, target, view.around);
        pass.set_bind_group(0, &group, &[]);
        pass.set_bind_group(1, &self.shadow_group, &[]);
        for picture in pictures {
            let [x, y] = picture.corner.map(|pixels| pixels as f32);
            let size = view.size as f32;
            pass.set_viewport(x, y, size, size, 0.0, 1.0);
            let pieces = (picture.meshes.iter()).map(|mesh| Piece::new(device, view.origin, mesh));
            let pieces: Vec<_> = pieces.collect();
            for (pipeline, is_glass) in [
                (&self.blocks.solid, false),
                (&self.glass[0], true),
                (&self.blocks.outline, false),
                (&self.glass[1], true),
            ] {
                pass.set_pipeline(pipeline);
                for piece in &pieces {
                    let indices = if is_glass {
                        piece.glass()
                    } else {
                        piece.solid()
                    };
                    piece.draw(&mut pass, indices);
                }
            }
        }
    }

    /// Replaces everything in `target` with the terrain and players as seen by `camera`.
    pub fn draw(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::Texture,
        camera: &Camera,
        daylight: &Daylight,
        players: &[Figure],
    ) {
        let Gpu { device, queue, .. } = gpu;
        ShadowSteps::update(&mut self.shadow_steps, daylight);
        // The highest piece of each column.
        let tops = self.columns.values().filter_map(|pieces| {
            let tops = pieces.iter().map(Piece::top);
            tops.max_by(|a, b| a.y.total_cmp(&b.y))
        });
        let center = shadow_center(camera.position, tops);
        let steps = self.shadow_steps.as_ref();
        let shadow: [Mat4; SHADOW_MAPS] = std::array::from_fn(|map| {
            // Not used without steps.
            steps.map_or(Mat4::IDENTITY, |steps| {
                let sun = if map < 2 { steps.new } else { steps.old };
                shadow_projection(center, sun, SHADOW_REACH[map % 2])
            })
        });
        let part = steps.map_or(1.0, |steps| steps.part);

        let aspect_ratio = target.width() as f32 / target.height() as f32;
        let view_projection = camera.view_projection(aspect_ratio);
        let from_camera =
            Camera::new(Vec3::ZERO, camera.yaw, camera.pitch).view_projection(aspect_ratio);
        let view = View::new(
            from_camera,
            camera.position.extend(Camera::pixel_size(target.height())),
            daylight,
            shadow,
            part,
        );
        queue.write_buffer(&self.view, 0, bytemuck::bytes_of(&view));
        self.bodies
            .retain(|shape, _| players.iter().any(|player| player.shape == *shape));
        for player in players {
            (self.bodies.entry(player.shape)).or_insert_with(|| {
                [SIMPLE, 1.0].map(|detail| Body::new(device, player.shape, detail))
            });
        }
        let players = (!players.is_empty()).then(|| {
            let placed: Vec<Placed> = players.iter().map(Figure::placed).collect();
            let buffer = device.create_buffer_init(&BufferInitDescriptor {
                label: Some("players"),
                contents: bytemuck::cast_slice(&placed),
                usage: wgpu::BufferUsages::STORAGE,
            });
            People {
                figures: players,
                bodies: (players.iter())
                    .map(|player| &self.bodies[&player.shape])
                    .collect(),
                group: create_group(device, &self.figure_layout, &[buffer.as_entire_binding()]),
            }
        });
        // From inside someone, only the back of clothes could be seen.
        let is_fine = |player: &Figure| {
            let away = camera.position.distance(player.head());
            (!player.is_around(camera.position)).then_some(away < FINE_DISTANCE)
        };

        let in_view = Region::of_image(&view_projection).grown(OUTLINE_REACH);
        // Beyond the view distance, everything has the color of the sky. Nearest first, so
        // that hidden pixels are skipped and the same view always gives the same image.
        let pieces = (self.columns.iter())
            .filter(|(column, _)| terrain::distance(**column, camera.position) < VIEW_DISTANCE)
            .flat_map(|(_, pieces)| pieces);
        let mut pieces: Vec<_> = (pieces.filter(|piece| in_view.touches(piece.bounds))).collect();
        pieces.sort_by_key(|piece| (chunks_away(piece.origin, camera.position), piece.key()));
        // All that shadows can be seen on.
        let figures = (players.iter().flat_map(|players| players.figures)).map(Figure::bounds);
        let lit = (pieces.iter().map(|piece| piece.bounds))
            .chain(figures.filter(|bounds| in_view.touches(*bounds)));
        let lit = Region::around(lit).map(|around| around.and(&in_view));

        // The maps for the old direction are only needed while shadows change.
        let needed = match steps {
            None => 0,
            Some(steps) if steps.part < 1.0 => SHADOW_MAPS,
            Some(_) => SHADOW_MAPS / 2,
        };
        for (map, projection) in self.shadow_maps.iter().zip(&shadow).take(needed) {
            queue.write_buffer(&map.projection, 0, bytemuck::bytes_of(projection));
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("shadows"),
                depth_stencil_attachment: Some(clear_depth(&map.view, wgpu::StoreOp::Store)),
                ..Default::default()
            });
            pass.set_bind_group(0, &self.view_group, &[]);
            pass.set_bind_group(2, &map.projection_group, &[]);
            pass.set_pipeline(&self.blocks.shadow);
            let Some(lit) = &lit else { continue };
            // Land out of view, too, can throw shadows on what is in view.
            let region = shadow_region(lit, projection);
            for piece in self.columns.values().flatten() {
                if region.touches(piece.bounds) {
                    piece.draw(&mut pass, piece.solid());
                }
            }
            if let Some(players) = &players {
                players.draw(&mut pass, &self.players.shadow, &region, |_| Some(false));
            }
        }

        let [color, depth] = match &mut self.targets {
            Some(targets) if targets[0].size() == target.size() => targets,
            targets => targets.insert(
                [self.format, DEPTH_FORMAT]
                    .map(|format| create_target(device, target.size(), format)),
            ),
        };
        let mut pass = begin_scene(encoder, color, depth, target, wgpu::Color::BLACK);
        pass.set_bind_group(0, &self.view_group, &[]);
        pass.set_bind_group(1, &self.shadow_group, &[]);

        pass.set_pipeline(&self.blocks.solid);
        for piece in &pieces {
            piece.draw(&mut pass, piece.solid());
        }
        if let Some(players) = &players {
            players.draw(&mut pass, &self.players.solid, &in_view, is_fine);
        }
        pass.set_pipeline(&self.glass[0]);
        for piece in &pieces {
            piece.draw(&mut pass, piece.glass());
        }
        pass.set_pipeline(&self.sky);
        pass.draw(0..3, 0..1);
        pass.set_pipeline(&self.blocks.outline);
        for piece in (pieces.iter()).filter(|piece| has_outlines(piece.bounds, camera.position)) {
            piece.draw(&mut pass, piece.solid());
        }
        if let Some(players) = &players {
            players.draw(&mut pass, &self.players.outline, &in_view, is_fine);
        }
        pass.set_pipeline(&self.glass[1]);
        for piece in pieces.iter().rev() {
            piece.draw(&mut pass, piece.glass());
        }
        if let Some(highlighted) = &self.highlighted {
            let buffer = device.create_buffer_init(&BufferInitDescriptor {
                label: Some("highlight"),
                contents: bytemuck::cast_slice(&highlighted.0),
                usage: wgpu::BufferUsages::VERTEX,
            });
            pass.set_pipeline(&self.highlight);
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw(0..highlighted.0.len() as u32, 0..1);
        }
    }
}

/// Whether outlines can be seen on something with these bounds.
fn has_outlines([low, high]: [Vec3; 2], camera: Vec3) -> bool {
    let nearest = camera.clamp(low, high);
    nearest.distance(camera) - OUTLINE_REACH < OUTLINE_END * VIEW_DISTANCE
}

/// How many chunks a straight line from the camera to a chunk passes at least. A chunk that
/// hides another one always has a lower number.
fn chunks_away(origin: Vec3, camera: Vec3) -> i32 {
    let size = CHUNK_SIZE as f32;
    let away = (origin / size).round() - (camera / size).floor();
    away.as_ivec3().abs().element_sum()
}

/// What to use a pipeline for.
#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Shadow,
    Solid,
    Outline,
    /// Parts of glass that cannot be seen through.
    Frame,
    Glass,
}

fn create_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    layouts: &[wgpu::PipelineLayout; 2],
    shader: &wgpu::ShaderModule,
    buffers: &[Option<wgpu::VertexBufferLayout>],
    stage: Stage,
) -> wgpu::RenderPipeline {
    let (vertex, fragment) = match stage {
        Stage::Shadow => ("shadow_vertex", None),
        Stage::Solid | Stage::Glass => ("vertex", Some("fragment")),
        Stage::Outline => ("outline_vertex", Some("outline_fragment")),
        Stage::Frame => ("vertex", Some("frame_fragment")),
    };
    let is_shadow = stage == Stage::Shadow;
    let is_glass = stage == Stage::Glass;
    let targets = [Some(wgpu::ColorTargetState {
        format,
        blend: matches!(stage, Stage::Outline | Stage::Glass)
            .then_some(wgpu::BlendState::ALPHA_BLENDING),
        write_mask: wgpu::ColorWrites::ALL,
    })];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(vertex),
        layout: Some(&layouts[usize::from(!is_shadow)]),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(vertex),
            compilation_options: Default::default(),
            buffers,
        },
        primitive: wgpu::PrimitiveState {
            cull_mode: Some(if stage == Stage::Outline {
                wgpu::Face::Front
            } else {
                wgpu::Face::Back
            }),
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(!is_glass),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: if is_shadow { 1 } else { SAMPLES },
            ..Default::default()
        },
        fragment: fragment.map(|entry_point| wgpu::FragmentState {
            module: shader,
            entry_point: Some(entry_point),
            compilation_options: Default::default(),
            targets: &targets,
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// Numbers of the code that the shaders need too.
fn constants() -> String {
    format!(
        "const OUTLINE_END = {OUTLINE_END:?};\n\
         const GLOW_CUBE = f32({BRICK});\nconst GLOW_INDEX_WIDTH = {INDEX_WIDTH};\n\
         const GLOW_INDEX_HEIGHT = {INDEX_HEIGHT};\nconst MAX_LIGHT = f32({MAX_LIGHT});\n\
         const GLOW_PAGE = vec3u({GLOW_ROW}, {GLOW_ROW}, {GLOW_LAYERS});\n"
    )
}

/// The shaders of blocks, players, the sky, and the highlight.
fn sources() -> [Source; 4] {
    let constants = constants();
    let with_light = |file| Source::new(&constants, &[file]);
    [
        Source::of_blocks(&constants),
        with_light(("player.wgsl", include_str!("player.wgsl"))),
        with_light(("sky.wgsl", include_str!("sky.wgsl"))),
        with_light(("highlight.wgsl", include_str!("highlight.wgsl"))),
    ]
}

/// Panics with the file and line of a mistake in the shader.
fn create_shader(device: &wgpu::Device, source: &Source) -> wgpu::ShaderModule {
    let errors = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(source.name()),
        source: wgpu::ShaderSource::Wgsl(source.text.as_str().into()),
    });
    if let Some(error) = pollster::block_on(errors.pop()) {
        let mistake = source.check().err();
        panic!("{}", mistake.unwrap_or_else(|| error.to_string()));
    }
    shader
}

/// A layout with bindings numbered from 0.
fn create_layout(
    device: &wgpu::Device,
    visibility: wgpu::ShaderStages,
    types: &[wgpu::BindingType],
) -> wgpu::BindGroupLayout {
    let entries = (0..)
        .zip(types)
        .map(|(binding, &ty)| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty,
            count: None,
        });
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &entries.collect::<Vec<_>>(),
    })
}

fn create_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    resources: &[wgpu::BindingResource],
) -> wgpu::BindGroup {
    let entries = (0..)
        .zip(resources)
        .map(|(binding, resource)| wgpu::BindGroupEntry {
            binding,
            resource: resource.clone(),
        });
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout,
        entries: &entries.collect::<Vec<_>>(),
    })
}

/// The chunks of a column by their lowest corners.
fn chunks_of(column: Column) -> impl Iterator<Item = IVec3> {
    let height = (WORLD_HEIGHT / CHUNK_SIZE) as i32;
    (0..height).map(move |y| IVec3::new(column.x, y, column.y) * CHUNK_SIZE as i32)
}

/// `materials` must not be empty.
fn create_materials(device: &wgpu::Device, materials: &[Material]) -> wgpu::Buffer {
    device.create_buffer_init(&BufferInitDescriptor {
        label: Some("materials"),
        contents: bytemuck::cast_slice(materials),
        usage: wgpu::BufferUsages::STORAGE,
    })
}

/// What all shaders can read.
fn create_view_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    view: &wgpu::Buffer,
    materials: &wgpu::Buffer,
    glow: &GlowMap,
) -> wgpu::BindGroup {
    let mut resources = vec![
        view.as_entire_binding(),
        materials.as_entire_binding(),
        glow.index.as_entire_binding(),
        wgpu::BindingResource::Sampler(&glow.sampler),
    ];
    let pages = glow.pages.iter().chain(std::iter::repeat(&glow.empty));
    resources.extend((pages.take(GLOW_PAGES)).map(wgpu::BindingResource::TextureView));
    create_group(device, layout, &resources)
}

/// A texture for the pass with antialiasing, which is not kept after it.
fn create_target(
    device: &wgpu::Device,
    size: wgpu::Extent3d,
    format: wgpu::TextureFormat,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("antialiased"),
        size,
        mip_level_count: 1,
        sample_count: SAMPLES,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TRANSIENT_ATTACHMENT,
        view_formats: &[],
    })
}

/// Starts the pass with antialiasing.
fn begin_scene<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    color: &wgpu::Texture,
    depth: &wgpu::Texture,
    target: &wgpu::Texture,
    background: wgpu::Color,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("scene"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &color.create_view(&Default::default()),
            depth_slice: None,
            resolve_target: Some(&target.create_view(&Default::default())),
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(background),
                store: wgpu::StoreOp::Discard,
            },
        })],
        depth_stencil_attachment: Some(clear_depth(
            &depth.create_view(&Default::default()),
            wgpu::StoreOp::Discard,
        )),
        ..Default::default()
    })
}

fn clear_depth(
    view: &wgpu::TextureView,
    store: wgpu::StoreOp,
) -> wgpu::RenderPassDepthStencilAttachment<'_> {
    wgpu::RenderPassDepthStencilAttachment {
        view,
        depth_ops: Some(wgpu::Operations {
            load: wgpu::LoadOp::Clear(1.0),
            store,
        }),
        stencil_ops: None,
    }
}

fn next_upload(terrain: &mut Terrain) -> Option<Upload> {
    terrain.next_mesh().map(
        |ColumnMesh {
             column,
             pieces,
             glow,
             ..
         }| Upload {
            column,
            glow,
            done: Vec::with_capacity(pieces.len()),
            waiting: pieces.into(),
        },
    )
}

#[cfg(test)]
mod tests {
    use game_core::catalog::AIR;
    use game_core::position::BlockPos;

    use super::*;
    use crate::terrain::tests::{light_from_nothing, terrain_of_many_kinds};

    /// Builds and uploads until nothing is left to do.
    fn upload_all(gpu: &Gpu, scene: &mut Scene, terrain: &mut Terrain, camera: &Camera) {
        loop {
            scene.update(gpu, terrain, camera, u64::MAX);
            if terrain.is_complete() && scene.upload.is_none() {
                return;
            }
            terrain.wait();
        }
    }

    /// Fails unless the graphics device has exactly the light of the terrain that is drawn.
    fn check_light(gpu: &Gpu, scene: &Scene, terrain: &Terrain) {
        // Rows in a buffer must be this long.
        const ROW: u32 = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let size = PADDED_BRICK as u32;
        let read = |length: u64, copy: &dyn Fn(&mut wgpu::CommandEncoder, &wgpu::Buffer)| {
            let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: length,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            copy(&mut encoder, &buffer);
            gpu.queue.submit([encoder.finish()]);
            buffer.map_async(wgpu::MapMode::Read, .., |_| {});
            (gpu.device.poll(wgpu::PollType::wait_indefinitely())).unwrap();
            buffer.get_mapped_range(..).unwrap().to_vec()
        };
        let map = &scene.glow;
        let index = read(map.index.size(), &|encoder, buffer| {
            encoder.copy_buffer_to_buffer(&map.index, 0, buffer, 0, map.index.size());
        });
        let index: &[u32] = bytemuck::cast_slice(&index);
        let expected = light_from_nothing(terrain);
        let expected: Vec<_> = expected.values().flatten().collect();
        // Nothing else is lit, such as land that is gone.
        let lit = index.iter().filter(|number| **number > 0).count();
        assert_eq!(lit, expected.len());

        for brick in expected {
            // Found in the same way as in `common.wgsl`.
            let cube = brick.origin / BRICK;
            let around = cube & (INDEX_WIDTH - 1);
            let at = (around.z * INDEX_HEIGHT + cube.y) * INDEX_WIDTH + around.x;
            let slot = index[at as usize].checked_sub(1).expect("it is dark");
            let (page, slot) = (slot / GLOW_PAGE, slot % GLOW_PAGE);
            let corner = [slot, slot / GLOW_ROW, slot / GLOW_ROW.pow(2)];
            let found = read(u64::from(ROW * size * size), &|encoder, buffer| {
                encoder.copy_texture_to_buffer(
                    wgpu::TexelCopyTextureInfo {
                        origin: wgpu::Origin3d {
                            x: corner[0] % GLOW_ROW * size,
                            y: corner[1] % GLOW_ROW * size,
                            z: corner[2] * size,
                        },
                        ..map.textures[page as usize].as_image_copy()
                    },
                    wgpu::TexelCopyBufferInfo {
                        buffer,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(ROW),
                            rows_per_image: Some(size),
                        },
                    },
                    wgpu::Extent3d {
                        width: size,
                        height: size,
                        depth_or_array_layers: size,
                    },
                );
            });
            let rows = found.chunks(ROW as usize);
            let found: Vec<u8> = rows
                .flat_map(|row| &row[..2 * size as usize])
                .copied()
                .collect();
            let texels: &[u8] = bytemuck::cast_slice(&brick.texels);
            assert!(found == texels, "wrong light at {}", brick.origin);
        }
    }

    /// Run it with `cargo test -p game-draw -- --ignored the_graphics_device_has`.
    #[test]
    #[cfg_attr(not(windows), ignore = "needs a graphics device")]
    fn the_graphics_device_has_the_light_of_all_land_that_is_drawn() {
        const CUBE: u16 = 1;
        const LAMP: u16 = 5;
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let gpu = Gpu::open(&instance, None).unwrap();
        let mut scene = Scene::new(&gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
        let mut terrain = terrain_of_many_kinds();
        let mut camera = Camera::new(Vec3::splat(1000.0), 0.0, 0.0);
        let column = Column::new(31, 31);
        let corner = IVec3::new(column.x, 0, column.y) * CHUNK_SIZE as i32;
        let at = |x, y, z| BlockPos::new(corner.x + x, y, corner.z + z).unwrap();
        // Something to draw in all chunks of the column, so that it has many pieces.
        for y in 0..4 {
            terrain.set_block(at(16, 32 * y + 16, 16), CUBE);
        }
        // Next to the columns on both sides, too.
        let lamps = [at(-20, 70, 5), at(2, 70, 5), at(45, 70, 5)];
        for lamp in lamps {
            terrain.set_block(lamp, LAMP);
        }

        // Until only some of the column is there.
        let is_half = |scene: &Scene| {
            (scene.upload.as_ref()).is_some_and(|upload| {
                upload.column == column && !upload.done.is_empty() && !upload.waiting.is_empty()
            })
        };
        while !is_half(&scene) {
            assert!(!scene.columns.contains_key(&column), "it came as a whole");
            scene.update(&gpu, &mut terrain, &camera, 1);
            if !is_half(&scene) && scene.upload.is_none() {
                terrain.wait();
            }
        }
        // One light goes out and another comes.
        terrain.set_block(lamps[1], AIR);
        terrain.set_block(at(20, 40, 20), LAMP);
        terrain.update(camera.position);
        terrain.wait();
        assert!(is_half(&scene));
        upload_all(&gpu, &mut scene, &mut terrain, &camera);
        check_light(&gpu, &scene, &terrain);

        // And after it is all there.
        terrain.set_block(lamps[1], LAMP);
        upload_all(&gpu, &mut scene, &mut terrain, &camera);
        check_light(&gpu, &scene, &terrain);

        // Some land is too far away now, and then comes back.
        let before = scene.columns.len();
        for x in [130.0, 0.0] {
            camera.position.x = 1000.0 + x;
            upload_all(&gpu, &mut scene, &mut terrain, &camera);
            assert_eq!(scene.columns.len() < before, x > 0.0);
            check_light(&gpu, &scene, &terrain);
            assert!(!light_from_nothing(&terrain).is_empty());
        }
    }

    #[test]
    fn outlines_are_drawn_up_to_where_they_have_faded() {
        let camera = Vec3::new(1000.0, 60.0, -3000.0);
        for direction in [
            Vec3::X,
            Vec3::NEG_X,
            Vec3::NEG_Y,
            Vec3::Z,
            Vec3::ONE.normalize(),
        ] {
            let is_drawn = |part: f32| {
                // Only the nearest corner or side counts.
                let near = camera + direction * part * VIEW_DISTANCE;
                let far = near + direction * 16.0;
                has_outlines([near.min(far), near.max(far)], camera)
            };
            assert!(is_drawn(0.0) && is_drawn(0.5) && is_drawn(0.949));
            assert!(!is_drawn(0.96) && !is_drawn(1.1));
        }
        assert!(has_outlines([camera - 300.0, camera + 300.0], camera));
    }

    #[test]
    fn shaders_are_valid() {
        for source in sources() {
            let (module, _) = source.check().unwrap_or_else(|error| panic!("{error}"));
            // The numbers in the shader must be at the same places as here.
            let size = |name| {
                (module.types.iter())
                    .find(|(_, ty)| ty.name.as_deref() == Some(name))
                    .map(|(_, ty)| ty.inner.size(module.to_ctx()))
            };
            assert_eq!(size("View"), Some(size_of::<View>() as u32));
            if source.text.contains("struct Figure") {
                assert_eq!(size("Figure"), Some(size_of::<Placed>() as u32));
            }
        }
    }

    /// `naga` knows WGSL that it cannot write in the language of DirectX 12. Only Windows can
    /// compile the result.
    #[test]
    fn shaders_can_be_written_for_directx_12() {
        for source in sources() {
            let (module, info) = source.check().unwrap_or_else(|error| panic!("{error}"));
            let mut text = String::new();
            let (options, pipeline) = Default::default();
            naga::back::hlsl::Writer::new(&mut text, &options, &pipeline)
                .write(&module, &info, None)
                .unwrap_or_else(|error| panic!("{}: {error}", source.name()));
        }
    }

    #[test]
    fn the_shader_reads_all_pages_of_light() {
        let light = include_str!("common.wgsl");
        for page in 0..GLOW_PAGES {
            let binding = format!("@binding({}) var glow_page_{page}: ", 4 + page);
            assert!(light.contains(&binding), "no {binding}");
            let number = if page == GLOW_PAGES - 1 {
                "default".to_owned()
            } else {
                format!("case {page}")
            };
            let read = format!("{number}: {{ return textureSampleLevel(glow_page_{page}, ");
            assert!(light.contains(&read), "no {read}");
        }
        assert!(!light.contains(&format!("glow_page_{GLOW_PAGES}")));
    }

    #[test]
    fn a_chunk_in_front_of_another_is_nearer() {
        let size = CHUNK_SIZE as f32;
        let camera = Vec3::new(70.0, 40.0, -50.0);
        for ray in 0..500 {
            let random = |salt| crate::mesh::hash(IVec3::new(ray, 0, 0), salt) - 0.5;
            let direction = Vec3::new(random(1), random(2), random(3)).normalize();
            let mut last = 0;
            for step in 0..2000 {
                let at = camera + direction * step as f32 * 0.1;
                let away = chunks_away((at / size).floor() * size, camera);
                assert!(away >= last, "{direction} {step}");
                last = away;
            }
            assert!(last > 3);
        }
    }
}
