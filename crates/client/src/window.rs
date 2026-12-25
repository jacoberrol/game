//! The game window: input, timing and presenting frames.

use std::collections::HashSet;
use std::error::Error;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use game_core::movement::Input;
use game_core::position::BlockPos;
use game_proto::{Craft, TurnDoor};
use glam::Vec3;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalSize};
use winit::event::{
    DeviceEvent, DeviceId, ElementState, MouseButton, MouseScrollDelta, WindowEvent,
};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{CursorGrabMode, Window, WindowId};

use crate::audio::Audio;
use crate::bar::{Bar, BarFile};
use crate::camera::Camera;
use crate::flight::Flight;
use crate::highlight::Highlight;
use crate::hud::Hud;
use crate::icons::Icons;
use crate::inventory::InventoryPage;
use crate::light::Daylight;
use crate::menu::Menu;
use crate::noise::Noise;
use crate::overlay::{self, Contents, Name};
use crate::page::{self, Change, Page, PageKeys};
use crate::render::{Gpu, Scene};
use crate::session::{Game, Hands, Session, StorageUse};
use crate::solo::Solo;
use crate::sound::Sound;
use crate::time_skip::TimeSkip;

/// How long to wait before trying again when the window cannot be drawn, such as when it is
/// hidden.
const RETRY_DELAY: Duration = Duration::from_millis(100);

/// Bytes of new terrain to accept in one frame. More could make the frame late.
const UPLOAD_LIMIT: u64 = 512 * 1024;

/// Opens the window and runs the game until the window is closed. Only a solo game has
/// the flying camera, and its world is saved at the end. `bar` is the file that keeps the bar.
pub fn run(
    session: Session,
    solo: Option<Solo>,
    bar: Option<PathBuf>,
) -> Result<(), Box<dyn Error>> {
    let event_loop = EventLoop::new()?;
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle_from_env(
        Box::new(event_loop.owned_display_handle()),
    ));
    let mut app = App {
        instance,
        session: Some(session),
        solo,
        bar,
        game: None,
        result: Ok(()),
    };
    event_loop.run_app(&mut app)?;
    app.result
}

struct App {
    instance: wgpu::Instance,
    /// Moves to the game window once that opens.
    session: Option<Session>,
    solo: Option<Solo>,
    /// The file that keeps the bar.
    bar: Option<PathBuf>,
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
        if let Some(session) = self.session.take() {
            let (solo, bar) = (self.solo.is_some(), self.bar.take());
            match GameWindow::open(&self.instance, event_loop, session, solo, bar) {
                Ok(game) => self.game = Some(game),
                Err(error) => self.fail(event_loop, error),
            }
        }
    }

    /// Runs however the game is closed. After Command-Q on a Mac, it is the last thing that runs,
    /// because `run_app` does not return.
    fn exiting(&mut self, _: &ActiveEventLoop) {
        if let Some(Err(error)) = self.solo.take().map(Solo::stop) {
            eprintln!("{error}");
        }
    }

    /// Runs after all waiting events. Ticks are due even while the window is hidden.
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(game) = &mut self.game {
            let wake_up = game.advance(Instant::now());
            event_loop.set_control_flow(ControlFlow::WaitUntil(wake_up));
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(game) = &mut self.game else {
            return;
        };
        let response = game.egui_input.on_window_event(&game.window, &event);
        // While the game has the mouse, there is no pointer that could be over the overlay.
        let for_overlay = response.consumed && !game.controls.captured;
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                game.resize(size);
                game.window.request_redraw();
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
                let scale = game.window.scale_factor();
                if game.bar.go_on(game.controls.wheel(delta, scale)) {
                    game.hear(vec![Noise::own(Sound::Choose)]);
                }
            }
            // Repeats of a held key would press it again after switching the camera.
            WindowEvent::KeyboardInput { event, .. } if !event.repeat => {
                if let PhysicalKey::Code(key) = event.physical_key {
                    let context = game.egui_input.egui_ctx();
                    let open = game.page.as_ref().map(|page| page.keys(context));
                    let pressed = event.state.is_pressed();
                    match use_of(key, pressed, open, game.controls.captured) {
                        KeyUse::Nothing => {}
                        KeyUse::OpenPage => game.open_page(),
                        KeyUse::OpenInventory => game.open_inventory(),
                        KeyUse::ClosePage => game.close_page(),
                        KeyUse::FreeMouse => game.release_mouse(),
                        KeyUse::Sound => game.audio.toggle(),
                        KeyUse::Fly => {
                            // Before that, the camera is not at the player's eyes yet.
                            if game.session.game_mut().is_some()
                                && game.flight.toggle(&game.camera, &mut game.controls)
                            {
                                if let Some(game) = game.session.game_mut() {
                                    game.close_storage();
                                }
                                let place = game.camera.position;
                                game.session.move_to(place, Instant::now());
                            }
                        }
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
            WindowEvent::RedrawRequested => match game.draw(&self.instance) {
                // Presenting waits for the display, so this does not run too fast.
                Ok(true) => game.window.request_redraw(),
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
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
    gpu: Gpu,
    scene: Scene,
    session: Session,
    egui_input: egui_winit::State,
    egui_renderer: egui_wgpu::Renderer,
    camera: Camera,
    controls: Controls,
    flight: Flight,
    time_skip: TimeSkip,
    bar: Bar,
    bar_file: BarFile,
    audio: Audio,
    /// While it is open. Then the mouse is free.
    page: Option<Page>,
    /// Of the items in the current game, once there is one.
    icons: Option<Icons>,
    /// When to try again to draw the window, if that failed.
    draw_at: Option<Instant>,
    frame_rate: FrameRate,
}

impl GameWindow {
    fn open(
        instance: &wgpu::Instance,
        event_loop: &ActiveEventLoop,
        session: Session,
        solo: bool,
        bar: Option<PathBuf>,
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
        let (bar_file, bar) = BarFile::open(bar);
        let mut game = Self {
            // Empty until the server sends the world.
            scene: Scene::new(&gpu, surface_config.format),
            session,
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
            camera: Camera::new(Vec3::ZERO, 0.0, 0.0),
            controls: Controls::default(),
            flight: Flight::new(solo, Instant::now()),
            time_skip: TimeSkip::new(solo),
            bar,
            bar_file,
            audio: Audio::start(),
            page: None,
            icons: None,
            draw_at: None,
            frame_rate: FrameRate::new(Instant::now()),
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
            self.controls.release();
            self.show_cursor();
        }
    }

    fn show_cursor(&self) {
        if let Err(error) = self.window.set_cursor_grab(CursorGrabMode::None) {
            eprintln!("cannot release the mouse: {error}");
        }
        self.window.set_cursor_visible(true);
    }

    /// Turns the door or opens the storage that the player looks at, or otherwise opens the
    /// crafting menu. Nothing happens if the player flies or is in no game yet.
    fn open_page(&mut self) {
        if !self.flight.is_on()
            && let (Some(game), Some(icons)) = (self.session.game_mut(), &self.icons)
        {
            if self.controls.use_target(game, &self.camera) {
                return;
            }
            let menu = Menu::new(icons, &game.catalog, &game.inventory, String::new());
            page::open(&mut self.page, Page::Crafting(menu), &mut self.controls);
            self.show_cursor();
        }
    }

    /// Nothing happens if the player flies or is in no game yet.
    fn open_inventory(&mut self) {
        if !self.flight.is_on()
            && let (Some(game), Some(icons)) = (self.session.game_mut(), &self.icons)
        {
            let page = InventoryPage::new(icons, &game.catalog, &game.inventory, &self.bar);
            page::open(
                &mut self.page,
                Page::Inventory(Box::new(page)),
                &mut self.controls,
            );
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
            self.flight.go_back(&mut self.camera);
            self.scene.start_world(&self.gpu, &materials);
            if let Some(game) = self.session.game_mut() {
                let renderer = &mut self.egui_renderer;
                let icons = Icons::new(&self.gpu, &self.scene, renderer, &game.catalog);
                if let Some(old) = self.icons.replace(icons) {
                    renderer.free_texture(&old.texture);
                }
                // The items, recipes and pictures can be others now.
                (self.controls.craft, self.controls.storage) = (None, None);
                let (catalog, inventory) = (&game.catalog, &game.inventory);
                match (&mut self.page, &self.icons) {
                    (Some(Page::Crafting(menu)), Some(icons)) => {
                        let search = std::mem::take(&mut menu.search);
                        *menu = Menu::new(icons, catalog, inventory, search);
                    }
                    (Some(Page::Inventory(page)), Some(icons)) => {
                        let search = std::mem::take(&mut page.search);
                        **page = InventoryPage::new(icons, catalog, inventory, &self.bar);
                        page.search = search;
                    }
                    _ => {}
                }
            }
        }
        if let Some(moved) = self.session.take_moved(now) {
            self.flight.finish(moved, &mut self.camera, now);
        }
        if let Some(eyes) = self.session.eyes(now)
            && self.flight.is_ahead(&self.camera, eyes)
            && !self.session.is_moving()
        {
            self.session.move_to(self.camera.position, now);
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
            Change::Closed if self.window.has_focus() => self.capture_mouse(),
            Change::Closed => {}
        }
        if let Some(look) = self.session.take_first_look() {
            (self.camera.yaw, self.camera.pitch) = (look.yaw as f32, look.pitch as f32);
        }
        let input = self.flight.input(&self.camera, &self.controls);
        let hands = if self.flight.is_on() {
            Hands::default()
        } else {
            self.controls.hands(item)
        };
        if self.session.tick(now, input, hands) {
            self.controls.forget_taps();
        }
        if let Some(game) = self.session.game_mut() {
            let mut noises = game.take_noises();
            // A player who comes along with the camera falls all the time.
            noises.retain(|noise| noise.at.is_some() || !self.flight.is_on());
            self.hear(noises);
        }
        if self.draw_at.is_some_and(|at| at <= now) {
            self.draw_at = None;
            self.window.request_redraw();
        }
        self.session.next_tick()
    }

    fn hear(&self, noises: Vec<Noise>) {
        self.audio.play(noises, &self.camera);
    }

    /// Draws a frame. Returns false if the window cannot be drawn now, and true if the next
    /// frame should follow at once.
    fn draw(&mut self, instance: &wgpu::Instance) -> Result<bool, Box<dyn Error>> {
        let now = Instant::now();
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

        let mut status = vec![format!("{:.0} frames/s", self.frame_rate.per_second)];
        let eyes = self.session.eyes(now);
        if let Some(eyes) = eyes {
            if let Some(game) = self.session.game_mut() {
                let (camera, controls) = (&mut self.camera, &self.controls);
                let fly = |eyes, way| game.fly(eyes, way);
                (self.flight).move_camera(camera, controls, eyes, now, fly);
            }
            let [x, y, z] = self.camera.position.to_array();
            status.push(format!("x {x:.1}  y {y:.1}  z {z:.1}"));
            if self.flight.is_on() {
                status.push("Flying: press F to go on from here".to_owned());
            }
            status.extend(self.flight.notice(now));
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
            (self.scene).update(&self.gpu, &mut game.terrain, &self.camera, UPLOAD_LIMIT);
            game.walk_others(now);
            for (player, name) in game.others(now) {
                names.extend(Name::above(&player, name, &self.camera, &game.terrain));
                players.push(player);
            }
            if let (Some(eyes), Some(look)) = (eyes, game.own_look()) {
                let feet = eyes - Vec3::Y * game.movement.eye_height() as f32;
                let in_air = game.is_in_air(feet);
                let feet = game.on_slope(feet);
                players.extend(self.flight.body(look, feet, in_air, now));
            }
            if let (false, Some(icons)) = (self.flight.is_on() || self.page.is_some(), &self.icons)
            {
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

        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        self.scene.draw(
            &self.gpu,
            &mut encoder,
            &frame.texture,
            &self.camera,
            &daylight,
            &players,
        );
        let platform_output = overlay::draw(
            &self.egui_input.egui_ctx().clone(),
            &mut self.egui_renderer,
            &self.gpu,
            &mut encoder,
            &frame.texture,
            self.egui_input.take_egui_input(&self.window),
            &mut Contents {
                camera: &self.camera,
                status,
                message: self.session.message(now).as_ref(),
                names: &names,
                hud: hud.as_ref(),
                page: self.page.as_mut(),
            },
        );
        self.controls.choose(self.page.as_mut());
        // egui shows the cursor when it changes it, so leave it alone while it is captured.
        if !self.controls.captured {
            self.egui_input
                .handle_platform_output(&self.window, platform_output);
        }
        self.gpu.queue.submit([encoder.finish()]);
        self.window.pre_present_notify();
        self.gpu.queue.present(frame);
        if outdated {
            self.configure_surface();
        }
        Ok(true)
    }
}

/// What to do when a key is pressed or let go.
#[derive(Debug, PartialEq)]
enum KeyUse {
    Nothing,
    OpenPage,
    OpenInventory,
    ClosePage,
    FreeMouse,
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
            (KeyCode::Escape, _)
            | (KeyCode::KeyI, PageKeys::Inventory)
            | (KeyCode::KeyE, PageKeys::Other) => KeyUse::ClosePage,
            (_, PageKeys::Inventory) => place_of(key).map_or(KeyUse::Nothing, KeyUse::Choose),
            _ => KeyUse::Nothing,
        };
    }
    match key {
        // Letting go of the key that closed the page must not free the mouse again.
        _ if !pressed => KeyUse::Move,
        KeyCode::KeyE => KeyUse::OpenPage,
        KeyCode::KeyI => KeyUse::OpenInventory,
        KeyCode::Escape => KeyUse::FreeMouse,
        KeyCode::KeyM => KeyUse::Sound,
        KeyCode::KeyF => KeyUse::Fly,
        KeyCode::KeyT => KeyUse::SkipTime,
        _ => (place_of(key).filter(|_| captured)).map_or(KeyUse::Move, KeyUse::Choose),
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
    pub held: HashSet<KeyCode>,
    /// Keys pressed since the last tick, so that a short press between two ticks counts.
    tapped: HashSet<KeyCode>,
    digging: bool,
    /// The same as `tapped` for the buttons that dig and place.
    dig_tapped: bool,
    place_tapped: bool,
    /// What the player chose in the menu since the last tick.
    craft: Option<Craft>,
    /// The same for a storage.
    storage: Option<StorageUse>,
    /// The door to open or close in the next tick.
    pub door: Option<TurnDoor>,
    /// What the wheel turned that is not a whole place yet.
    turned: f64,
}

impl Controls {
    /// Gives the mouse back, and forgets the pressed keys.
    pub fn release(&mut self) {
        *self = Self::default();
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
        self.storage = Some(StorageUse::Open(block));
    }

    /// Takes over what the player chose in the open page.
    pub fn choose(&mut self, page: Option<&mut Page>) {
        match page {
            Some(Page::Crafting(menu)) => self.craft = menu.take_craft().or(self.craft),
            Some(Page::Storage(page)) => {
                self.storage = page.take_move().map(StorageUse::Move).or(self.storage);
            }
            Some(Page::Inventory(_)) | None => {}
        }
    }

    /// Forgets the pressed keys and keeps the mouse.
    pub fn release_keys(&mut self) {
        *self = Self {
            captured: self.captured,
            ..Self::default()
        };
    }

    /// Presses since the last tick no longer count.
    pub fn forget_taps(&mut self) {
        self.tapped.clear();
        (self.dig_tapped, self.place_tapped) = (false, false);
        (self.craft, self.storage, self.door) = (None, None, None);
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
            craft: self.craft,
            storage: self.storage,
            door: self.door,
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
        Input {
            right: axis(KeyCode::KeyD, KeyCode::KeyA),
            forward: axis(KeyCode::KeyW, KeyCode::KeyS),
            jump: pressed(KeyCode::Space),
            yaw: camera.yaw.into(),
            pitch: camera.pitch.into(),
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
    use game_core::catalog::Catalog;
    use game_core::inventory::Inventory;

    use super::*;
    use crate::world::tests::{ITEMS, RECIPES};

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
            Escape, KeyE, KeyF, KeyM, KeyW, Space, Digit1, Digit0, KeyT, KeyI,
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
        for open in [PageKeys::Typing, PageKeys::Inventory, PageKeys::Other] {
            assert_eq!(uses(Some(open), false), []);
        }

        let closed = uses(None, true);
        assert_eq!(closed[1], (KeyUse::OpenPage, KeyE));
        assert_eq!(closed[3], (KeyUse::Sound, KeyM));
        assert_eq!(closed[7], (KeyUse::Choose(9), Digit0));
        assert_eq!(closed[8], (KeyUse::SkipTime, KeyT));
        assert_eq!(closed[9], (KeyUse::OpenInventory, KeyI));
        // Otherwise, letting go of Escape after closing the menu would free the mouse.
        assert!((uses(None, false).iter()).all(|(what, _)| *what == KeyUse::Move));
    }

    #[test]
    fn a_player_stops_walking_and_digging_when_a_page_opens() {
        let catalog = Catalog::parse(ITEMS, RECIPES).unwrap();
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
    fn a_choice_in_the_menu_is_made_once_and_also_after_closing_it() {
        let craft = Craft {
            recipe: 2,
            times: 3,
        };
        let mut controls = Controls {
            craft: Some(craft),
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
        controls.release_keys();
        assert!(controls.captured);
        assert_eq!(controls.hands(Some(3)), Hands::default());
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
