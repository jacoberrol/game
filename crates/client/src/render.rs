//! Draws the scene. Used by both the window and `--screenshot`.

use std::error::Error;

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use wgpu::util::{BufferInitDescriptor, DeviceExt};

use crate::camera::Camera;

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

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex {
    position: Vec3,
    normal: Vec3,
    color: Vec3,
}

/// The ground and a few cubes.
fn scene_vertices() -> Vec<Vertex> {
    let mut vertices = Vec::new();
    let mut add = |center, size, color| {
        add_box(
            &mut vertices,
            Vec3::from_array(center),
            Vec3::from_array(size),
            Vec3::from_array(color),
        );
    };
    // The top of the ground is at height 0.
    add([0.0, -0.5, 0.0], [1000.0, 1.0, 1000.0], [0.12, 0.3, 0.08]);
    add([-3.5, 1.0, 0.0], [2.0; 3], [0.8, 0.08, 0.05]);
    add([-1.5, 1.0, -4.0], [2.0; 3], [0.9, 0.55, 0.05]);
    add([0.5, 0.5, 2.0], [1.0; 3], [0.85, 0.85, 0.8]);
    add([3.0, 1.5, -2.0], [3.0; 3], [0.08, 0.15, 0.75]);
    add([9.0, 2.0, -16.0], [4.0; 3], [0.45, 0.08, 0.6]);
    vertices
}

/// Adds the triangles of a box, counter-clockwise seen from outside.
fn add_box(vertices: &mut Vec<Vertex>, center: Vec3, size: Vec3, color: Vec3) {
    for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
        for normal in [axis, -axis] {
            // Two directions along the face, with `u` cross `v` pointing out of the box.
            let u = Vec3::new(normal.y, normal.z, normal.x);
            let v = normal.cross(u);
            let corners = [
                normal - u - v,
                normal + u - v,
                normal + u + v,
                normal - u + v,
            ];
            for index in [0, 1, 2, 0, 2, 3] {
                vertices.push(Vertex {
                    position: center + corners[index] * size / 2.0,
                    normal,
                    color,
                });
            }
        }
    }
}

/// The scene's graphics resources, for one color format.
pub struct Scene {
    pipeline: wgpu::RenderPipeline,
    vertices: wgpu::Buffer,
    vertex_count: u32,
    view_projection: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    depth: wgpu::Texture,
}

impl Scene {
    /// `format` must be sRGB, because the shader works with linear colors.
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("scene.wgsl"));
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("scene"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: None,
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<Vertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x3, 1 => Float32x3, 2 => Float32x3
                    ],
                })],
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
        });

        let vertices = scene_vertices();
        let view_projection = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("view projection"),
            size: size_of::<Mat4>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scene"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: view_projection.as_entire_binding(),
            }],
        });
        Self {
            vertices: device.create_buffer_init(&BufferInitDescriptor {
                label: Some("scene vertices"),
                contents: bytemuck::cast_slice(&vertices),
                usage: wgpu::BufferUsages::VERTEX,
            }),
            vertex_count: vertices.len() as u32,
            // Replaced by the first draw.
            depth: create_depth(device, wgpu::Extent3d::default()),
            pipeline,
            view_projection,
            bind_group,
        }
    }

    /// Replaces everything in `target` with the scene as seen by `camera`.
    pub fn draw(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::Texture,
        camera: &Camera,
    ) {
        if self.depth.size() != target.size() {
            self.depth = create_depth(&gpu.device, target.size());
        }
        let aspect_ratio = target.width() as f32 / target.height() as f32;
        gpu.queue.write_buffer(
            &self.view_projection,
            0,
            bytemuck::bytes_of(&camera.view_projection(aspect_ratio)),
        );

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
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.draw(0..self.vertex_count, 0..1);
    }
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
