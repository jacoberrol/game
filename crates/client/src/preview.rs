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
use game_core::catalog::{Catalog, CatalogError, Colors, ItemSource};
use game_draw::{Gpu, Model, Scene};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

use crate::canvas::{self, Canvas, Frame};
use crate::screens::overlay::{self, INK, PAPER};

/// The data folder of the checkout that this program was built from. An app for others has none, and
/// must not contain a path from the computer that built it. `tools/mac-app.sh` sets the variable.
pub const DATA: &str = match option_env!("GAME_IS_APP") {
    Some(_) => "data",
    None => concat!(env!("CARGO_MANIFEST_DIR"), "/../../data"),
};
/// How often to look whether a file was saved.
const LOOK_TIME: Duration = Duration::from_millis(250);
/// How long the item takes to turn around once.
const TURN_TIME: f32 = 12.0;

/// The name and the text of each file in `data/items/`.
type Files = Vec<(String, String)>;

fn is_in_ids(char: char) -> bool {
    char.is_ascii_lowercase() || char.is_ascii_digit() || char == '_'
}

fn check_id(id: &str) -> Result<(), String> {
    if id.is_empty() || !id.chars().all(is_in_ids) {
        let rule = "An ID has only small letters, digits and _, such as glow_stone";
        return Err(format!("\"{id}\" cannot be an ID. {rule}"));
    }
    Ok(())
}

/// Makes a file for a new block such as `building/glow_stone`, and returns how to open it.
pub fn create(file: &str, data: &Path) -> Result<String, String> {
    let Some((folder, id)) = file.split_once('/') else {
        check_id(file)?;
        return Err(format!(
            "Write the folder too, such as building/{file}. It is the heading in the menus"
        ));
    };
    check_id(folder)?;
    check_id(id)?;
    let files = item_files::read(data)?;
    let colors = read_colors(data)?;
    let colors = Colors::parse(&colors).map_err(|error| error.to_string())?;
    let (items, broken) = read(&files, &colors);
    let is_there = |file: &str| {
        format!("{id} is there already, in data/items/{file}.toml. See it with: cargo preview {id}")
    };
    if let Some(item) = items.iter().find(|item| item.id == id) {
        return Err(is_there(item.file));
    } else if let Some(error) = cause(id, &broken, &files) {
        return Err(is_there(&error.file));
    }
    let mut name = id.replace('_', " ");
    name[..1].make_ascii_uppercase();
    let text = format!(
        r#"name = "{name}"
material = "stone"
block.dig = {{ seconds = 1.0 }}

[block.look]
colors = ["pebble", "pebble_light", "pebble_dark"]
rounding = 0.15
layers.light = {{ kind = "patches", color = 2 }}
layers.cracks = {{ kind = "cracks" }}
"#
    );
    let path = data.join(format!("items/{file}.toml"));
    let written = fs::create_dir_all(data.join("items").join(folder))
        .and_then(|()| File::create_new(&path)?.write_all(text.as_bytes()));
    written.map_err(|error| match error.kind() {
        ErrorKind::AlreadyExists => format!("data/items/{file}.toml is there already"),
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
    /// All files as they were at the last look, the names of colors, and the list of IDs.
    files: Option<Result<(Files, String, String), String>>,
    /// The name of the file with the item.
    file: Option<String>,
    /// The name and the look of the item when it last had no mistake.
    good: Option<(String, Model)>,
    /// What is wrong now, or what is left to do.
    message: Option<String>,
}

impl Preview {
    /// The item is an ID, or a new file such as `building/glow_stone`.
    pub fn new(item: String, data: &Path) -> Self {
        let mut preview = Self {
            id: item.rsplit('/').next().unwrap_or_default().to_owned(),
            data: data.to_owned(),
            files: None,
            file: None,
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
        let files = item_files::read(&self.data).and_then(|files| {
            let colors = read_colors(&self.data)?;
            Ok((files, colors, list.map_err(|error| error.to_string())?))
        });
        if self.files.as_ref() == Some(&files) {
            return;
        }
        let id = &self.id;
        let read = |(files, colors, list): &(Files, String, String)| {
            let colors = Colors::parse(colors).map_err(|error| error.to_string())?;
            let (catalog, file) = catalog_with(id, files, &colors)?;
            Ok((catalog, file, list.lines().any(|line| line == id)))
        };
        self.message = match files.as_ref().map_err(String::clone).and_then(read) {
            Ok((catalog, file, is_listed)) => {
                self.file = Some(file);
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
            if let Some(file) = &self.file {
                let file = format!("Save data/items/{file}.toml to see changes");
                ui.add(text(&file, 15.0));
            }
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

fn read_colors(data: &Path) -> Result<String, String> {
    fs::read_to_string(data.join("colors.toml"))
        .map_err(|error| format!("cannot read data/colors.toml: {error}"))
}

/// The items in all files, and what is wrong with the files that cannot be split into items.
fn read<'a>(files: &'a Files, colors: &Colors) -> (Vec<ItemSource<'a>>, Vec<CatalogError>) {
    let (mut items, mut broken) = (Vec::new(), Vec::new());
    for (file, text) in files {
        match ItemSource::read(file, text, colors) {
            Ok(more) => items.extend(more),
            Err(error) => broken.push(error),
        }
    }
    (items, broken)
}

/// The mistake because of which the item is not there: its own, or one in the file of its family.
fn cause<'a>(id: &str, errors: &'a [CatalogError], files: &Files) -> Option<&'a CatalogError> {
    let starts_item = |line: &str| {
        let line = line.trim_start_matches([' ', '[']).strip_prefix("item.");
        let rest = line.and_then(|line| line.strip_prefix(id));
        rest.is_some_and(|rest| !rest.starts_with(is_in_ids))
    };
    let has_item = |error: &&CatalogError| {
        let mut texts = files.iter().filter(|(file, _)| *file == error.file);
        texts.any(|(_, text)| text.lines().any(starts_item))
    };
    let own = errors.iter().find(|error| error.item == id);
    own.or_else(|| errors.iter().find(has_item))
}

/// Reads the items that have no mistakes, and finds the file of the one with this ID. If that one
/// has a mistake, it is the error.
fn catalog_with(id: &str, files: &Files, colors: &Colors) -> Result<(Catalog, String), String> {
    let (mut items, mut others) = read(files, colors);
    let Some(item) = items.iter().find(|item| item.id == id) else {
        if let Some(error) = cause(id, &others, files) {
            return Err(error.to_string());
        }
        check_id(id)?;
        return Err(format!(
            "There is no item {id} in data/items yet. Make one with: cargo preview --new \
             building/{id}"
        ));
    };
    let file = item.file.to_owned();
    loop {
        let error = match Catalog::from_sources(&items) {
            Ok(catalog) => return Ok((catalog, file)),
            Err(error) => error,
        };
        if error.item == id {
            // If it only misses an item that was left out, the mistake is there.
            let missing = error.problem.strip_prefix("there is no item called \"");
            let missing = missing.and_then(|rest| rest.split('"').next());
            let cause = missing.and_then(|missing| cause(missing, &others, files));
            return Err(cause.unwrap_or(&error).to_string());
        }
        items.retain(|item| item.id != error.item);
        others.push(error);
    }
}

#[cfg(test)]
mod tests {
    use game_core::catalog::{ITEMS, whole_items};
    use tempfile::TempDir;

    use super::*;

    const GUIDE: &str = include_str!("../../../docs/new-item.md");

    /// A data folder with all items, in which files can change.
    fn data() -> TempDir {
        let folder = TempDir::new().unwrap();
        for (file, text) in item_files::read(Path::new(DATA)).unwrap() {
            save(&folder, &file, &text);
        }
        let ids: Vec<_> = ITEMS.iter().map(|(id, _)| id.as_str()).collect();
        list(&folder, &ids.join("\n"));
        let colors = Path::new(DATA).join("colors.toml");
        fs::copy(colors, folder.path().join("colors.toml")).unwrap();
        folder
    }

    fn save(folder: &TempDir, file: &str, text: &str) {
        let path = folder.path().join(format!("items/{file}.toml"));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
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
        let nothing = "There is no item glow_stone in data/items yet. Make one with: \
                       cargo preview --new building/glow_stone";
        assert_eq!(preview.read(), nothing);
        assert_eq!(preview.name(), None);

        let parts = GUIDE.split("```toml\n").skip(1);
        let parts: Vec<_> = parts
            .map(|part| part.split("```").next().unwrap())
            .collect();
        let [start, recipe, whole] = parts[..] else {
            panic!("{parts:?}");
        };
        create("building/glow_stone", folder.path()).unwrap();
        let file = folder.path().join("items/building/glow_stone.toml");
        assert_eq!(fs::read_to_string(file).unwrap(), start);
        assert!(preview.read().starts_with("glow_stone is new"));
        assert_eq!(preview.name(), Some("Glow stone"));

        // The two changes in the guide.
        let mut text = start.to_owned();
        for (from, to) in [
            ("\"stone\"\n", "\"stone\"\nlight = 10\n"),
            (
                r#"["pebble", "pebble_light", "pebble_dark"]"#,
                r#"["gold_light", "eggshell", "amber"]"#,
            ),
        ] {
            assert!(GUIDE.contains(to.lines().last().unwrap()));
            text = text.replace(from, to);
        }
        text += "\n";
        text += recipe;
        save(&folder, "building/glow_stone", &text);
        assert!(preview.read().starts_with("glow_stone is new"));
        assert_eq!(whole, text);

        save(&folder, "building/glow_stone", &text.replace("0.15", "5"));
        let mistake = preview.read().replace("\n", "\n    ");
        assert!(GUIDE.contains(&mistake), "{mistake}");
        assert_eq!(preview.name(), Some("Glow stone"));

        save(&folder, "building/glow_stone", &text);
        let ids = fs::read_to_string(folder.path().join("published_ids.txt")).unwrap();
        list(&folder, &format!("{ids}\nglow_stone\n"));
        assert_eq!(preview.read(), "");
        let files = item_files::read(folder.path()).unwrap();
        let ids = fs::read_to_string(folder.path().join("published_ids.txt")).unwrap();
        let catalog = Catalog::parse(
            &whole_items(&files, &read_colors(folder.path()).unwrap(), &ids).unwrap(),
        )
        .unwrap();
        assert_eq!(catalog.items().last().unwrap().id, "glow_stone");
        assert_eq!(catalog.recipes().last().unwrap().output.item, "glow_stone");
    }

    #[test]
    fn a_new_file_never_replaces_one_and_needs_a_good_id() {
        let folder = data();
        let ids = fs::read_to_string(folder.path().join("published_ids.txt")).unwrap();
        let files = || item_files::read(folder.path()).unwrap();
        let before = files();
        for (new, file) in [
            ("building/glass", "building/glass"),
            ("lighting/glass", "building/glass"),
            ("building/ore_deposit", "terrain/deposits"),
        ] {
            let id = new.split_once('/').unwrap().1;
            let error = create(new, folder.path()).unwrap_err();
            let problem = format!("{id} is there already, in data/items/{file}.toml");
            assert!(error.starts_with(&problem), "{error}");
        }
        let error = create("terrain/deposits", folder.path()).unwrap_err();
        assert_eq!(error, "data/items/terrain/deposits.toml is there already");
        let error = create("glow_stone", folder.path()).unwrap_err();
        assert!(error.starts_with("Write the folder too, such as building/glow_stone"));

        for wrong in ["", "Glow", "glow stone", "glow-stone", "glöw"] {
            let error = create(&format!("building/{wrong}"), folder.path()).unwrap_err();
            assert!(error.contains("only small letters, digits and _"));
            // Without `--new`, it is not suggested either.
            let preview = Preview::new(wrong.to_owned(), folder.path());
            assert_eq!(preview.message, Some(error));
        }
        for wrong in ["../glow", "/glow", "a/b/glow", "Garden/glow"] {
            let error = create(wrong, folder.path()).unwrap_err();
            assert!(error.contains("only small letters, digits and _"));
        }
        assert_eq!(files(), before);

        // A path that is right in every folder.
        let done = create("building/glow_stone", folder.path()).unwrap();
        let path = done.split('"').nth(1).unwrap();
        assert!(Path::new(path).is_absolute() && Path::new(path).exists());
        // A new folder is a new heading.
        create("garden/bench", folder.path()).unwrap();
        let bench = Preview::new("garden/bench".to_owned(), folder.path());
        assert_eq!(bench.name(), Some("Bench"));
        assert_eq!(files().len(), before.len() + 2);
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

        save(&folder, "building/door", "lihgt = 3");
        assert_eq!(preview.read(), "");
        // Glass is made from it.
        save(&folder, "resource/coal", "name = 3");
        assert!(
            preview
                .read()
                .starts_with("resource/coal.toml, line 1: 3 must be text")
        );
        save(&folder, "building/glass", "material = \"glass\"");
        assert!(
            preview
                .read()
                .starts_with("building/glass.toml: \"name\" is missing")
        );
    }

    #[test]
    fn an_item_of_a_family_changes_with_the_shared_lines() {
        let folder = data();
        let family = "[block.look]\ncolors = [\"#000000\"]\n\
                      [item.slate]\nname = \"Slate\"\n[item.granite]\nname = \"Granite\"\n";
        save(&folder, "building/stones", family);
        let mut preview = Preview::new("slate".to_owned(), folder.path());
        assert!(preview.read().starts_with("slate is new"));
        assert_eq!(preview.name(), Some("Slate"));
        assert_eq!(preview.file.as_deref(), Some("building/stones"));

        // Another item of the family does not matter, but what they share does.
        save(&folder, "building/stones", &format!("{family}light = 99"));
        assert!(preview.read().starts_with("slate is new"));
        save(&folder, "building/stones", &format!("light = 99\n{family}"));
        let mistake = "building/stones.toml, line 1 (slate): light must be from 1 to 15";
        assert!(preview.read().starts_with(mistake));
        // Then the items in it are not known.
        save(&folder, "building/stones", &format!("light = x\n{family}"));
        assert!(
            preview
                .read()
                .starts_with("building/stones.toml, line 1: a line must")
        );
        assert_eq!(preview.name(), Some("Slate"));
        let error = create("building/slate", folder.path()).unwrap_err();
        assert!(error.starts_with("slate is there already, in data/items/building/stones.toml"));

        save(&folder, "building/stones", &format!("light = 3\n{family}"));
        assert!(preview.read().starts_with("slate is new"));

        // A color that only another item uses does not matter, until this one does.
        let color = "block.look.colors = [\"glowing\"]\n";
        save(&folder, "building/stones", &format!("{family}{color}"));
        assert!(preview.read().starts_with("slate is new"));
        let family = family.replace("name = \"Slate\"\n", &format!("name = \"Slate\"\n{color}"));
        save(&folder, "building/stones", &family);
        let mistake = "building/stones.toml, line 5 (slate): \"glowing\" is not a color";
        assert!(preview.read().starts_with(mistake));
        // The names are read again too.
        fs::write(folder.path().join("colors.toml"), "glowing = \"#ffffff\"").unwrap();
        assert!(preview.read().starts_with("slate is new"));
        fs::write(folder.path().join("colors.toml"), "glowing = 3").unwrap();
        assert!(
            preview
                .read()
                .starts_with("colors.toml, line 1: write a color")
        );
    }
}
