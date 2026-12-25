//! Draws the terrain and players. Used by both the window and `--screenshot`.

use std::collections::HashMap;
use std::error::Error;

use bytemuck::{Pod, Zeroable};
use game_core::CHUNK_SIZE;
use glam::{Mat4, Vec2, Vec3, Vec4};
use wgpu::util::{BufferInitDescriptor, DeviceExt, TextureDataOrder};

use crate::camera::{Camera, sees_box};
use crate::mesh::Vertex;
use crate::terrain::{self, Column, ColumnMesh, Terrain, VIEW_DISTANCE};
use crate::textures::{self, Texture};

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const SKY: wgpu::Color = wgpu::Color {
    r: 0.25,
    g: 0.5,
    b: 0.85,
    a: 1.0,
};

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
        .map_err(|error| format!("no graphics device: {error}"))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))
            .map_err(|error| format!("cannot open the graphics device: {error}"))?;
        Ok(Self {
            adapter,
            device,
            queue,
        })
    }
}

/// Values for the shader that change every frame.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct View {
    view_projection: Mat4,
    /// The last number is not used.
    camera: Vec4,
    /// Linear color, and the distance at which everything has faded to it.
    sky: Vec4,
}

/// A player to draw.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct PlayerBox {
    /// The middle of the feet.
    pub feet: Vec3,
    /// Radians, growing to the right.
    yaw: f32,
    /// Linear.
    color: Vec3,
    /// Width and height.
    pub size: Vec2,
}

impl PlayerBox {
    /// Everyone sees the same color for a player.
    pub fn new(id: u32, feet: Vec3, yaw: f32, size: Vec2) -> Self {
        // Steps of the golden ratio keep the hues of players who join one after another far
        // apart.
        let hue = (f64::from(id) * 0.618_034).fract() as f32 * 6.0;
        let color = Vec3::new(0.0, 4.0, 2.0).map(|offset| {
            let strength = ((hue + offset) % 6.0 - 3.0).abs() - 1.0;
            0.1 + 0.8 * strength.clamp(0.0, 1.0)
        });
        Self {
            feet,
            yaw,
            color,
            size,
        }
    }
}

/// Two triangles for each side of a box.
const BOX_VERTICES: u32 = 36;

/// The parts of a chunk's buffer: its position as 4 numbers, and then its vertices.
const ORIGIN_SIZE: u64 = size_of::<Vec4>() as u64;

/// A chunk that can be drawn.
struct ChunkBuffer {
    origin: Vec3,
    buffer: wgpu::Buffer,
    index_count: u32,
}

/// The graphics resources of the terrain and players, for one color format.
pub struct Scene {
    pipeline: wgpu::RenderPipeline,
    view: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    player_pipeline: wgpu::RenderPipeline,
    player_bind_group: wgpu::BindGroup,
    depth: wgpu::Texture,
    columns: HashMap<Column, Vec<ChunkBuffer>>,
    /// The triangles of every quad in a chunk. The same for all chunks, so it is as long as
    /// the largest one needs.
    indices: wgpu::Buffer,
}

impl Scene {
    /// `format` must be sRGB, because the shader works with linear colors. `textures` are
    /// the layers that the meshes refer to.
    pub fn new(gpu: &Gpu, format: wgpu::TextureFormat, textures: &[Texture]) -> Self {
        let device = &gpu.device;
        let pipeline = create_pipeline(
            device,
            format,
            wgpu::include_wgsl!("scene.wgsl"),
            &[
                Some(wgpu::VertexBufferLayout {
                    array_stride: ORIGIN_SIZE,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x3],
                }),
                Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<Vertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![1 => Uint32, 2 => Uint32],
                }),
            ],
        );
        let player_pipeline = create_pipeline(
            device,
            format,
            wgpu::include_wgsl!("player.wgsl"),
            &[Some(wgpu::VertexBufferLayout {
                array_stride: size_of::<PlayerBox>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &wgpu::vertex_attr_array![
                    0 => Float32x3, 1 => Float32, 2 => Float32x3, 3 => Float32x2
                ],
            })],
        );

        let view = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("view"),
            size: size_of::<View>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let textures = create_textures(gpu, textures).create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        // Sharp pixels up close, and smooth steps between the smaller versions far away.
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("block textures"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scene"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: view.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&textures),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });
        let player_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("players"),
            layout: &player_pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: view.as_entire_binding(),
            }],
        });
        Self {
            // Replaced by the first draw.
            depth: create_depth(device, wgpu::Extent3d::default()),
            indices: create_indices(device, 1024),
            columns: HashMap::new(),
            pipeline,
            view,
            bind_group,
            player_pipeline,
            player_bind_group,
        }
    }

    /// Builds the terrain around the camera and forgets what is far away. Stops taking new
    /// meshes after `upload_limit` bytes, so that one frame does not take too long.
    pub fn update(
        &mut self,
        gpu: &Gpu,
        terrain: &mut Terrain,
        camera: &Camera,
        upload_limit: usize,
    ) {
        for column in terrain.update(camera.position) {
            self.columns.remove(&column);
        }
        let mut uploaded = 0;
        while uploaded < upload_limit
            && let Some(mesh) = terrain.next_mesh()
        {
            uploaded += mesh.size();
            self.add(&gpu.device, &mesh);
        }
    }

    fn add(&mut self, device: &wgpu::Device, mesh: &ColumnMesh) {
        let chunks = mesh.chunks.iter().map(|(origin, vertices)| {
            let origin = origin.as_vec3();
            let quads = vertices.len() as u32 / 4;
            if self.indices.size() < indices_size(quads) {
                self.indices = create_indices(device, quads.next_power_of_two());
            }
            let position = origin.extend(0.0);
            let contents = [
                bytemuck::bytes_of(&position),
                bytemuck::cast_slice(vertices),
            ];
            ChunkBuffer {
                origin,
                buffer: device.create_buffer_init(&BufferInitDescriptor {
                    label: Some("chunk"),
                    contents: &contents.concat(),
                    usage: wgpu::BufferUsages::VERTEX,
                }),
                index_count: quads * 6,
            }
        });
        let chunks = chunks.collect();
        self.columns.insert(mesh.column, chunks);
    }

    /// Replaces everything in `target` with the terrain and players as seen by `camera`.
    pub fn draw(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::Texture,
        camera: &Camera,
        players: &[PlayerBox],
    ) {
        if self.depth.size() != target.size() {
            self.depth = create_depth(&gpu.device, target.size());
        }
        let aspect_ratio = target.width() as f32 / target.height() as f32;
        let view = View {
            view_projection: camera.view_projection(aspect_ratio),
            camera: camera.position.extend(0.0),
            sky: Vec3::from_array([SKY.r, SKY.g, SKY.b].map(|channel| channel as f32))
                .extend(VIEW_DISTANCE),
        };
        gpu.queue
            .write_buffer(&self.view, 0, bytemuck::bytes_of(&view));

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("scene"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target.create_view(&Default::default()),
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(SKY),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.depth.create_view(&Default::default()),
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
        // Beyond the view distance, everything has the color of the sky. Nearest first, so
        // that hidden pixels are skipped and the same view always gives the same image.
        let distance = |column: &Column| terrain::distance(*column, camera.position);
        let mut columns: Vec<_> = (self.columns.iter())
            .map(|(column, chunks)| (distance(column), column.to_array(), chunks))
            .filter(|(distance, ..)| *distance < VIEW_DISTANCE)
            .collect();
        columns.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        for (.., chunks) in columns {
            for chunk in chunks {
                let size = Vec3::splat(CHUNK_SIZE as f32);
                if sees_box(&view.view_projection, chunk.origin, size) {
                    pass.set_vertex_buffer(0, chunk.buffer.slice(..ORIGIN_SIZE));
                    pass.set_vertex_buffer(1, chunk.buffer.slice(ORIGIN_SIZE..));
                    pass.draw_indexed(0..chunk.index_count, 0, 0..1);
                }
            }
        }
        if !players.is_empty() {
            let buffer = gpu.device.create_buffer_init(&BufferInitDescriptor {
                label: Some("players"),
                contents: bytemuck::cast_slice(players),
                usage: wgpu::BufferUsages::VERTEX,
            });
            pass.set_pipeline(&self.player_pipeline);
            pass.set_bind_group(0, &self.player_bind_group, &[]);
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw(0..BOX_VERTICES, 0..players.len() as u32);
        }
    }
}

fn create_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    shader: wgpu::ShaderModuleDescriptor,
    buffers: &[Option<wgpu::VertexBufferLayout>],
) -> wgpu::RenderPipeline {
    let label = shader.label;
    let shader = device.create_shader_module(shader);
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label,
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: None,
            compilation_options: Default::default(),
            buffers,
        },
        primitive: wgpu::PrimitiveState {
            cull_mode: Some(wgpu::Face::Back),
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: None,
            compilation_options: Default::default(),
            targets: &[Some(format.into())],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn create_depth(device: &wgpu::Device, size: wgpu::Extent3d) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("depth"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    })
}

/// Size in bytes of the indices for this many quads.
fn indices_size(quads: u32) -> u64 {
    u64::from(quads) * 6 * size_of::<u32>() as u64
}

/// Two triangles for each group of four vertices.
fn create_indices(device: &wgpu::Device, quads: u32) -> wgpu::Buffer {
    let indices: Vec<u32> = (0..quads)
        .flat_map(|quad| [0, 1, 2, 0, 2, 3].map(|corner| quad * 4 + corner))
        .collect();
    device.create_buffer_init(&BufferInitDescriptor {
        label: Some("quad indices"),
        contents: bytemuck::cast_slice(&indices),
        usage: wgpu::BufferUsages::INDEX,
    })
}

/// Loads the textures into one array, with their smaller versions.
fn create_textures(gpu: &Gpu, textures: &[Texture]) -> wgpu::Texture {
    let bytes: Vec<u8> = textures
        .iter()
        .flat_map(|texture| textures::mipmaps(&textures::load(&texture.name, texture.look)))
        .flat_map(|level| level.into_flattened())
        .collect();
    gpu.device.create_texture_with_data(
        &gpu.queue,
        &wgpu::TextureDescriptor {
            label: Some("block textures"),
            size: wgpu::Extent3d {
                width: textures::SIZE as u32,
                height: textures::SIZE as u32,
                depth_or_array_layers: textures.len() as u32,
            },
            mip_level_count: textures::LEVELS,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        },
        TextureDataOrder::LayerMajor,
        &bytes,
    )
}
