//! Draws the scene to a PNG file without a window.

use std::error::Error;
use std::path::Path;

use crate::camera::Camera;
use crate::render::{Gpu, Scene};

const SIZE: wgpu::Extent3d = wgpu::Extent3d {
    width: 1280,
    height: 720,
    depth_or_array_layers: 1,
};
const BYTES_PER_ROW: u32 = SIZE.width * 4;
// Otherwise rows need padding when copied out of the texture.
const _: () = assert!(BYTES_PER_ROW.is_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT));

pub fn save(path: &Path) -> Result<(), Box<dyn Error>> {
    let png = encode_png(&draw()?)?;
    std::fs::write(path, png)
        .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    Ok(())
}

/// Draws the scene and returns its pixels as sRGB with alpha.
fn draw() -> Result<Vec<u8>, Box<dyn Error>> {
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

    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    Scene::new(&gpu.device, target.format()).draw(&gpu, &mut encoder, &target, &Camera::start());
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
