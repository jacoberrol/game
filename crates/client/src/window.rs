//! The game window: input, the overlay and presenting frames.

use std::collections::HashSet;
use std::error::Error;
use std::sync::Arc;
use std::time::{Duration, Instant};

use glam::Vec3;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalSize};
use winit::event::{DeviceEvent, DeviceId, ElementState, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{CursorGrabMode, Window, WindowId};

use crate::camera::Camera;
use crate::render::{Gpu, Scene};
use crate::terrain::{Terrain, VIEW_DISTANCE};
use crate::world::World;

/// How long to wait before trying again when the window cannot be drawn, such as when it is
/// hidden.
const RETRY_DELAY: Duration = Duration::from_millis(100);

/// Height of the camera above the ground at the start, in blocks.
const EYE_HEIGHT: f32 = 1.6;
/// Bytes of new terrain to accept in one frame. More could make the frame late.
const UPLOAD_LIMIT: usize = 512 * 1024;

/// Opens the window and runs until it is closed.
pub fn run() -> Result<(), Box<dyn Error>> {
    let event_loop = EventLoop::new()?;
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle_from_env(
        Box::new(event_loop.owned_display_handle()),
    ));
    let mut app = App {
        instance,
        game: None,
        result: Ok(()),
    };
    event_loop.run_app(&mut app)?;
    app.result
}

struct App {
    instance: wgpu::Instance,
    /// Set once the event loop has started.
    game: Option<GameWindow>,
    /// Why the event loop was stopped.
    result: Result<(), Box<dyn Error>>,
}

impl App {
    fn fail(&mut self, event_loop: &ActiveEventLoop, error: Box<dyn Error>) {
        self.result = Err(error);
        event_loop.exit();
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.game.is_none() {
            match GameWindow::open(&self.instance, event_loop) {
                Ok(game) => self.game = Some(game),
                Err(error) => self.fail(event_loop, error),
            }
        }
    }

    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        if let (StartCause::ResumeTimeReached { .. }, Some(game)) = (cause, &self.game) {
            event_loop.set_control_flow(ControlFlow::Wait);
            game.window.request_redraw();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(game) = &mut self.game else {
            return;
        };
        // The overlay only shows text, so it never keeps input from the game.
        let _ = game.egui_input.on_window_event(&game.window, &event);
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                game.resize(size);
                game.window.request_redraw();
            }
            WindowEvent::Focused(false) => game.release_mouse(),
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                ..
            } => game.capture_mouse(),
            WindowEvent::KeyboardInput { event, .. } => {
                if let PhysicalKey::Code(key) = event.physical_key {
                    if key == KeyCode::Escape {
                        game.release_mouse();
                    } else {
                        game.controls.key(key, event.state.is_pressed());
                    }
                }
            }
            WindowEvent::RedrawRequested => match game.draw(&self.instance) {
                // Presenting waits for the display, so this does not run too fast.
                Ok(true) => game.window.request_redraw(),
                Ok(false) => event_loop
                    .set_control_flow(ControlFlow::WaitUntil(Instant::now() + RETRY_DELAY)),
                Err(error) => self.fail(event_loop, error),
            },
            _ => {}
        }
    }

    fn device_event(&mut self, _: &ActiveEventLoop, _: DeviceId, event: DeviceEvent) {
        if let (DeviceEvent::MouseMotion { delta: (x, y) }, Some(game)) = (event, &mut self.game)
            && game.controls.captured
        {
            game.camera.look(x as f32, y as f32);
        }
    }
}

struct GameWindow {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
    gpu: Gpu,
    scene: Scene,
    terrain: Terrain,
    egui_input: egui_winit::State,
    egui_renderer: egui_wgpu::Renderer,
    camera: Camera,
    controls: Controls,
    last_frame: Instant,
    frame_rate: FrameRate,
}

impl GameWindow {
    fn open(
        instance: &wgpu::Instance,
        event_loop: &ActiveEventLoop,
    ) -> Result<Self, Box<dyn Error>> {
        let attributes = Window::default_attributes()
            .with_title("Game")
            .with_inner_size(LogicalSize::new(1280, 720));
        let window = Arc::new(event_loop.create_window(attributes)?);
        let surface = instance.create_surface(window.clone())?;
        let gpu = Gpu::open(instance, Some(&surface))?;

        let size = window.inner_size();
        let mut surface_config = surface
            .get_default_config(&gpu.adapter, size.width, size.height)
            .ok_or("the graphics device cannot draw to the window")?;
        surface_config.present_mode = wgpu::PresentMode::AutoVsync;
        surface_config.format = surface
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
        let world = World::load()?;
        let camera = Camera::new(world.spawn() + Vec3::Y * EYE_HEIGHT, 0.0, 0.0);
        let now = Instant::now();
        let mut game = Self {
            scene: Scene::new(&gpu, surface_config.format, &world.textures),
            terrain: Terrain::new(world, VIEW_DISTANCE),
            egui_renderer: egui_wgpu::Renderer::new(
                &gpu.device,
                surface_config.format,
                Default::default(),
            ),
            window,
            surface,
            surface_config,
            gpu,
            egui_input,
            camera,
            controls: Controls::default(),
            last_frame: now,
            frame_rate: FrameRate::new(now),
        };
        game.resize(size);
        game.window.request_redraw();
        Ok(game)
    }

    fn resize(&mut self, size: PhysicalSize<u32>) {
        self.surface_config.width = size.width;
        self.surface_config.height = size.height;
        self.configure_surface();
    }

    fn is_empty(&self) -> bool {
        self.surface_config.width == 0 || self.surface_config.height == 0
    }

    fn configure_surface(&self) {
        // A minimized window can have no size, which is not a valid surface.
        if !self.is_empty() {
            self.surface
                .configure(&self.gpu.device, &self.surface_config);
        }
    }

    fn capture_mouse(&mut self) {
        // Each platform supports only one of these.
        let grabbed = self
            .window
            .set_cursor_grab(CursorGrabMode::Locked)
            .or_else(|_| self.window.set_cursor_grab(CursorGrabMode::Confined));
        match grabbed {
            Ok(()) => {
                self.window.set_cursor_visible(false);
                self.controls.captured = true;
            }
            Err(error) => eprintln!("cannot capture the mouse: {error}"),
        }
    }

    fn release_mouse(&mut self) {
        if self.controls.captured {
            if let Err(error) = self.window.set_cursor_grab(CursorGrabMode::None) {
                eprintln!("cannot release the mouse: {error}");
            }
            self.window.set_cursor_visible(true);
            self.controls = Controls::default();
        }
    }

    /// Moves the camera and draws a frame. Returns false if the window cannot be drawn
    /// now, and true if the next frame should follow at once.
    fn draw(&mut self, instance: &wgpu::Instance) -> Result<bool, Box<dyn Error>> {
        let now = Instant::now();
        self.camera
            .fly(self.controls.direction(), now - self.last_frame);
        self.last_frame = now;

        if self.is_empty() {
            return Ok(false);
        }
        use wgpu::CurrentSurfaceTexture::*;
        let (frame, outdated) = match self.surface.get_current_texture() {
            Success(frame) => (frame, false),
            Suboptimal(frame) => (frame, true),
            Timeout | Occluded => return Ok(false),
            Outdated => {
                self.configure_surface();
                return Ok(true);
            }
            Lost => {
                self.surface = instance.create_surface(self.window.clone())?;
                self.configure_surface();
                return Ok(true);
            }
            Validation => return Err("the window surface is not valid".into()),
        };
        self.frame_rate.add_frame(now);

        self.scene
            .update(&self.gpu, &mut self.terrain, &self.camera, UPLOAD_LIMIT);
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        self.scene
            .draw(&self.gpu, &mut encoder, &frame.texture, &self.camera);
        self.draw_overlay(&mut encoder, &frame.texture);
        self.gpu.queue.submit([encoder.finish()]);
        self.window.pre_present_notify();
        self.gpu.queue.present(frame);
        if outdated {
            self.configure_surface();
        }
        Ok(true)
    }

    fn draw_overlay(&mut self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::Texture) {
        let Gpu { device, queue, .. } = &self.gpu;
        let context = self.egui_input.egui_ctx().clone();
        let input = self.egui_input.take_egui_input(&self.window);
        let mut output = context.run_ui(input, |ui| {
            egui::Area::new(egui::Id::unique("status"))
                .fixed_pos((8.0, 8.0))
                .interactable(false)
                .show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        let [x, y, z] = self.camera.position.to_array();
                        ui.monospace(format!("{:.0} frames/s", self.frame_rate.per_second));
                        ui.monospace(format!("x {x:.1}  y {y:.1}  z {z:.1}"));
                    });
                });
        });
        // egui shows the cursor when it changes it, so leave it alone while it is captured.
        if !self.controls.captured {
            self.egui_input
                .handle_platform_output(&self.window, output.platform_output);
        }

        let triangles = context.tessellate(output.shapes, output.pixels_per_point);
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [target.width(), target.height()],
            pixels_per_point: output.pixels_per_point,
        };
        for (id, deltas) in output.textures_delta.set.drain() {
            for delta in deltas {
                self.egui_renderer.update_texture(device, queue, id, &delta);
            }
        }
        // Only paint callbacks return commands to submit, and there are none.
        self.egui_renderer
            .update_buffers(device, queue, encoder, &triangles, &screen);
        let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("overlay"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target.create_view(&Default::default()),
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        self.egui_renderer
            .render(&mut pass.forget_lifetime(), &triangles, &screen);
        for id in output.textures_delta.free.drain() {
            self.egui_renderer.free_texture(&id);
        }
    }
}

/// Whether the game has the mouse, and the keys held since it got it.
#[derive(Default)]
struct Controls {
    captured: bool,
    held: HashSet<KeyCode>,
}

impl Controls {
    fn key(&mut self, key: KeyCode, pressed: bool) {
        if !pressed {
            self.held.remove(&key);
        } else if self.captured {
            self.held.insert(key);
        }
    }

    /// Where the held keys move the camera: X is right, Y is up and Z is forward.
    fn direction(&self) -> Vec3 {
        let axis = |positive, negative| {
            f32::from(self.held.contains(&positive)) - f32::from(self.held.contains(&negative))
        };
        Vec3::new(
            axis(KeyCode::KeyD, KeyCode::KeyA),
            axis(KeyCode::Space, KeyCode::ShiftLeft),
            axis(KeyCode::KeyW, KeyCode::KeyS),
        )
    }
}

/// Counts frames and updates the rate twice a second, so it can be read.
struct FrameRate {
    per_second: f32,
    frames: u32,
    since: Instant,
}

impl FrameRate {
    fn new(now: Instant) -> Self {
        Self {
            per_second: 0.0,
            frames: 0,
            since: now,
        }
    }

    fn add_frame(&mut self, now: Instant) {
        self.frames += 1;
        let elapsed = now - self.since;
        if elapsed >= Duration::from_millis(500) {
            self.per_second = self.frames as f32 / elapsed.as_secs_f32();
            self.frames = 0;
            self.since = now;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_move_only_while_the_mouse_is_captured() {
        let mut controls = Controls::default();
        controls.key(KeyCode::KeyW, true);
        assert_eq!(controls.direction(), Vec3::ZERO);

        controls.captured = true;
        controls.key(KeyCode::KeyW, true);
        controls.key(KeyCode::KeyA, true);
        controls.key(KeyCode::Space, true);
        assert_eq!(controls.direction(), Vec3::new(-1.0, 1.0, 1.0));

        controls.key(KeyCode::KeyW, false);
        controls.key(KeyCode::ShiftLeft, true);
        assert_eq!(controls.direction(), Vec3::NEG_X);
    }

    #[test]
    fn frame_rate_is_measured_over_half_a_second() {
        let start = Instant::now();
        let mut frame_rate = FrameRate::new(start);
        for frame in 1..=50 {
            frame_rate.add_frame(start + Duration::from_millis(10) * frame);
        }
        assert!((frame_rate.per_second - 100.0).abs() < 0.1);
    }
}
