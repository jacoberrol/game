//! A window with one item that turns. It is drawn again each time its file is saved.

#[path = "../../core/item_files.rs"]
mod item_files;

use std::env;
use std::error::Error;
use std::f32::consts::TAU;
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use egui::{Align2, Color32, Label, Rgba, RichText, Stroke};
use game_core::catalog::{Catalog, CatalogError};
use game_draw::{Gpu, Model, Scene};
use game_server::ItemFiles;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

use crate::canvas::{self, Canvas, Frame};
use crate::overlay::{self, INK, PAPER};

/// The data folder of the checkout that this program was built from.
pub const DATA: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../data");
/// How often to look whether a file was saved.
const LOOK_TIME: Duration = Duration::from_millis(250);
/// How long the item takes to turn around once.
const TURN_TIME: f32 = 12.0;

fn check_id(id: &str) -> Result<(), String> {
    let is_allowed = |char: char| char.is_ascii_lowercase() || char.is_ascii_digit() || char == '_';
    if id.is_empty() || !id.chars().all(is_allowed) {
        let rule = "An ID has only small letters, digits and _, such as glow_stone";
        return Err(format!("\"{id}\" cannot be an ID. {rule}"));
    }
    Ok(())
}

/// Makes a file for a new block, and returns how to open it.
pub fn create(id: &str, data: &Path) -> Result<String, String> {
    check_id(id)?;
    let mut name = id.replace('_', " ");
    name[..1].make_ascii_uppercase();
    let text = format!(
        r##"name = "{name}"
category = "building"
material = "stone"
block.solid = true
block.dig = {{ seconds = 1.0, gives = {{ {id} = 1 }} }}

[block.look]
pattern = "rock"
colors = ["#a5aeb0", "#bac1bf", "#7f898c"]
rounding = 0.15
"##
    );
    let path = data.join(format!("items/{id}.toml"));
    let file = File::create_new(&path).and_then(|mut file| file.write_all(text.as_bytes()));
    file.map_err(|error| match error.kind() {
        ErrorKind::AlreadyExists => {
            format!("data/items/{id}.toml is there already. See it with: cargo preview {id}")
        }
        _ => format!("cannot write {}: {error}", path.display()),
    })?;
    // Short in the folder of the game, and right in all others.
    let path = path.canonicalize().unwrap_or(path);
    let here = env::current_dir().and_then(|here| here.canonicalize());
    let path = (here.ok().as_ref())
        .and_then(|here| path.strip_prefix(here).ok())
        .unwrap_or(&path);
    Ok(format!(
        "Made a new block. Open its file in an editor for plain text. On a Mac, type this in \
         another terminal:\n    open -e \"{}\"",
        path.display()
    ))
}

/// Shows the item with this ID until the window is closed.
pub fn run(id: String) -> Result<(), Box<dyn Error>> {
    let event_loop = EventLoop::new()?;
    let mut app = App {
        instance: canvas::instance(&event_loop),
        preview: Preview::new(id, Path::new(DATA)),
        window: None,
        start: Instant::now(),
        next_look: Instant::now(),
        result: Ok(()),
    };
    event_loop.run_app(&mut app)?;
    app.result
}

struct App {
    instance: wgpu::Instance,
    preview: Preview,
    /// Set once the event loop has started.
    window: Option<(Canvas, Scene)>,
    start: Instant,
    next_look: Instant,
    /// Why the event loop was stopped.
    result: Result<(), Box<dyn Error>>,
}

impl App {
    /// Opens the window if there is none yet.
    fn open(&mut self, event_loop: &ActiveEventLoop) -> Result<(), Box<dyn Error>> {
        if self.window.is_none() {
            let attributes = Window::default_attributes()
                .with_title(format!("Preview: {}", self.preview.id))
                .with_inner_size(LogicalSize::new(720, 720));
            let canvas = Canvas::open(&self.instance, event_loop, attributes)?;
            let scene = Scene::new(&canvas.gpu, canvas.format());
            self.window = Some((canvas, scene));
        }
        Ok(())
    }

    fn draw(&mut self) -> Result<(), Box<dyn Error>> {
        let Some((canvas, scene)) = &mut self.window else {
            return Ok(());
        };
        match canvas.frame()? {
            Frame::Ready { frame, outdated } => {
                let mut encoder = canvas
                    .gpu
                    .device
                    .create_command_encoder(&Default::default());
                let turn = self.start.elapsed().as_secs_f32() / TURN_TIME * TAU;
                let output = self.preview.draw(
                    &canvas.gpu,
                    scene,
                    &canvas.egui_input.egui_ctx().clone(),
                    &mut canvas.egui_renderer,
                    &mut encoder,
                    &frame.texture,
                    canvas.egui_input.take_egui_input(&canvas.window),
                    turn % TAU,
                );
                (canvas.egui_input).handle_platform_output(&canvas.window, output);
                canvas.show(encoder, frame, outdated);
                canvas.window.request_redraw();
            }
            Frame::Again => canvas.window.request_redraw(),
            // The next look at the files tries again.
            Frame::NotNow => {}
        }
        Ok(())
    }

    fn check(&mut self, event_loop: &ActiveEventLoop, result: Result<(), Box<dyn Error>>) {
        if result.is_err() {
            self.result = result;
            event_loop.exit();
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let opened = self.open(event_loop);
        self.check(event_loop, opened);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        if self.next_look <= now {
            self.next_look = now + LOOK_TIME;
            self.preview.look_again();
            if let Some((canvas, _)) = &self.window {
                canvas.window.request_redraw();
            }
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(self.next_look));
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some((canvas, _)) = &mut self.window else {
            return;
        };
        let _ = canvas.egui_input.on_window_event(&canvas.window, &event);
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => canvas.resize(size),
            WindowEvent::RedrawRequested => {
                let drawn = self.draw();
                self.check(event_loop, drawn);
            }
            _ => {}
        }
    }
}

/// What the window shows.
pub struct Preview {
    id: String,
    /// The data folder.
    data: PathBuf,
    /// All items as they were at the last look, and the list of their IDs.
    files: Option<Result<(ItemFiles, String), String>>,
    /// The name and the look of the item when it last had no mistake.
    good: Option<(String, Model)>,
    /// What is wrong now, or what is left to do.
    message: Option<String>,
}

impl Preview {
    pub fn new(id: String, data: &Path) -> Self {
        let mut preview = Self {
            id,
            data: data.to_owned(),
            files: None,
            good: None,
            message: None,
        };
        preview.look_again();
        preview
    }

    /// Reads all files. If any has changed, the item is made again and the terminal also says what
    /// is wrong.
    fn look_again(&mut self) {
        let list = fs::read_to_string(self.data.join("published_ids.txt"));
        let files = item_files::read(&self.data)
            .and_then(|files| Ok((files, list.map_err(|error| error.to_string())?)));
        if self.files.as_ref() == Some(&files) {
            return;
        }
        let id = &self.id;
        let read = |(files, list): &(ItemFiles, String)| {
            Ok((
                catalog_with(id, files)?,
                list.lines().any(|line| line == id),
            ))
        };
        self.message = match files.as_ref().map_err(String::clone).and_then(read) {
            Ok((catalog, is_listed)) => {
                self.good =
                    (catalog.item(id)).map(|item| (item.name.clone(), Model::new(&catalog, item)));
                let what_to_do = || {
                    format!(
                        "{id} is new. When you like it, add the line {id} at the end of \
                         data/published_ids.txt"
                    )
                };
                (!is_listed).then(what_to_do)
            }
            Err(mistake) => Some(mistake),
        };
        self.files = Some(files);
        println!("{}\n", self.message.as_deref().unwrap_or("No mistakes"));
    }

    /// Replaces everything in `target` with the item, turned by an angle in radians.
    #[expect(
        clippy::too_many_arguments,
        reason = "all but the last are where to draw"
    )]
    pub fn draw(
        &mut self,
        gpu: &Gpu,
        scene: &Scene,
        context: &egui::Context,
        renderer: &mut egui_wgpu::Renderer,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::Texture,
        input: egui::RawInput,
        turn: f32,
    ) -> egui::PlatformOutput {
        if let Some((_, model)) = &mut self.good {
            let [r, g, b, a] = Rgba::from(PAPER).to_array().map(f64::from);
            model.draw(
                gpu,
                scene,
                encoder,
                target,
                turn,
                wgpu::Color { r, g, b, a },
            );
        }
        overlay::paint(context, renderer, gpu, encoder, target, input, |ui| {
            self.write(ui);
        })
    }

    /// The name of the item and the message.
    fn write(&self, ui: &mut egui::Ui) {
        let text = |text: &str, size| Label::new(RichText::new(text).size(size).color(INK));
        let screen = ui.ctx().content_rect();
        if self.good.is_none() {
            ui.painter().rect_filled(screen, 0.0, PAPER);
        }
        let title = self.good.as_ref().map_or(&self.id, |(name, _)| name);
        ui.vertical_centered(|ui| {
            ui.add_space(20.0);
            ui.add(text(title, 28.0));
            let file = format!("Save data/items/{}.toml to see changes", self.id);
            ui.add(text(&file, 15.0));
        });
        if let Some(message) = &self.message {
            egui::Area::new(egui::Id::unique("message"))
                .anchor(Align2::CENTER_BOTTOM, [0.0, -20.0])
                .fade_in(false)
                .show(ui.ctx(), |ui| {
                    let frame = egui::Frame::new().inner_margin(14.0).corner_radius(8.0);
                    let frame = frame.fill(Color32::WHITE).stroke(Stroke::new(2.0, INK));
                    frame.show(ui, |ui| {
                        ui.set_max_width((screen.width() - 70.0).clamp(0.0, 700.0));
                        ui.add(text(message, 17.0).wrap());
                    });
                });
        }
    }
}

/// Reads the items that have no mistakes. If the one with this ID has one, that is the error.
fn catalog_with(id: &str, files: &ItemFiles) -> Result<Catalog, String> {
    if !files.iter().any(|(file, _)| file == id) {
        check_id(id)?;
        return Err(format!(
            "There is no file data/items/{id}.toml yet. Make one with: cargo preview --new {id}"
        ));
    }
    let mut files = files.clone();
    let mut others = Vec::new();
    loop {
        let error = match Catalog::parse(&files) {
            Ok(catalog) => return Ok(catalog),
            Err(error) => error,
        };
        if error.item == id {
            // If it only misses an item that was left out, the mistake is there.
            let is_missing = |other: &&CatalogError| {
                error
                    .problem
                    .contains(&format!("called \"{}\"", other.item))
            };
            let cause = others.iter().find(is_missing).unwrap_or(&error);
            return Err(cause.to_string());
        }
        files.retain(|(file, _)| *file != error.item);
        others.push(error);
    }
}

#[cfg(test)]
mod tests {
    use game_core::catalog::ITEMS;
    use tempfile::TempDir;

    use super::*;

    const GUIDE: &str = include_str!("../../../docs/new-item.md");

    /// A data folder with all items, in which files can change.
    fn data() -> TempDir {
        let folder = TempDir::new().unwrap();
        fs::create_dir(folder.path().join("items")).unwrap();
        for (id, text) in ITEMS {
            save(&folder, id, text);
        }
        let ids: Vec<_> = ITEMS.iter().map(|(id, _)| *id).collect();
        list(&folder, &ids.join("\n"));
        folder
    }

    fn save(folder: &TempDir, id: &str, text: &str) {
        fs::write(folder.path().join(format!("items/{id}.toml")), text).unwrap();
    }

    fn list(folder: &TempDir, ids: &str) {
        fs::write(folder.path().join("published_ids.txt"), ids).unwrap();
    }

    impl Preview {
        /// The message after another look at the files.
        fn read(&mut self) -> &str {
            self.look_again();
            self.message.as_deref().unwrap_or_default()
        }

        fn name(&self) -> Option<&str> {
            self.good.as_ref().map(|(name, _)| name.as_str())
        }
    }

    /// Follows `docs/new-item.md` to the end.
    #[test]
    fn the_guide_leads_to_a_new_block() {
        let folder = data();
        let mut preview = Preview::new("glow_stone".to_owned(), folder.path());
        let nothing = "There is no file data/items/glow_stone.toml yet. Make one with: \
                       cargo preview --new glow_stone";
        assert_eq!(preview.read(), nothing);
        assert_eq!(preview.name(), None);

        let parts = GUIDE.split("```toml\n").skip(1);
        let parts: Vec<_> = parts
            .map(|part| part.split("```").next().unwrap())
            .collect();
        let [start, recipe, whole] = parts[..] else {
            panic!("{parts:?}");
        };
        create("glow_stone", folder.path()).unwrap();
        let file = folder.path().join("items/glow_stone.toml");
        assert_eq!(fs::read_to_string(file).unwrap(), start);
        assert!(preview.read().starts_with("glow_stone is new"));
        assert_eq!(preview.name(), Some("Glow stone"));

        // The three changes in the guide.
        let mut text = start.to_owned();
        for (from, to) in [
            ("\"building\"", "\"lighting\""),
            ("\"stone\"\n", "\"stone\"\nlight = 10\n"),
            (
                r##"["#a5aeb0", "#bac1bf", "#7f898c"]"##,
                r##"["#ffd37a", "#fff0b8", "#e0913f"]"##,
            ),
        ] {
            assert!(GUIDE.contains(to.lines().last().unwrap()));
            text = text.replace(from, to);
        }
        text += "\n";
        text += recipe;
        save(&folder, "glow_stone", &text);
        assert!(preview.read().starts_with("glow_stone is new"));
        assert_eq!(whole, text);

        save(&folder, "glow_stone", &text.replace("0.15", "5"));
        let mistake = preview.read().replace("\n", "\n    ");
        assert!(GUIDE.contains(&mistake), "{mistake}");
        assert_eq!(preview.name(), Some("Glow stone"));

        save(&folder, "glow_stone", &text);
        let ids = fs::read_to_string(folder.path().join("published_ids.txt")).unwrap();
        list(&folder, &format!("{ids}\nglow_stone\n"));
        assert_eq!(preview.read(), "");
        let catalog = Catalog::parse(&item_files::read(folder.path()).unwrap()).unwrap();
        assert_eq!(catalog.items().last().unwrap().id, "glow_stone");
        assert_eq!(catalog.recipes().last().unwrap().output.item, "glow_stone");
    }

    #[test]
    fn a_new_file_never_replaces_one_and_needs_a_good_id() {
        let folder = data();
        let ids = fs::read_to_string(folder.path().join("published_ids.txt")).unwrap();
        let glass = folder.path().join("items/glass.toml");
        let before = fs::read_to_string(&glass).unwrap();
        let error = create("glass", folder.path()).unwrap_err();
        assert!(error.starts_with("data/items/glass.toml is there already"));
        assert_eq!(fs::read_to_string(&glass).unwrap(), before);

        let count = || fs::read_dir(folder.path().join("items")).unwrap().count();
        for wrong in ["", "Glow", "glow stone", "glow-stone", "../glow", "glöw"] {
            let error = create(wrong, folder.path()).unwrap_err();
            assert!(error.contains("only small letters, digits and _"));
            // Without `--new`, it is not suggested either.
            let preview = Preview::new(wrong.to_owned(), folder.path());
            assert_eq!(preview.message, Some(error));
        }
        assert_eq!(count(), ITEMS.len());

        // A path that is right in every folder.
        let done = create("glow_stone", folder.path()).unwrap();
        let path = done.split('"').nth(1).unwrap();
        assert!(Path::new(path).is_absolute() && Path::new(path).exists());
        assert_eq!(count(), ITEMS.len() + 1);
        let list = fs::read_to_string(folder.path().join("published_ids.txt")).unwrap();
        assert_eq!(list, ids);
    }

    #[test]
    fn the_window_can_be_narrow() {
        let folder = data();
        let preview = Preview::new("glow_stone".to_owned(), folder.path());
        for width in [1.0, 40.0, 69.0, 200.0] {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 300.0));
            let input = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            let mut output = egui::Context::default().run_ui(input, |ui| preview.write(ui));
            output.textures_delta.clear();
        }
    }

    #[test]
    fn only_mistakes_in_other_files_that_the_item_needs_matter() {
        let folder = data();
        let mut preview = Preview::new("glass".to_owned(), folder.path());
        assert_eq!(preview.read(), "");

        save(&folder, "door", "lihgt = 3");
        assert_eq!(preview.read(), "");
        // Glass is made from it.
        save(&folder, "coal", "name = 3");
        assert!(
            preview
                .read()
                .starts_with("coal.toml, line 1: 3 must be text")
        );
        save(&folder, "glass", "name = \"Glass\"");
        assert!(
            preview
                .read()
                .starts_with("glass.toml: \"category\" is missing")
        );
    }
}
