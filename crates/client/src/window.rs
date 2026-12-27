//! The game window: input, timing and presenting frames.

use std::error::Error;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use game_draw::{Camera, Daylight, Highlight, Material, Scene};
use glam::{Vec3, Vec3Swizzles};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{DeviceEvent, DeviceId, ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::PhysicalKey;
use winit::window::{CursorGrabMode, Window, WindowId};

use crate::audio::Audio;
use crate::canvas::{self, Canvas, Frame};
use crate::control::Controls;
use crate::control::keys::{KeyUse, use_of};
use crate::game::bar::{self, Bar, BarFile};
use crate::game::noise::Noise;
use crate::game::session::{Hands, Session, Work};
use crate::game::time_skip::TimeSkip;
use crate::screens::hud::{self, Hud};
use crate::screens::icons::Icons;
use crate::screens::land::Sign;
use crate::screens::map::{Map, TILES};
use crate::screens::overlay::{self, Contents, Name};
use crate::screens::page::{self, Change, Page, PageKeys};
use crate::screens::start_page::{Joined, StartPage};
use crate::solo::Solo;
use crate::sound::Sound;
use crate::start_window::StartWindow;

/// How long to wait before trying again when the window cannot be drawn, such as when it is
/// hidden.
const RETRY_DELAY: Duration = Duration::from_millis(100);

/// Bytes of new terrain to accept in one frame. More could make the frame late.
pub const UPLOAD_LIMIT: u64 = 512 * 1024;

/// The size of the window if the screen has enough room, in points.
const SIZE: LogicalSize<f64> = LogicalSize::new(1280.0, 720.0);

/// Points that the taskbar or the menu bar and the title of the window can take from the height.
const BARS: f64 = 100.0;

/// If the window would not fit next to the bars of this screen.
fn is_small(screen: LogicalSize<f64>) -> bool {
    screen.width < SIZE.width || screen.height < SIZE.height + BARS
}

/// What the window shows first.
pub enum First {
    /// A game, and its files.
    Game(Box<Session>, Files),
    /// The page to choose a server.
    Page(Box<StartPage>),
}

/// Files of the client for this player in this world. `None` for what is not kept.
pub struct Files {
    pub bar: Option<PathBuf>,
    pub map: Option<PathBuf>,
}

/// Opens the window and runs the game until the window is closed. Players can fly only in a
/// solo game, and its world is saved at the end.
pub fn run(first: First, solo: Option<Solo>) -> Result<(), Box<dyn Error>> {
    let event_loop = EventLoop::new()?;
    let instance = canvas::instance(&event_loop);
    let mut app = App {
        instance,
        first: Some(first),
        solo,
        start: None,
        game: None,
        result: Ok(()),
    };
    event_loop.run_app(&mut app)?;
    app.result
}

struct App {
    instance: wgpu::Instance,
    /// Until the event loop has started.
    first: Option<First>,
    solo: Option<Solo>,
    /// Until the player is in a game, if the page to choose one is shown.
    start: Option<StartWindow>,
    /// After that, or once the event loop has started.
    game: Option<GameWindow>,
    /// Why the event loop was stopped.
    result: Result<(), Box<dyn Error>>,
}

impl App {
    fn fail(&mut self, event_loop: &ActiveEventLoop, error: Box<dyn Error>) {
        self.result = Err(error);
        event_loop.exit();
    }

    fn open(&mut self, event_loop: &ActiveEventLoop, first: First) -> Result<(), Box<dyn Error>> {
        let screen =
            (event_loop.primary_monitor()).or_else(|| event_loop.available_monitors().next());
        let is_small = screen.is_some_and(|it| is_small(it.size().to_logical(it.scale_factor())));
        let attributes = Window::default_attributes()
            .with_title("Game")
            .with_inner_size(SIZE)
            .with_maximized(is_small);
        #[cfg(windows)]
        let attributes = {
            use winit::platform::windows::{IconExtWindows, WindowAttributesExtWindows};
            // The number that `tools/windows-app.sh` gives it. Other builds have none.
            let icon = winit::window::Icon::from_resource(1, None).ok();
            (attributes.with_window_icon(icon.clone())).with_taskbar_icon(icon)
        };
        let canvas = Canvas::open(&self.instance, event_loop, attributes)?;
        // Empty until there is a world.
        let scene = Scene::new(&canvas.gpu, canvas.format());
        match first {
            First::Game(session, files) => {
                let solo = self.solo.is_some();
                self.game = Some(GameWindow::new(canvas, scene, *session, solo, files));
            }
            First::Page(page) => self.start = Some(StartWindow::new(canvas, scene, *page)?),
        }
        Ok(())
    }

    /// Goes on from the page to the game once the player is in one.
    fn follow_start(&mut self) {
        if let Some(joined) = self.start.as_mut().and_then(StartWindow::advance)
            && let Some(StartWindow { canvas, scene, .. }) = self.start.take()
        {
            let (session, materials, files) = self.enter(joined);
            let solo = self.solo.is_some();
            let mut game = GameWindow::new(canvas, scene, session, solo, files);
            game.start_world(&materials);
            self.game = Some(game);
        }
    }

    /// Keeps the player's own world, if it is one, until the window closes. Returns the rest: the
    /// game, the colors of its blocks and its files.
    fn enter(&mut self, joined: Joined) -> (Session, Vec<Material>, Files) {
        self.solo = joined.solo;
        let path = |folder| bar::path(folder, &joined.world, &joined.name);
        let files = Files {
            bar: path("bars"),
            map: path("maps"),
        };
        (joined.session, joined.materials, files)
    }

    /// Saves the player's own world.
    fn close_world(&mut self) {
        if let Some(Err(error)) = self.solo.take().map(Solo::stop) {
            if cfg!(target_os = "macos") {
                eprintln!("{error}");
            } else {
                self.result = Err(match &self.result {
                    Ok(()) => error,
                    Err(first) => format!("{first}\n\n{error}").into(),
                });
            }
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(first) = self.first.take()
            && let Err(error) = self.open(event_loop, first)
        {
            self.fail(event_loop, error);
        }
    }

    /// Runs however the game is closed. After Command-Q on a Mac, it is the last thing that runs,
    /// because `run_app` does not return.
    fn exiting(&mut self, _: &ActiveEventLoop) {
        if let Some(game) = &mut self.game {
            game.map.explored.save();
        }
        self.close_world();
    }

    /// Runs after all waiting events. Ticks are due even while the window is hidden.
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.follow_start();
        if let Some(start) = &self.start {
            event_loop.set_control_flow(ControlFlow::WaitUntil(start.next_look()));
        }
        if let Some(game) = &mut self.game {
            let wake_up = game.advance(Instant::now());
            event_loop.set_control_flow(ControlFlow::WaitUntil(wake_up));
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        if let Some(start) = &mut self.start {
            if event == WindowEvent::CloseRequested {
                event_loop.exit();
            } else if let Err(error) = start.window_event(&event) {
                self.fail(event_loop, error);
            }
        }
        let Some(game) = &mut self.game else {
            return;
        };
        let response = game
            .canvas
            .egui_input
            .on_window_event(&game.canvas.window, &event);
        // While the game has the mouse, there is no pointer that could be over the overlay.
        let for_overlay = response.consumed && !game.controls.captured;
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                game.canvas.resize(size);
            }
            WindowEvent::Focused(false) => game.release_mouse(),
            WindowEvent::MouseInput { state, button, .. } => {
                let pressed = state == ElementState::Pressed;
                if game.controls.captured {
                    game.controls.mouse(button, pressed);
                } else if pressed && !for_overlay && game.page.is_none() {
                    // This click only gives the mouse to the game.
                    game.capture_mouse();
                }
            }
            WindowEvent::MouseWheel { delta, .. } if game.controls.captured => {
                let scale = game.canvas.window.scale_factor();
                if game.bar.go_on(game.controls.wheel(delta, scale)) {
                    game.hear(vec![Noise::own(Sound::Choose)]);
                }
            }
            // Repeats of a held key would press it again after the keys were forgotten.
            WindowEvent::KeyboardInput { event, .. } if !event.repeat => {
                if let PhysicalKey::Code(key) = event.physical_key {
                    let context = game.canvas.egui_input.egui_ctx();
                    let open = game.page.as_ref().map(|page| page.keys(context));
                    let pressed = event.state.is_pressed();
                    match use_of(key, pressed, open, game.controls.captured) {
                        KeyUse::Nothing => {}
                        KeyUse::Open(keys) => game.open_page(keys),
                        KeyUse::ClosePage => game.close_page(),
                        KeyUse::FreeMouse => game.release_mouse(),
                        KeyUse::Map => game.map.is_hidden = !game.map.is_hidden,
                        KeyUse::Sound => game.audio.toggle(),
                        KeyUse::Fly => game.controls.toggle_flight(game.solo),
                        KeyUse::SkipTime => {
                            let now = Instant::now();
                            if let Some(world) = game.session.game_mut() {
                                game.time_skip.go_on(world.clock(now), now);
                            }
                        }
                        KeyUse::Choose(place) => {
                            if let Some(Page::Inventory(page)) = &mut game.page {
                                page.press(place);
                            } else if game.bar.choose(place) {
                                game.hear(vec![Noise::own(Sound::Choose)]);
                            }
                        }
                        KeyUse::Move => game.controls.key(key, pressed),
                    }
                }
            }
            WindowEvent::RedrawRequested => match game.draw() {
                // Presenting waits for the display, so this does not run too fast.
                Ok(true) => game.canvas.window.request_redraw(),
                Ok(false) => game.draw_at = Some(Instant::now() + RETRY_DELAY),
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
    canvas: Canvas,
    scene: Scene,
    session: Session,
    camera: Camera,
    controls: Controls,
    solo: bool,
    time_skip: TimeSkip,
    bar: Bar,
    bar_file: BarFile,
    audio: Audio,
    /// While it is open. Then the mouse is free.
    page: Option<Page>,
    map: Map,
    sign: Sign,
    /// Of the items in the current game, once there is one.
    icons: Option<Icons>,
    /// When to try again to draw the window, if that failed.
    draw_at: Option<Instant>,
    frame_rate: FrameRate,
}

impl GameWindow {
    fn new(canvas: Canvas, scene: Scene, session: Session, solo: bool, files: Files) -> Self {
        let (bar_file, bar) = BarFile::open(files.bar);
        Self {
            scene,
            session,
            canvas,
            camera: Camera::new(Vec3::ZERO, 0.0, 0.0),
            controls: Controls::default(),
            solo,
            time_skip: TimeSkip::new(solo),
            bar,
            bar_file,
            audio: Audio::start(),
            page: None,
            map: Map::new(files.map),
            sign: Sign::default(),
            icons: None,
            draw_at: None,
            frame_rate: FrameRate::new(Instant::now()),
        }
    }

    /// Shows the world of the game that the session just joined. `materials` are the colors of its
    /// blocks.
    fn start_world(&mut self, materials: &[Material]) {
        self.scene.start_world(&self.canvas.gpu, materials);
        self.sign = Sign::default();
        if let Some(game) = self.session.game_mut() {
            self.map.start(&game.catalog, &game.numbers);
            self.map.enter(game.identity, game.start.xz());
            let renderer = &mut self.canvas.egui_renderer;
            let icons = Icons::new(&self.canvas.gpu, &self.scene, renderer, &game.catalog);
            if let Some(old) = self.icons.replace(icons) {
                renderer.free_texture(&old.texture);
            }
            // The items, recipes and pictures can be others now.
            self.controls.chosen = Hands::default();
            if let (Some(page), Some(icons)) = (&mut self.page, &self.icons) {
                page.restart(game, icons, &self.bar);
            }
        }
    }

    fn capture_mouse(&mut self) {
        // Each platform supports only one of these.
        let grabbed = self
            .canvas
            .window
            .set_cursor_grab(CursorGrabMode::Locked)
            .or_else(|_| self.canvas.window.set_cursor_grab(CursorGrabMode::Confined));
        match grabbed {
            Ok(()) => {
                self.canvas.window.set_cursor_visible(false);
                self.controls.captured = true;
            }
            Err(error) => eprintln!("cannot capture the mouse: {error}"),
        }
    }

    fn release_mouse(&mut self) {
        if self.controls.captured {
            self.controls.release();
            self.show_cursor();
        }
    }

    fn show_cursor(&self) {
        if let Err(error) = self.canvas.window.set_cursor_grab(CursorGrabMode::None) {
            eprintln!("cannot release the mouse: {error}");
        }
        self.canvas.window.set_cursor_visible(true);
    }

    /// Opens the page of a key, unless the key is for the door or the storage that the player looks
    /// at. Nothing happens if the player is in no game yet.
    fn open_page(&mut self, keys: PageKeys) {
        if let (Some(game), Some(icons)) = (self.session.game_mut(), &self.icons) {
            if keys == PageKeys::Other && self.controls.use_target(game, &self.camera) {
                return;
            }
            let new = Page::new(keys, game, icons, &self.bar);
            page::open(&mut self.page, new, &mut self.controls);
            self.show_cursor();
        }
    }

    fn close_page(&mut self) {
        self.page = None;
        if let Some(game) = self.session.game_mut() {
            game.close_storage();
        }
        self.capture_mouse();
    }

    /// Takes in news from the server and moves the player. Returns when to do so again.
    fn advance(&mut self, now: Instant) -> Instant {
        if let Some(materials) = self.session.receive() {
            self.start_world(&materials);
        }
        let mut item = None;
        let mut change = Change::Nothing;
        if let Some(game) = self.session.game_mut() {
            self.bar.update(&game.catalog, &game.inventory);
            if let Some(icons) = &self.icons {
                let (page, bar) = (&mut self.page, &mut self.bar);
                change = page::follow(page, game, icons, bar, &mut self.controls);
            }
            self.bar_file.follow(&self.bar);
            let has = |item: &&str| game.inventory.count(item) > 0;
            item = (self.bar.item().filter(has)).and_then(|item| game.numbers.number(item));
        }
        match change {
            Change::Nothing => {}
            Change::Opened => self.show_cursor(),
            // The player can be in another window, which must keep the mouse.
            Change::Closed if self.canvas.window.has_focus() => self.capture_mouse(),
            Change::Closed => {}
        }
        if let Some(look) = self.session.take_first_look() {
            (self.camera.yaw, self.camera.pitch) = (look.yaw as f32, look.pitch as f32);
        }
        let input = self.controls.input(&self.camera);
        if self.session.tick(now, input, self.controls.hands(item)) {
            self.controls.forget_taps();
        }
        if let Some(game) = self.session.game_mut() {
            self.sign.follow(game, self.page.is_some(), now);
            let noises = game.take_noises();
            self.hear(noises);
        }
        if self.draw_at.is_some_and(|at| at <= now) {
            self.draw_at = None;
            self.canvas.window.request_redraw();
        }
        self.session.next_tick()
    }

    fn hear(&self, noises: Vec<Noise>) {
        self.audio.play(noises, &self.camera);
    }

    /// Draws a frame. Returns false if the window cannot be drawn now, and true if the next
    /// frame should follow at once.
    fn draw(&mut self) -> Result<bool, Box<dyn Error>> {
        let now = Instant::now();
        let (frame, outdated) = match self.canvas.frame()? {
            Frame::Ready { frame, outdated } => (frame, outdated),
            Frame::Again => return Ok(true),
            Frame::NotNow => return Ok(false),
        };
        self.frame_rate.add_frame(now);

        let mut status = vec![format!("{:.0} frames/s", self.frame_rate.per_second)];
        if let Some(eyes) = self.session.eyes(now) {
            self.camera.position = eyes;
            let [x, y, z] = eyes.to_array();
            status.push(format!("x {x:.1}  y {y:.1}  z {z:.1}"));
            if self.controls.flying {
                status.push("Flying: press F to stop".to_owned());
            }
        }
        status.extend(self.audio.status());
        let digging = self.session.digging(now);
        let mut hud = None;
        self.scene.highlighted = None;
        let mut players = Vec::new();
        let mut animals = Vec::new();
        let mut names = Vec::new();
        let mut daylight = Daylight::default();
        if let Some(game) = self.session.game_mut() {
            let clock = self.time_skip.apply(game.clock(now));
            daylight = Daylight::at(&clock);
            status.extend(self.time_skip.notice(now));
            status.extend(overlay::clock_lines(&clock));
            (self.scene).update(
                &self.canvas.gpu,
                &mut game.terrain,
                &self.camera,
                UPLOAD_LIMIT,
            );
            game.walk_others(now);
            for (player, name) in game.others(now) {
                names.extend(Name::above(&player, name, &self.camera, &game.terrain));
                players.push(player);
            }
            animals.extend(game.animals(now));
            self.map.explore(self.camera.position.xz(), now);
            self.map.explored.meet(game.herds());
            let others = players.iter().map(|player| player.head().xz()).collect();
            let (terrain, owners) = (&game.terrain, game.owners());
            (self.map).show(terrain, owners, self.camera.yaw, others, TILES);
            if let (false, Some(icons)) = (self.page.is_some(), &self.icons) {
                let eye = self.camera.position.as_dvec3();
                let (yaw, pitch) = (self.camera.yaw.into(), self.camera.pitch.into());
                let target = match game.target_animal(eye, yaw, pitch) {
                    Some(animal) => Some(Work::Shear(animal)),
                    None => (game.target(eye, yaw, pitch)).map(|target| Work::Dig(target.block)),
                };
                // While walking, this can be ahead of what is dug for a moment.
                let progress = digging
                    .filter(|(work, _)| target == Some(*work))
                    .map(|(_, part)| part);
                if let Some(Work::Dig(block)) = target {
                    let done = progress.unwrap_or(0.0);
                    self.scene.highlighted = Some(Highlight::new(&game.terrain, block, done));
                }
                let mut shown = Hud::new(
                    &self.bar,
                    icons,
                    &game.catalog,
                    &game.inventory,
                    progress,
                    &game.notices,
                    now,
                );
                if let Some(Work::Shear(animal)) = target {
                    shown.hint = Some(hud::shear_hint(game.animal_regrows(animal, now)));
                }
                hud = Some(shown);
            }
        }

        let mut figures = players;
        figures.append(&mut animals);
        let mut encoder = self
            .canvas
            .gpu
            .device
            .create_command_encoder(&Default::default());
        self.scene.draw(
            &self.canvas.gpu,
            &mut encoder,
            &frame.texture,
            &self.camera,
            &daylight,
            &figures,
        );
        let platform_output = overlay::draw(
            &self.canvas.egui_input.egui_ctx().clone(),
            &mut self.canvas.egui_renderer,
            &self.canvas.gpu,
            &mut encoder,
            &frame.texture,
            self.canvas.egui_input.take_egui_input(&self.canvas.window),
            &mut Contents {
                camera: &self.camera,
                status,
                message: self.session.message(now).as_ref(),
                names: &names,
                hud: hud.as_ref(),
                page: self.page.as_mut(),
                map: &mut self.map,
                sign: self.sign.shown(now),
            },
        );
        self.controls.choose(self.page.as_mut());
        // egui shows the cursor when it changes it, so leave it alone while it is captured.
        if !self.controls.captured {
            self.canvas
                .egui_input
                .handle_platform_output(&self.canvas.window, platform_output);
        }
        self.canvas.show(encoder, frame, outdated);
        Ok(true)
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
    use game_server::{ClockOptions, WorldFile};

    use super::*;
    use crate::login::Login;

    #[tokio::test]
    async fn the_own_world_runs_until_the_window_closes_and_is_then_saved() {
        let folder = tempfile::TempDir::new().unwrap();
        let file = folder.path().join("world.db");
        let solo = Solo::start(Some(&file), None, ClockOptions::default(), true).unwrap();
        let name = "Ann".to_owned();
        let session = Session::new(solo.url.clone(), name.clone(), Login::None, true).unwrap();
        let mut app = App {
            instance: wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle()),
            first: None,
            solo: None,
            start: None,
            game: None,
            result: Ok(()),
        };

        let _game = app.enter(Joined {
            session,
            materials: Vec::new(),
            world: "a world".to_owned(),
            name,
            solo: Some(solo),
        });
        assert!(app.solo.is_some());
        assert!(WorldFile::open(&file, None).is_err(), "it is in use");

        app.close_world();
        assert!(app.result.is_ok());
        WorldFile::open(&file, None).unwrap();
    }

    #[test]
    fn a_window_that_does_not_fit_the_screen_fills_it() {
        for (width, height, small) in [
            (1024.0, 768.0, true),
            (1366.0, 768.0, true),
            // 1920 x 1080 pixels at 150% and at 125%.
            (1280.0, 720.0, true),
            (1536.0, 864.0, false),
            (1440.0, 900.0, false),
        ] {
            let screen = LogicalSize::new(width, height);
            assert_eq!(is_small(screen), small, "{screen:?}");
        }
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
