//! A window that can be drawn to, with an overlay.

use std::error::Error;
use std::sync::Arc;

use game_draw::Gpu;
use wgpu::CurrentSurfaceTexture::*;
use winit::dpi::PhysicalSize;
use winit::event_loop::ActiveEventLoop;
use winit::window::{Window, WindowAttributes};

pub struct Canvas {
    pub window: Arc<Window>,
    pub gpu: Gpu,
    pub egui_input: egui_winit::State,
    pub egui_renderer: egui_wgpu::Renderer,
    instance: wgpu::Instance,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
}

/// What the window can show next.
pub enum Frame {
    Ready {
        frame: wgpu::SurfaceTexture,
        /// The window has changed since.
        outdated: bool,
    },
    /// Another try works at once.
    Again,
    /// Nothing can be drawn now, such as when the window is hidden.
    NotNow,
}

/// To make windows with.
pub fn instance(event_loop: &winit::event_loop::EventLoop<()>) -> wgpu::Instance {
    game_draw::instance(wgpu::InstanceDescriptor::new_with_display_handle_from_env(
        Box::new(event_loop.owned_display_handle()),
    ))
}

impl Canvas {
    /// Opens a window.
    pub fn open(
        instance: &wgpu::Instance,
        event_loop: &ActiveEventLoop,
        attributes: WindowAttributes,
    ) -> Result<Self, Box<dyn Error>> {
        let window = Arc::new(event_loop.create_window(attributes)?);
        let surface = (instance.create_surface(window.clone())).map_err(game_draw::cannot_draw)?;
        let gpu = Gpu::open(instance, Some(&surface))?;

        let size = window.inner_size();
        let mut config = surface
            .get_default_config(&gpu.adapter, size.width, size.height)
            .ok_or("the graphics device cannot draw to the window")?;
        config.present_mode = wgpu::PresentMode::AutoVsync;
        config.format = surface
            .get_capabilities(&gpu.adapter)
            .formats
            .into_iter()
            .find(wgpu::TextureFormat::is_srgb)
            .ok_or("the window does not support sRGB colors")?;

        let egui_input = egui_winit::State::new(
            egui::Context::default(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            window.theme(),
            Some(gpu.device.limits().max_texture_dimension_2d as usize),
        );
        let egui_renderer =
            egui_wgpu::Renderer::new(&gpu.device, config.format, Default::default());
        let canvas = Self {
            window,
            gpu,
            egui_input,
            egui_renderer,
            instance: instance.clone(),
            surface,
            config,
        };
        canvas.configure_surface();
        canvas.window.request_redraw();
        Ok(canvas)
    }

    pub fn format(&self) -> wgpu::TextureFormat {
        self.config.format
    }

    pub fn resize(&mut self, size: PhysicalSize<u32>) {
        self.config.width = size.width;
        self.config.height = size.height;
        self.configure_surface();
        self.window.request_redraw();
    }

    fn is_empty(&self) -> bool {
        self.config.width == 0 || self.config.height == 0
    }

    fn configure_surface(&self) {
        // A minimized window can have no size, which is not a valid surface.
        if !self.is_empty() {
            self.surface.configure(&self.gpu.device, &self.config);
        }
    }

    /// The next image to draw to.
    pub fn frame(&mut self) -> Result<Frame, Box<dyn Error>> {
        if self.is_empty() {
            return Ok(Frame::NotNow);
        }
        let (frame, outdated) = match self.surface.get_current_texture() {
            Success(frame) => (frame, false),
            Suboptimal(frame) => (frame, true),
            Timeout | Occluded => return Ok(Frame::NotNow),
            Outdated => {
                self.configure_surface();
                return Ok(Frame::Again);
            }
            Lost => {
                self.surface = self.instance.create_surface(self.window.clone())?;
                self.configure_surface();
                return Ok(Frame::Again);
            }
            Validation => return Err("the window surface is not valid".into()),
        };
        Ok(Frame::Ready { frame, outdated })
    }

    /// Shows what `encoder` has drawn to the frame.
    pub fn show(&self, encoder: wgpu::CommandEncoder, frame: wgpu::SurfaceTexture, outdated: bool) {
        self.gpu.queue.submit([encoder.finish()]);
        self.window.pre_present_notify();
        self.gpu.queue.present(frame);
        if outdated {
            self.configure_surface();
        }
    }
}
