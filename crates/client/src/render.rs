//! Draws the terrain and players. Used by both the window and `--screenshot`.

use std::collections::{HashMap, VecDeque};
use std::error::Error;

use bytemuck::{Pod, Zeroable};
use game_core::CHUNK_SIZE;
use glam::{IVec3, Mat4, Vec2, Vec3, Vec4};
use wgpu::util::{BufferInitDescriptor, DeviceExt};

use crate::camera::{Camera, sees_box};
use crate::decorations::OVERHANG;
use crate::mesh::{Mesh, Vertex};
use crate::terrain::{self, Column, ColumnMesh, Terrain, VIEW_DISTANCE};
use crate::world::Material;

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

/// The first part of a [`Piece`]'s buffer, its position as 4 numbers. Then come its vertices
/// and its indices.
const ORIGIN_SIZE: u64 = size_of::<Vec4>() as u64;

/// Part of a chunk, or all of it, that can be drawn.
struct Piece {
    /// The lowest corner of the chunk.
    origin: Vec3,
    buffer: wgpu::Buffer,
    /// Where the indices start in the buffer.
    indices: u64,
    index_count: u32,
}

impl Piece {
    fn new(device: &wgpu::Device, origin: IVec3, mesh: &Mesh) -> Self {
        let origin = origin.as_vec3();
        let position = origin.extend(0.0);
        let vertices: &[u8] = bytemuck::cast_slice(&mesh.vertices);
        let contents = [
            bytemuck::bytes_of(&position),
            vertices,
            bytemuck::cast_slice(&mesh.indices),
        ];
        Self {
            origin,
            buffer: device.create_buffer_init(&BufferInitDescriptor {
                label: Some("chunk"),
                contents: &contents.concat(),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::INDEX,
            }),
            indices: ORIGIN_SIZE + vertices.len() as u64,
            index_count: mesh.indices.len() as u32,
        }
    }
}

/// A column of which some pieces are on the graphics device and others are not yet.
struct Upload {
    column: Column,
    waiting: VecDeque<(IVec3, Mesh)>,
    done: Vec<Piece>,
}

/// The graphics resources of the terrain and players, for one color format.
pub struct Scene {
    pipeline: wgpu::RenderPipeline,
    view: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    player_pipeline: wgpu::RenderPipeline,
    player_bind_group: wgpu::BindGroup,
    depth: wgpu::Texture,
    columns: HashMap<Column, Vec<Piece>>,
    /// The next column to draw. An earlier one at the same place is drawn until then.
    upload: Option<Upload>,
}

impl Scene {
    /// `format` must be sRGB, because the shader works with linear colors. `materials` has
    /// the colors of each block number, and must not be empty.
    pub fn new(gpu: &Gpu, format: wgpu::TextureFormat, materials: &[Material]) -> Self {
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
                    attributes: &wgpu::vertex_attr_array![
                        1 => Sint16x4, 2 => Snorm8x4, 3 => Uint32, 4 => Unorm8x4
                    ],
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
        let materials = device.create_buffer_init(&BufferInitDescriptor {
            label: Some("materials"),
            contents: bytemuck::cast_slice(materials),
            usage: wgpu::BufferUsages::STORAGE,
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
                    resource: materials.as_entire_binding(),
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
            columns: HashMap::new(),
            upload: None,
            pipeline,
            view,
            bind_group,
            player_pipeline,
            player_bind_group,
        }
    }

    /// Builds the terrain around the camera and forgets what is far away. Stops taking new
    /// meshes after `upload_limit` bytes, so that one frame does not take too long.
    pub fn update(&mut self, gpu: &Gpu, terrain: &mut Terrain, camera: &Camera, upload_limit: u64) {
        for column in terrain.update(camera.position) {
            self.columns.remove(&column);
            self.upload.take_if(|upload| upload.column == column);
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
                self.columns.insert(upload.column, upload.done);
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
        // Beyond the view distance, everything has the color of the sky. Nearest first, so
        // that hidden pixels are skipped and the same view always gives the same image.
        let distance = |column: &Column| terrain::distance(*column, camera.position);
        let mut columns: Vec<_> = (self.columns.iter())
            .map(|(column, pieces)| (distance(column), column.to_array(), pieces))
            .filter(|(distance, ..)| *distance < VIEW_DISTANCE)
            .collect();
        columns.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        // Leaves stick out of their chunk.
        let size = Vec3::splat(CHUNK_SIZE as f32 + 2.0 * OVERHANG);
        for piece in columns.into_iter().flat_map(|(.., pieces)| pieces) {
            if sees_box(&view.view_projection, piece.origin - OVERHANG, size) {
                let buffer = &piece.buffer;
                pass.set_vertex_buffer(0, buffer.slice(..ORIGIN_SIZE));
                pass.set_vertex_buffer(1, buffer.slice(ORIGIN_SIZE..piece.indices));
                pass.set_index_buffer(buffer.slice(piece.indices..), wgpu::IndexFormat::Uint16);
                pass.draw_indexed(0..piece.index_count, 0, 0..1);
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

fn next_upload(terrain: &mut Terrain) -> Option<Upload> {
    terrain
        .next_mesh()
        .map(|ColumnMesh { column, pieces, .. }| Upload {
            column,
            done: Vec::with_capacity(pieces.len()),
            waiting: pieces.into(),
        })
}
