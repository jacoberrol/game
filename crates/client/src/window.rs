//! The game window: input, timing and presenting frames.

use std::collections::HashSet;
use std::error::Error;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use game_core::movement::{Flight, Input};
use game_core::position::BlockPos;
use game_draw::{Camera, Daylight, Highlight, Material, Scene};
use game_proto::TurnDoor;
use glam::{Vec3, Vec3Swizzles};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{
    DeviceEvent, DeviceId, ElementState, MouseButton, MouseScrollDelta, WindowEvent,
};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{CursorGrabMode, Window, WindowId};

use crate::audio::Audio;
use crate::bar::{self, Bar, BarFile};
use crate::canvas::{self, Canvas, Frame};
use crate::hud::Hud;
use crate::icons::Icons;
use crate::land::Sign;
use crate::map::{Map, TILES};
use crate::noise::Noise;
use crate::overlay::{self, Contents, Name};
use crate::page::{self, Change, Page, PageKeys};
use crate::session::{Game, Hands, Session, StorageUse};
use crate::solo::Solo;
use crate::sound::Sound;
use crate::start_page::{Joined, StartPage};
use crate::start_window::StartWindow;
use crate::time_skip::TimeSkip;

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
            self.map.explore(self.camera.position.xz(), now);
            let is_shown = match self.page {
                None => !self.map.is_hidden,
                Some(Page::Land(_)) => true,
                Some(_) => false,
            };
            if is_shown {
                let others = players.iter().map(|player| player.head().xz()).collect();
                let (terrain, owners) = (&game.terrain, game.owners());
                (self.map).show(terrain, owners, self.camera.yaw, others, TILES);
            }
            if let (false, Some(icons)) = (self.page.is_some(), &self.icons) {
                let eye = self.camera.position.as_dvec3();
                let (yaw, pitch) = (self.camera.yaw.into(), self.camera.pitch.into());
                let target = game.target(eye, yaw, pitch).map(|target| target.block);
                // While walking, this can be ahead of what is dug for a moment.
                let progress = digging
                    .filter(|(block, _)| target == Some(*block))
                    .map(|(_, part)| part);
                self.scene.highlighted = target
                    .map(|block| Highlight::new(&game.terrain, block, progress.unwrap_or(0.0)));
                hud = Some(Hud::new(
                    &self.bar,
                    icons,
                    &game.catalog,
                    &game.inventory,
                    progress,
                    &game.notices,
                    now,
                ));
            }
        }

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
            &players,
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

/// What to do when a key is pressed or let go.
#[derive(Debug, PartialEq)]
enum KeyUse {
    Nothing,
    Open(PageKeys),
    ClosePage,
    FreeMouse,
    /// Hides or shows the small map.
    Map,
    Sound,
    Fly,
    SkipTime,
    /// A place in the bar.
    Choose(usize),
    /// For [`Controls::key`].
    Move,
}

/// `open` is `None` if there is no page.
fn use_of(key: KeyCode, pressed: bool, open: Option<PageKeys>, captured: bool) -> KeyUse {
    if let Some(open) = open {
        // Everything else is for the page itself.
        return match (key, open) {
            _ if !pressed => KeyUse::Nothing,
            (KeyCode::Escape, _) => KeyUse::ClosePage,
            _ if page_of(key) == Some(open) => KeyUse::ClosePage,
            (KeyCode::KeyM, PageKeys::Land) => KeyUse::ClosePage,
            (_, PageKeys::Inventory) => place_of(key).map_or(KeyUse::Nothing, KeyUse::Choose),
            _ => KeyUse::Nothing,
        };
    }
    match key {
        // Letting go of the key that closed the page must not free the mouse again.
        _ if !pressed => KeyUse::Move,
        KeyCode::Escape => KeyUse::FreeMouse,
        KeyCode::KeyM => KeyUse::Map,
        KeyCode::KeyN => KeyUse::Sound,
        KeyCode::KeyF => KeyUse::Fly,
        KeyCode::KeyT => KeyUse::SkipTime,
        _ => (page_of(key).map(KeyUse::Open))
            .or(place_of(key).filter(|_| captured).map(KeyUse::Choose))
            .unwrap_or(KeyUse::Move),
    }
}

/// The page that a key opens and closes.
fn page_of(key: KeyCode) -> Option<PageKeys> {
    match key {
        KeyCode::KeyE => Some(PageKeys::Other),
        KeyCode::KeyI => Some(PageKeys::Inventory),
        KeyCode::KeyL => Some(PageKeys::Land),
        _ => None,
    }
}

/// The place in the bar that a number key chooses.
fn place_of(key: KeyCode) -> Option<usize> {
    use KeyCode::*;
    let keys = [
        Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9, Digit0,
    ];
    keys.iter().position(|number| *number == key)
}

/// How far to move two fingers for one place in the bar, in points.
const SWIPE: f64 = 30.0;

/// Whether the game has the mouse, and the keys and buttons held since it got it.
#[derive(Default)]
pub struct Controls {
    pub captured: bool,
    /// Stays on until the player ends it, also while a page is open.
    flying: bool,
    held: HashSet<KeyCode>,
    /// Keys pressed since the last tick, so that a short press between two ticks counts.
    tapped: HashSet<KeyCode>,
    digging: bool,
    /// The same as `tapped` for the buttons that dig and place.
    dig_tapped: bool,
    place_tapped: bool,
    /// What the player chose in a page since the last tick, or the storage to open.
    chosen: Hands,
    /// The door to open or close in the next tick.
    pub door: Option<TurnDoor>,
    /// What the wheel turned that is not a whole place yet.
    turned: f64,
}

impl Controls {
    /// Gives the mouse back, and forgets the pressed keys.
    pub fn release(&mut self) {
        *self = Self {
            flying: self.flying,
            ..Self::default()
        };
    }

    /// Starts or stops to fly, which only a `solo` game allows. Keys must be pressed again to
    /// count.
    fn toggle_flight(&mut self, solo: bool) {
        if solo && self.captured {
            *self = Self {
                captured: true,
                flying: !self.flying,
                ..Self::default()
            };
        }
    }

    /// Turns the door or opens the storage that the camera looks at in the next tick. Returns
    /// whether there is one. The page of a storage opens once the server has sent the contents.
    pub fn use_target(&mut self, game: &Game, camera: &Camera) -> bool {
        let eye = camera.position.as_dvec3();
        let (yaw, pitch) = (camera.yaw.into(), camera.pitch.into());
        if let Some(door) = game.target_door(eye, yaw, pitch) {
            self.door = Some(door);
        } else if let Some(block) = game.target_storage(eye, yaw, pitch) {
            self.open_storage(block);
        } else {
            return false;
        }
        true
    }

    /// Opens a storage in the next tick.
    pub fn open_storage(&mut self, block: BlockPos) {
        self.chosen.storage = Some(StorageUse::Open(block));
    }

    /// Takes over what the player chose in the open page.
    pub fn choose(&mut self, page: Option<&mut Page>) {
        if let Some(page) = page {
            page.choose(&mut self.chosen);
        }
    }

    /// Presses since the last tick no longer count.
    pub fn forget_taps(&mut self) {
        self.tapped.clear();
        (self.dig_tapped, self.place_tapped) = (false, false);
        (self.chosen, self.door) = (Hands::default(), None);
    }

    fn mouse(&mut self, button: MouseButton, pressed: bool) {
        let pressed = pressed && self.captured;
        match button {
            MouseButton::Left => {
                self.digging = pressed;
                self.dig_tapped |= pressed;
            }
            MouseButton::Right => self.place_tapped |= pressed,
            _ => {}
        }
    }

    /// How many places in the bar to go on. `scale` is the number of pixels in a point.
    fn wheel(&mut self, delta: MouseScrollDelta, scale: f64) -> i32 {
        self.turned -= match delta {
            MouseScrollDelta::LineDelta(_, lines) => f64::from(lines),
            MouseScrollDelta::PixelDelta(pixels) => pixels.y / scale / SWIPE,
        };
        let places = self.turned.trunc();
        self.turned -= places;
        places as i32
    }

    /// What the player does in the next tick with the chosen item.
    pub fn hands(&self, item: Option<u16>) -> Hands {
        Hands {
            dig: self.digging || self.dig_tapped,
            place: item.filter(|_| self.place_tapped),
            door: self.door,
            ..self.chosen
        }
    }

    pub fn key(&mut self, key: KeyCode, pressed: bool) {
        if !pressed {
            self.held.remove(&key);
        } else if self.captured {
            self.held.insert(key);
            self.tapped.insert(key);
        }
    }

    /// What the player wants to do in the next tick.
    pub fn input(&self, camera: &Camera) -> Input {
        let pressed = |key| self.held.contains(&key) || self.tapped.contains(&key);
        let axis = |positive, negative| f64::from(pressed(positive)) - f64::from(pressed(negative));
        let either = |keys: [KeyCode; 2]| keys.into_iter().any(pressed);
        let down = either([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
        let flight = Flight {
            up: f64::from(pressed(KeyCode::Space)) - f64::from(down),
            fast: either([KeyCode::ControlLeft, KeyCode::ControlRight]),
        };
        Input {
            right: axis(KeyCode::KeyD, KeyCode::KeyA),
            forward: axis(KeyCode::KeyW, KeyCode::KeyS),
            jump: pressed(KeyCode::Space),
            yaw: camera.yaw.into(),
            pitch: camera.pitch.into(),
            fly: self.flying.then_some(flight),
        }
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
    use game_core::catalog::{Catalog, ITEMS};
    use game_core::inventory::Inventory;
    use game_proto::Craft;
    use game_server::{ClockOptions, WorldFile};

    use super::*;
    use crate::login::Login;
    use crate::menu::Menu;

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
    fn keys_move_only_while_the_mouse_is_captured() {
        let camera = Camera::new(Vec3::ZERO, 1.0, 0.5);
        let looking = Input {
            yaw: 1.0,
            pitch: 0.5,
            ..Default::default()
        };
        let mut controls = Controls::default();
        controls.key(KeyCode::KeyW, true);
        assert_eq!(controls.input(&camera), looking);

        controls.captured = true;
        controls.key(KeyCode::KeyW, true);
        controls.key(KeyCode::KeyA, true);
        controls.key(KeyCode::Space, true);
        let expected = Input {
            right: -1.0,
            forward: 1.0,
            jump: true,
            ..looking
        };
        assert_eq!(controls.input(&camera), expected);

        // A short press counts until the next tick.
        controls.key(KeyCode::Space, false);
        assert_eq!(controls.input(&camera), expected);
        controls.tapped.clear();
        let expected = Input {
            jump: false,
            ..expected
        };
        assert_eq!(controls.input(&camera), expected);
    }

    #[test]
    fn keys_do_nothing_else_while_a_page_is_open() {
        use KeyCode::*;
        let all = [
            Escape, KeyE, KeyF, KeyM, KeyW, Space, Digit1, Digit0, KeyT, KeyI, KeyL, KeyN,
        ];
        let uses = |open: Option<PageKeys>, pressed| {
            let use_of = |key| use_of(key, pressed, open, open.is_none());
            (all.map(use_of).into_iter())
                .zip(all)
                .filter(|(what, _)| *what != KeyUse::Nothing)
                .collect::<Vec<_>>()
        };
        let closes = |key| (KeyUse::ClosePage, key);
        // Such as the i and the numbers of a name.
        assert_eq!(uses(Some(PageKeys::Typing), true), [closes(Escape)]);
        let other = uses(Some(PageKeys::Other), true);
        assert_eq!(other, [closes(Escape), closes(KeyE)]);
        let choose = |place, key| (KeyUse::Choose(place), key);
        assert_eq!(
            uses(Some(PageKeys::Inventory), true),
            [
                closes(Escape),
                choose(0, Digit1),
                choose(9, Digit0),
                closes(KeyI)
            ]
        );
        let land = uses(Some(PageKeys::Land), true);
        assert_eq!(land, [closes(Escape), closes(KeyM), closes(KeyL)]);
        for open in [
            PageKeys::Typing,
            PageKeys::Inventory,
            PageKeys::Land,
            PageKeys::Other,
        ] {
            assert_eq!(uses(Some(open), false), []);
        }

        let closed = uses(None, true);
        assert_eq!(closed[1], (KeyUse::Open(PageKeys::Other), KeyE));
        assert_eq!(closed[3], (KeyUse::Map, KeyM));
        assert_eq!(closed[11], (KeyUse::Sound, KeyN));
        assert_eq!(closed[7], (KeyUse::Choose(9), Digit0));
        assert_eq!(closed[8], (KeyUse::SkipTime, KeyT));
        assert_eq!(closed[9], (KeyUse::Open(PageKeys::Inventory), KeyI));
        assert_eq!(closed[10], (KeyUse::Open(PageKeys::Land), KeyL));
        // Otherwise, letting go of Escape after closing the menu would free the mouse.
        assert!((uses(None, false).iter()).all(|(what, _)| *what == KeyUse::Move));
    }

    #[test]
    fn a_player_stops_walking_and_digging_when_a_page_opens() {
        let catalog = Catalog::parse(&ITEMS).unwrap();
        let icons = Icons::not_drawn(&catalog);
        let menu = Menu::new(&icons, &catalog, &Inventory::new(9), String::new());
        let camera = Camera::new(Vec3::ZERO, 0.0, 0.0);
        let mut controls = Controls {
            captured: true,
            ..Controls::default()
        };
        controls.key(KeyCode::KeyW, true);
        controls.mouse(MouseButton::Left, true);
        controls.forget_taps();
        assert_eq!(controls.input(&camera).forward, 1.0);
        assert!(controls.hands(None).dig);
        controls.key(KeyCode::Space, true);

        let mut page = None;
        page::open(&mut page, Page::Crafting(menu), &mut controls);

        assert!(page.is_some());
        assert!(!controls.captured);
        // Although the key is still down.
        assert_eq!(controls.input(&camera), Input::default());
        assert_eq!(controls.hands(None), Hands::default());
        // Also after closing the page, until it is pressed again.
        controls.captured = true;
        assert_eq!(controls.input(&camera), Input::default());
    }

    #[test]
    fn a_flight_goes_on_until_it_is_ended_and_never_starts_on_a_shared_server() {
        let camera = Camera::new(Vec3::ZERO, 0.0, 0.0);
        let mut controls = Controls {
            captured: true,
            ..Controls::default()
        };
        controls.key(KeyCode::KeyW, true);
        let walking = controls.input(&camera);
        controls.toggle_flight(false);
        assert_eq!(controls.input(&camera), walking);

        controls.toggle_flight(true);
        let stays = Input {
            fly: Some(Flight::default()),
            ..Input::default()
        };
        // The keys from before no longer count.
        assert_eq!(controls.input(&camera), stays);
        for (key, up, fast) in [
            (KeyCode::Space, 1.0, false),
            (KeyCode::ShiftLeft, -1.0, false),
            (KeyCode::ControlRight, 0.0, true),
        ] {
            controls.key(key, true);
            let input = controls.input(&camera);
            assert_eq!(input.fly, Some(Flight { up, fast }), "{key:?}");
            // As when a page opens.
            controls.release();
            assert_eq!(controls.input(&camera), stays);
            controls.toggle_flight(true);
            assert_eq!(controls.input(&camera), stays, "the page has the keys");
            controls.captured = true;
        }

        controls.toggle_flight(true);
        assert_eq!(controls.input(&camera), Input::default());
        assert!(controls.captured);
    }

    #[test]
    fn a_choice_in_the_menu_is_made_once_and_also_after_closing_it() {
        let craft = Craft {
            recipe: 2,
            times: 3,
        };
        let mut controls = Controls {
            chosen: Hands {
                craft: Some(craft),
                ..Hands::default()
            },
            ..Controls::default()
        };
        // Closing the menu gives the mouse back to the game.
        controls.captured = true;
        assert_eq!(controls.hands(None).craft, Some(craft));
        controls.forget_taps();
        assert_eq!(controls.hands(None), Hands::default());
    }

    #[test]
    fn buttons_dig_and_place_only_while_the_mouse_is_captured() {
        let mut controls = Controls::default();
        controls.mouse(MouseButton::Left, true);
        controls.mouse(MouseButton::Right, true);
        assert_eq!(controls.hands(Some(3)), Hands::default());

        controls.captured = true;
        controls.mouse(MouseButton::Left, true);
        controls.mouse(MouseButton::Right, true);
        let both = Hands {
            dig: true,
            place: Some(3),
            ..Hands::default()
        };
        assert_eq!(controls.hands(Some(3)), both);
        assert_eq!(controls.hands(None).place, None);
        // Digging goes on, and placing happens once for each click.
        controls.forget_taps();
        let digs = Hands {
            place: None,
            ..both
        };
        assert_eq!(controls.hands(Some(3)), digs);
        controls.mouse(MouseButton::Left, false);
        assert_eq!(controls.hands(Some(3)), Hands::default());

        // A short click between two ticks counts.
        controls.mouse(MouseButton::Left, true);
        controls.mouse(MouseButton::Left, false);
        assert_eq!(controls.hands(Some(3)), digs);
    }

    #[test]
    fn the_wheel_adds_up_small_turns() {
        let mut controls = Controls::default();
        assert_eq!(
            controls.wheel(MouseScrollDelta::LineDelta(0.0, -1.0), 2.0),
            1
        );
        assert_eq!(
            controls.wheel(MouseScrollDelta::LineDelta(0.0, 2.0), 2.0),
            -2
        );
        // Two fingers on a screen with small pixels.
        let mut swipe = |y| {
            let delta = winit::dpi::PhysicalPosition::new(0.0, y);
            controls.wheel(MouseScrollDelta::PixelDelta(delta), 2.0)
        };
        assert_eq!([swipe(-45.0), swipe(-45.0), swipe(-45.0)], [0, 1, 1]);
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
