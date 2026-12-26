//! The window while the player chooses a server and until the server lets them in.

use std::error::Error;
use std::time::{Duration, Instant};

use game_draw::Scene;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;

use crate::backdrop::{Backdrop, WORK_TIME};
use crate::canvas::{Canvas, Frame};
use crate::screens::overlay;
use crate::screens::start_page::{Joined, ROOM, StartPage};
use crate::window::UPLOAD_LIMIT;

/// How often to look for an answer of the server, and to try again to draw a hidden window.
const LOOK_TIME: Duration = Duration::from_millis(50);

pub struct StartWindow {
    pub canvas: Canvas,
    pub scene: Scene,
    backdrop: Backdrop,
    page: StartPage,
    /// The last try to draw the window failed.
    is_hidden: bool,
}

impl StartWindow {
    pub fn new(canvas: Canvas, mut scene: Scene, page: StartPage) -> Result<Self, Box<dyn Error>> {
        let size = LogicalSize::new(ROOM.x, ROOM.y);
        canvas.window.set_min_inner_size(Some(size));
        Ok(Self {
            backdrop: Backdrop::new(&canvas.gpu, &mut scene)?,
            canvas,
            scene,
            page,
            is_hidden: false,
        })
    }

    /// Goes on with what the player chose, and returns the game once there is one.
    pub fn advance(&mut self) -> Option<Joined> {
        if std::mem::take(&mut self.is_hidden) {
            self.canvas.window.request_redraw();
        }
        let joined = self.page.advance();
        if joined.is_some() {
            self.canvas
                .window
                .set_min_inner_size(None::<LogicalSize<f32>>);
        }
        joined
    }

    /// When to call [`advance`](Self::advance) again.
    pub fn next_look(&self) -> Instant {
        Instant::now() + LOOK_TIME
    }

    pub fn window_event(&mut self, event: &WindowEvent) -> Result<(), Box<dyn Error>> {
        let canvas = &mut self.canvas;
        let _ = canvas.egui_input.on_window_event(&canvas.window, event);
        match event {
            WindowEvent::Resized(size) => canvas.resize(*size),
            WindowEvent::RedrawRequested => self.draw()?,
            _ => {}
        }
        Ok(())
    }

    fn draw(&mut self) -> Result<(), Box<dyn Error>> {
        let canvas = &mut self.canvas;
        let (frame, outdated) = match canvas.frame()? {
            Frame::Ready { frame, outdated } => (frame, outdated),
            Frame::Again => {
                canvas.window.request_redraw();
                return Ok(());
            }
            Frame::NotNow => {
                self.is_hidden = true;
                return Ok(());
            }
        };
        self.backdrop.grow(WORK_TIME);
        let mut encoder = (canvas.gpu.device).create_command_encoder(&Default::default());
        let (gpu, target) = (&canvas.gpu, &frame.texture);
        (self.backdrop).draw(gpu, &mut self.scene, &mut encoder, target, UPLOAD_LIMIT);
        let output = overlay::paint(
            &canvas.egui_input.egui_ctx().clone(),
            &mut canvas.egui_renderer,
            gpu,
            &mut encoder,
            target,
            canvas.egui_input.take_egui_input(&canvas.window),
            |ui| self.page.draw(ui, ui.ctx().content_rect()),
        );
        (canvas.egui_input).handle_platform_output(&canvas.window, output);
        canvas.show(encoder, frame, outdated);
        canvas.window.request_redraw();
        Ok(())
    }
}
