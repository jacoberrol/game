//! The page to choose a server or to play alone, for players who start the game without a terminal.

use std::error::Error;
use std::fs;
use std::path::PathBuf;

use egui::{Align2, Color32, Id, Key, Rect, Stroke, Ui, Vec2, pos2, text_edit, vec2};
use game_core::name;
use game_draw::Material;
use game_server::ClockOptions;

use crate::DEFAULT_NAME;
use crate::address;
use crate::game::bar;
use crate::game::session::{Message, Session};
use crate::login::{Login, Store};
use crate::screens::hud::paper;
use crate::screens::overlay::{INK, PAPER};
use crate::screens::page::{self, MISSING, PALE_INK, Style, plain, strong};
use crate::screenshot::Start;
use crate::solo::Solo;

/// Sizes in points.
const WIDTH: f32 = 440.0;
const MARGIN: Vec2 = vec2(30.0, 24.0);
const TITLE: f32 = 52.0;
const LABEL: f32 = 24.0;
const FIELD: f32 = 40.0;
const GAP: f32 = 14.0;
const BUTTON: f32 = 48.0;
/// Between the button to join and the one to play alone.
const OR: f32 = 36.0;

/// Behind a problem, and in a field to write into.
const WARNING: Color32 = Color32::from_rgb(248, 216, 192);
const OPEN: Color32 = Color32::from_rgb(255, 250, 238);

/// The smallest window that has room for the page.
pub const ROOM: Vec2 = vec2(WIDTH + 40.0, 640.0);

/// The file with the server of the last time.
const LAST_SERVER: &str = "last_server.txt";
/// The file with the world for playing alone.
const WORLD: &str = "world.db";

/// What is typed on the page. It has no `Debug`, because the code is secret.
pub struct StartPage {
    /// Where the client keeps its files.
    folder: PathBuf,
    address: String,
    name: String,
    code: Code,
    /// The name of the login that the player has at an address.
    known: Option<(String, Option<String>)>,
    /// The URL of a server that wants another name or code than those of the login.
    refused: Option<String>,
    /// Why the player did not get in.
    problem: Option<Message>,
    /// While the client waits for the server.
    joining: Option<Joining>,
    /// What the player wants to do.
    choice: Option<Choice>,
    /// The keys are for the first field once it is drawn.
    first_field: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Choice {
    Join,
    PlayAlone,
}

/// An invite code and the server that it was typed for. It goes to no other.
#[derive(Default)]
struct Code {
    text: String,
    /// Its URL. Only a code that was typed before there was an address can wait for the first.
    server: Option<String>,
}

impl Code {
    /// Forgets the code if it is for another server than this one, which can also be none.
    fn keep_for(&mut self, server: Option<String>) {
        if self.text.is_empty() || self.server.is_some() && self.server != server {
            *self = Self::default();
        } else {
            self.server = server;
        }
    }
}

/// A server that has not answered yet.
pub struct Joining {
    pub session: Session,
    url: String,
    name: String,
    /// The world, if the player plays alone.
    pub solo: Option<Solo>,
}

/// A game that the player got into.
pub struct Joined {
    pub session: Session,
    /// The colors of its blocks.
    pub materials: Vec<Material>,
    /// A text that names the world.
    pub world: String,
    pub name: String,
    /// The world, if the player plays alone.
    pub solo: Option<Solo>,
}

impl StartPage {
    /// Shows the server and the name of the last time.
    pub fn new(folder: PathBuf) -> Self {
        let last = fs::read_to_string(folder.join(LAST_SERVER)).unwrap_or_default();
        let mut lines = last.lines().map(str::to_owned);
        let mut next = || lines.next().unwrap_or_default();
        Self {
            first_field: last.is_empty(),
            address: next(),
            name: next(),
            code: Code::default(),
            folder,
            known: None,
            refused: None,
            problem: None,
            joining: None,
            choice: None,
        }
    }

    /// A page for pictures.
    pub fn sample(start: Start) -> Self {
        let mut page = Self::new(PathBuf::new());
        if !matches!(start, Start::First) {
            page.first_field = false;
            page.address = "play.example.com".to_owned();
            page.name = "Hazel".to_owned();
        }
        match start {
            Start::First => {}
            Start::Later => page.known = Some((page.address.clone(), Some(page.name.clone()))),
            Start::Refused => {
                page.problem = Some(Message {
                    title: "The server did not let you in".to_owned(),
                    lines: vec!["this invite code does not work: it is wrong, used or too old. Ask for a new one".to_owned()],
                });
            }
        }
        page
    }

    /// Does what the player chose, and returns the game once there is one.
    pub fn advance(&mut self) -> Option<Joined> {
        let choice = self.choice.take().filter(|_| self.joining.is_none());
        let started = choice.map(|choice| match choice {
            Choice::Join => {
                let code = self.take_code();
                self.join(code).map_err(|(title, line)| Message {
                    title: title.to_owned(),
                    lines: vec![line],
                })
            }
            Choice::PlayAlone => self.play_alone().map_err(|error| Message {
                title: "Your world cannot be opened".to_owned(),
                lines: self.explain(&*error),
            }),
        });
        match started {
            Some(Ok(joining)) => (self.problem, self.joining) = (None, Some(joining)),
            Some(Err(problem)) => self.problem = Some(problem),
            None => {}
        }
        let mut joining = self.joining.take()?;
        if let Some(materials) = joining.session.receive() {
            let (solo, name) = (joining.solo, joining.name);
            let text = format!("{}\n{name}\n", self.address.trim());
            if solo.is_none()
                && let Err(error) = bar::write(&self.folder.join(LAST_SERVER), &text)
            {
                eprintln!("cannot remember the server: {error}");
            }
            return Some(Joined {
                session: joining.session,
                materials,
                world: solo.as_ref().map_or(joining.url, |_| "alone".to_owned()),
                name,
                solo,
            });
        }
        if let Some((problem, needs_other)) = joining.session.problem() {
            self.problem = Some(problem);
            if needs_other {
                self.refused = self.url();
                self.name = joining.name;
            }
        } else {
            self.joining = Some(joining);
        }
        None
    }

    /// The code for the server at the address. It is not shown again, whatever happens.
    fn take_code(&mut self) -> String {
        self.keep_code_here();
        std::mem::take(&mut self.code).text.trim().to_owned()
    }

    /// Starts to join, or says what is wrong in a title and a line.
    fn join(&self, code: String) -> Result<Joining, (&'static str, String)> {
        if self.address.trim().is_empty() {
            let line = "The person who runs the server knows it.".to_owned();
            return Err(("Write the address of a server", line));
        }
        let url = address::complete_url(&self.address)
            .map_err(|reason| ("This address does not work", reason))?;
        let store = Store::new(&self.folder.join("logins"), &url);
        let known =
            (store.read()).map_err(|error| ("Your login cannot be read", error.to_string()))?;
        // It stays in its file until there is another.
        let known = known.filter(|_| !self.is_refused());
        let name = match &known {
            Some((name, _)) => name.clone(),
            None => self.name.trim().to_owned(),
        };
        name::check(&name).map_err(|reason| ("Choose another name", reason))?;
        let login = if code.is_empty() {
            known.map_or(Login::None, |(_, token)| Login::Token(token))
        } else {
            (store.check()).map_err(|error| ("Your login cannot be kept", error.to_string()))?;
            Login::Code { code, store }
        };
        let mut session = Session::new(url.clone(), name.clone(), login, false)
            .map_err(|error| ("The game cannot connect", error.to_string()))?;
        session.names_options = false;
        Ok(Joining {
            session,
            url,
            name,
            solo: None,
        })
    }

    /// Opens the player's own world, with every item.
    pub fn play_alone(&self) -> Result<Joining, Box<dyn Error>> {
        fs::create_dir_all(&self.folder)?;
        let world = self.folder.join(WORLD);
        let solo = Solo::start(Some(&world), None, ClockOptions::default(), true)?;
        let (url, name) = (solo.url.clone(), DEFAULT_NAME.to_owned());
        let mut session = Session::new(url.clone(), name.clone(), Login::None, true)?;
        session.names_options = false;
        Ok(Joining {
            session,
            url,
            name,
            solo: Some(solo),
        })
    }

    /// Why the player's own world does not open, and where it is.
    fn explain(&self, error: &dyn Error) -> Vec<String> {
        let reason = error.source().unwrap_or(error);
        let place = format!("Its file is {}", self.folder.join(WORLD).display());
        vec![reason.to_string(), place]
    }

    /// The server at the address, in the same letters however it was typed.
    fn url(&self) -> Option<String> {
        let url = address::complete_url(&self.address).ok()?;
        Some(url.to_lowercase())
    }

    fn is_refused(&self) -> bool {
        self.refused.is_some() && self.refused == self.url()
    }

    /// Forgets the code if it is not for the server at the address, or not needed there.
    fn keep_code_here(&mut self) {
        self.code.keep_for(self.url());
        if self.known_name().is_some() {
            self.code = Code::default();
        }
    }

    /// The name of the player's login at the address, if there is one that the server accepts.
    fn known_name(&mut self) -> Option<String> {
        if (self.known.as_ref()).is_none_or(|(address, _)| *address != self.address) {
            let name = address::complete_url(&self.address).ok().and_then(|url| {
                let store = Store::new(&self.folder.join("logins"), &url);
                Some(store.read().ok()??.0)
            });
            self.known = Some((self.address.clone(), name));
        }
        let known = self.known.as_ref().filter(|_| !self.is_refused())?;
        known.1.clone()
    }

    pub fn draw(&mut self, ui: &mut Ui, screen: Rect) {
        if std::mem::take(&mut self.first_field) {
            ui.memory_mut(|memory| memory.request_focus(Id::unique("Address")));
        }
        // While the address is being typed, it is that of other servers for a moment.
        if !ui.memory(|memory| memory.has_focus(Id::unique("Address"))) {
            self.keep_code_here();
        }
        let width = WIDTH.min(screen.width() - 20.0);
        let room = width - 2.0 * MARGIN.x;
        let is_joining = self.joining.is_some();
        let mut known = self.known_name();
        let needs_code = known.is_none();

        let problem = self.problem.as_ref().map(|problem| {
            // Not more lines than the window has room for.
            let text = |text: &str, style: Style, lines| {
                page::wrap(ui.painter(), text, style, room - 28.0, lines)
            };
            let mut texts = vec![text(&problem.title, plain(17.0).colored(MISSING), 2)];
            let lines = problem.lines.iter();
            texts.extend(lines.map(|line| text(&sentence(line), plain(14.5), 4)));
            texts
        });
        let problem_height = problem.as_ref().map_or(0.0, |texts| {
            texts.iter().map(|text| text.size().y + 3.0).sum::<f32>() + 15.0 + GAP
        });
        let fields = if needs_code { 3.0 } else { 2.0 };
        let height =
            TITLE + problem_height + fields * (LABEL + FIELD + GAP) + 6.0 + BUTTON + OR + BUTTON;
        let size = vec2(width, height + 2.0 * MARGIN.y);
        let sheet = Align2::CENTER_CENTER.align_size_within_rect(size, screen);
        let inner = page::draw_sheet(ui, sheet, MARGIN);

        let title = inner.left_top() + vec2(0.0, 18.0);
        page::write(ui.painter(), title, "Join a server", strong(27.0), room);
        let mut top = inner.top() + TITLE;
        if let Some(texts) = problem {
            let size = vec2(room, problem_height - GAP);
            let area = Rect::from_min_size(pos2(inner.left(), top), size);
            paper(ui.painter(), area, 11.0, WARNING, 1.6, 3);
            let mut at = area.min + vec2(14.0, 9.0);
            for text in texts {
                let height = text.size().y;
                ui.painter().galley(at, text, INK);
                at.y += height + 3.0;
            }
            top += problem_height;
        }

        let mut row =
            |ui: &mut Ui, label: &str, note: &str, text: &mut String, is_open, is_secret| {
                let area = Rect::from_min_size(pos2(inner.left(), top), vec2(room, LABEL + FIELD));
                top = area.bottom() + GAP;
                let at = area.left_top() + vec2(2.0, 10.0);
                let end = page::write(ui.painter(), at, label, strong(15.0), room);
                let at = pos2(end + 10.0, at.y);
                let style = plain(14.0).colored(PALE_INK);
                page::write(ui.painter(), at, note, style, area.right() - at.x);
                let field = area.with_min_y(area.top() + LABEL);
                draw_field(ui, field, label, text, is_open && !is_joining, is_secret)
            };
        row(
            ui,
            "Address",
            "such as play.example.com",
            &mut self.address,
            true,
            false,
        );
        match &mut known {
            Some(name) => row(
                ui,
                "Name",
                "that you have on this server",
                name,
                false,
                false,
            ),
            None => row(ui, "Name", "that others see", &mut self.name, true, false),
        };
        let note = "from its owner, only needed once";
        if needs_code && row(ui, "Invite code", note, &mut self.code.text, true, true) {
            // The player can have left the address just now.
            self.code.keep_for(self.url());
        }

        let button = Rect::from_min_size(pos2(inner.left(), top + 6.0), vec2(room, BUTTON));
        let text = if is_joining { "Connecting ..." } else { "Join" };
        if draw_button(ui, button, text, !is_joining, true)
            || ui.input(|input| input.key_pressed(Key::Enter))
        {
            self.choice = Some(Choice::Join);
        }

        let middle = pos2(inner.center().x, button.bottom() + OR / 2.0 + 1.0);
        let style = plain(15.0).colored(PALE_INK);
        let half = page::width(ui.painter(), "or", style) / 2.0;
        page::write(ui.painter(), middle - vec2(half, 0.0), "or", style, room);
        let line = Stroke::new(1.0, PALE_INK.gamma_multiply(0.5));
        for side in [
            inner.left()..=middle.x - half - 12.0,
            middle.x + half + 12.0..=inner.right(),
        ] {
            ui.painter().hline(side, middle.y, line);
        }
        let button = button.translate(vec2(0.0, BUTTON + OR));
        if draw_button(ui, button, "Play alone", !is_joining, false) {
            self.choice = Some(Choice::PlayAlone);
        }
    }
}

/// Texts for the terminal often start with a small letter.
pub fn sentence(text: &str) -> String {
    let mut letters = text.chars();
    let first = letters.next().into_iter().flat_map(char::to_uppercase);
    first.chain(letters).collect()
}

/// Draws a button, and returns whether it was clicked.
fn draw_button(ui: &mut Ui, area: Rect, text: &str, is_open: bool, is_main: bool) -> bool {
    let (area, clicked) = if is_open {
        page::press(ui, area, Id::unique(text), 5, is_main)
    } else {
        paper(ui.painter(), area, 11.0, PAPER, 1.6, 5);
        (area, false)
    };
    let color = if is_open || is_main { INK } else { PALE_INK };
    let style = strong(19.0).colored(color);
    let half = page::width(ui.painter(), text, style) / 2.0;
    let at = area.center() - vec2(half, 0.0);
    page::write(ui.painter(), at, text, style, area.width());
    clicked
}

/// Draws a field to write into, or only its text if it is not open. Returns whether that changed.
fn draw_field(
    ui: &mut Ui,
    area: Rect,
    name: &str,
    text: &mut String,
    is_open: bool,
    is_secret: bool,
) -> bool {
    let id = Id::unique(name);
    let has_focus = ui.memory(|memory| memory.has_focus(id));
    let (fill, line) = match (is_open, has_focus) {
        (false, _) => (PAPER, 1.0),
        (true, false) => (OPEN, 1.6),
        (true, true) => (Color32::WHITE, 2.6),
    };
    paper(ui.painter(), area, 12.0, fill, line, 7);
    if text.is_empty() {
        // Otherwise it could bring back a code that was sent.
        text_edit::TextEditState::default().store(ui.ctx(), id);
    }
    let edit = page::text_field(text, id)
        .password(is_secret)
        .interactive(is_open);
    ui.put(area.shrink2(vec2(14.0, 8.0)), edit).changed()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use egui::{Context, Event, Modifiers, Pos2, RawInput, Shape};
    use futures_util::StreamExt;
    use game_proto::{ClientMessage, Hello, client_message};
    use game_server::{Config, Logins, WorldFile};
    use prost::Message as _;
    use tempfile::TempDir;
    use tokio::net::TcpListener;
    use tokio::time::{sleep, timeout};
    use tokio_tungstenite::accept_async;
    use tokio_tungstenite::tungstenite::protocol::CloseFrame;
    use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

    use super::*;

    /// A player in front of the page.
    struct Player {
        context: Context,
        page: StartPage,
        /// In seconds.
        time: f64,
    }

    impl Player {
        fn new(folder: &TempDir) -> Self {
            let mut player = Self {
                context: Context::default(),
                page: StartPage::new(folder.path().to_owned()),
                time: 0.0,
            };
            // The first picture chooses a field.
            player.draw(Vec::new());
            player
        }

        /// Draws once and returns all texts.
        fn draw(&mut self, events: Vec<Event>) -> Vec<String> {
            let screen = Rect::from_min_size(Pos2::ZERO, ROOM);
            // Long enough that undo goes back to the picture before.
            self.time += 2.0;
            let input = RawInput {
                screen_rect: Some(screen),
                time: Some(self.time),
                events,
                ..RawInput::default()
            };
            let mut output = (self.context).run_ui(input, |ui| self.page.draw(ui, screen));
            output.textures_delta.clear();
            let texts = output.shapes.into_iter().filter_map(|shape| {
                let Shape::Text(text) = shape.shape else {
                    return None;
                };
                let rect = text.galley.rect.translate(text.pos.to_vec2());
                // Only what is in a field can go on to the right of it.
                let is_inside = screen.top() <= rect.top() && rect.bottom() <= screen.bottom();
                assert!(is_inside, "{}", text.galley.text());
                Some(text.galley.text().to_owned())
            });
            texts.collect()
        }

        fn focus(&mut self, field: &str) {
            (self.context).memory_mut(|memory| memory.request_focus(Id::unique(field)));
            self.draw(Vec::new());
        }

        fn paste(&mut self, field: &str, text: &str) {
            self.focus(field);
            self.draw(vec![Event::Paste(text.to_owned())]);
        }

        /// Pastes over what is in the field.
        fn replace(&mut self, field: &str, text: &str) {
            self.focus(field);
            self.press(Key::A, Modifiers::COMMAND);
            // Pasting nothing would leave it.
            self.press(Key::Backspace, Modifiers::NONE);
            self.draw(vec![Event::Paste(text.to_owned())]);
        }

        fn press(&mut self, key: Key, modifiers: Modifiers) {
            self.draw(vec![Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }]);
        }

        /// Waits for the game, or returns what the page says instead.
        async fn join(&mut self) -> Result<Joined, String> {
            self.press(Key::Enter, Modifiers::NONE);
            self.wait().await
        }

        async fn play_alone(&mut self) -> Result<Joined, String> {
            // Until then, egui still answers with the places of the picture before.
            self.draw(Vec::new());
            let button = self.context.read_response(Id::unique("Play alone"));
            let pos = button.unwrap().rect.center();
            let button = |pressed| Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            self.draw(vec![Event::PointerMoved(pos), button(true), button(false)]);
            self.wait().await
        }

        async fn wait(&mut self) -> Result<Joined, String> {
            for _ in 0..1000 {
                if let Some(joined) = self.page.advance() {
                    return Ok(joined);
                }
                let texts = self.draw(Vec::new()).join("\n");
                if self.page.problem.is_some() {
                    return Err(texts);
                }
                assert!(texts.contains("Connecting"), "{texts}");
                sleep(Duration::from_millis(10)).await;
            }
            panic!("the server did not answer");
        }

        async fn refused(&mut self) -> String {
            let refused = self.join().await.err().expect("the player got in");
            assert!(!refused.contains("cargo") && !refused.contains("--"));
            refused
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_code_is_needed_once_and_then_joining_is_one_press() {
        let folder = TempDir::new().unwrap();
        let world = folder.path().join("world.db");
        let file = WorldFile::open(&world, None).unwrap();
        let mut logins = Logins::open(&world).unwrap();
        let (first, second) = (logins.invite(None).unwrap(), logins.invite(None).unwrap());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let config = Config {
            world: Some(file),
            logins: Some(logins),
            ..Config::default()
        };
        tokio::spawn(game_server::serve(listener, config));

        let mut player = Player::new(&folder);
        player.paste("Address", &format!(" {address} "));
        player.paste("Name", "Ann");
        let refused = player.refused().await;
        assert!(refused.contains("needs an invite code"), "{refused}");
        // What was typed is still there.
        assert!(refused.contains(&address) && refused.contains("Ann"));

        player.paste("Invite code", "WRONG-CODE");
        let refused = player.refused().await;
        assert!(refused.contains("does not work"), "{refused}");
        player.paste("Invite code", &format!("{first}\n"));
        let shown = player.draw(Vec::new()).join("\n");
        assert!(!shown.contains(&first[..4]), "the code can be read");
        assert_eq!(player.join().await.ok().unwrap().name, "Ann");

        let mut later = Player::new(&folder);
        let shown = later.draw(Vec::new());
        assert!(shown.contains(&address) && shown.contains(&"Ann".to_owned()));
        assert!(!shown.contains(&"Invite code".to_owned()));
        assert_eq!(later.join().await.ok().unwrap().name, "Ann");

        // A login that was lost on the server.
        let url = address::complete_url(&address).unwrap();
        let store = Store::new(&folder.path().join("logins"), &url);
        store.write("Ben", "LOST").unwrap();
        let mut lost = Player::new(&folder);
        let refused = lost.refused().await;
        assert!(refused.contains("Your login does not work"), "{refused}");
        assert!(refused.contains("Invite code"), "{refused}");
        // Somebody else can have the old name by now.
        lost.replace("Name", "Ann");
        lost.paste("Invite code", &second);
        let refused = lost.refused().await;
        assert!(refused.contains("This name is taken"));
        assert!(store.read().unwrap() == Some(("Ben".into(), "LOST".into())));
        lost.replace("Name", "Cid");
        lost.paste("Invite code", &second);
        assert_eq!(lost.join().await.ok().unwrap().name, "Cid");
        assert_eq!(store.read().unwrap().unwrap().0, "Cid");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn playing_alone_is_one_click_and_keeps_the_world() {
        let folder = TempDir::new().unwrap();
        // The first start of the game makes it.
        let mut player = Player::new(&folder);
        player.page.folder = folder.path().join("game-client");
        player.paste("Address", "play.example.com");
        let alone = player.play_alone().await.ok().unwrap();
        assert!(alone.solo.is_some());
        assert!(!player.page.folder.join(LAST_SERVER).exists());

        // Another window of the game.
        let mut second = Player::new(&folder);
        second.page.folder = player.page.folder.clone();
        let refused = second.play_alone().await.err().unwrap();
        assert!(refused.contains("It is open already"), "{refused}");
        assert!(refused.contains("Play alone"), "{refused}");

        alone.solo.unwrap().stop().unwrap();
        second.play_alone().await.ok().unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_world_that_does_not_open_is_left_as_it_is() {
        let folder = TempDir::new().unwrap();
        let world = folder.path().join(WORLD);
        drop(WorldFile::open(&world, None).unwrap());
        let file = rusqlite::Connection::open(&world).unwrap();
        file.pragma_update(None, "user_version", 1000).unwrap();
        drop(file);
        let newer = fs::read(&world).unwrap();
        for (content, reason) in [
            (newer, "A newer version of the game saved it"),
            (b"no world at all".repeat(100), "File is not a database"),
        ] {
            fs::write(&world, &content).unwrap();
            let refused = Player::new(&folder).play_alone().await.err().unwrap();
            assert!(refused.contains("Your world cannot be opened"));
            assert!(refused.contains(reason), "{refused}");
            assert!(refused.contains("Its file is"), "{refused}");
            assert!(fs::read(&world).unwrap() == content);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_is_wrong_is_said_on_the_page() {
        let folder = TempDir::new().unwrap();
        let mut player = Player::new(&folder);
        assert!(player.refused().await.contains("Write the address"));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        player.paste("Address", &address);
        assert!(player.refused().await.contains("1 to 24 characters"));

        player.paste("Name", "Ann");
        player.paste("Invite code", "SECRET");
        let (refused, _) = tokio::join!(player.refused(), async {
            drop(listener.accept().await.unwrap());
        });
        assert!(refused.contains("No game server answers"), "{refused}");
        assert!(!folder.path().join(LAST_SERVER).exists());
        // Neither the page nor the network goes on with the code.
        let again = timeout(Duration::from_millis(1500), listener.accept()).await;
        assert!(again.is_err());
        player.focus("Invite code");
        player.press(Key::Z, Modifiers::COMMAND);
        assert_eq!(player.page.code.text, "");

        drop(listener);
        player.replace("Address", &format!("{address}/{}", "long".repeat(200)));
        let refused = player.refused().await;
        assert!(refused.contains("No game server answers") && refused.contains("Join"));
    }

    /// Refuses the next player, and returns what the player said.
    async fn refuse(listener: &TcpListener, reason: &'static str) -> Hello {
        let accepted = timeout(Duration::from_secs(5), listener.accept()).await;
        let (stream, _) = accepted.expect("nobody came").unwrap();
        let mut socket = accept_async(stream).await.unwrap();
        let hello = socket.next().await.unwrap().unwrap().into_data();
        let close = CloseFrame {
            code: CloseCode::Policy,
            reason: reason.into(),
        };
        socket.close(Some(close)).await.unwrap();
        while let Some(Ok(_)) = socket.next().await {}
        match ClientMessage::decode(hello).unwrap().message {
            Some(client_message::Message::Hello(hello)) => hello,
            _ => panic!("this is no hello"),
        }
    }

    const REFUSED: &str = "this invite code does not work";

    #[tokio::test(flavor = "multi_thread")]
    async fn a_code_goes_only_to_the_server_that_it_was_typed_for() {
        let folder = TempDir::new().unwrap();
        let [known, new] = [(); 2].map(|()| TcpListener::bind("127.0.0.1:0"));
        let (known, new) = (known.await.unwrap(), new.await.unwrap());
        let address = |listener: &TcpListener| listener.local_addr().unwrap().to_string();
        let url = address::complete_url(&address(&known)).unwrap();
        let store = Store::new(&folder.path().join("logins"), &url);
        store.write("Ann", "TOKEN").unwrap();
        let mut player = Player::new(&folder);
        player.paste("Name", "Ben");

        // Without leaving the field for the address, and with.
        for leaves in [false, true] {
            player.replace("Address", "example.com");
            player.paste("Invite code", "FOREIGN");
            player.replace("Address", &address(&known));
            if leaves {
                player.focus("Name");
                assert_eq!(player.page.code.text, "");
            }
            let version = "This server is newer than your game. Get the new version.";
            let (refused, hello) = tokio::join!(player.refused(), refuse(&known, version));
            assert!(hello.invite_code.is_empty() && hello.token == "TOKEN");
            // Neither another name nor a code would help.
            assert!(!refused.contains("Invite code"), "{refused}");
        }
        player.replace("Address", "example.com");
        player.paste("Invite code", "FOREIGN");
        player.replace("Address", &address(&new));
        let (_, hello) = tokio::join!(player.refused(), refuse(&new, REFUSED));
        assert_eq!(hello.invite_code, "");

        // The same server, written in another way.
        player.paste("Invite code", "OWN");
        player.replace("Address", "example.com");
        player.replace("Address", &format!("ws://{}/play", address(&new)));
        player.focus("Name");
        let (_, hello) = tokio::join!(player.refused(), refuse(&new, REFUSED));
        assert_eq!(
            (hello.invite_code.as_str(), hello.name.as_str()),
            ("OWN", "Ben")
        );

        // The old code is gone, also if there was no address or none that works for a while.
        for between in ["", "my server"] {
            for has_letter in [false, true] {
                player.replace("Address", "example.com");
                player.paste("Invite code", "FOREIGN");
                player.replace("Address", between);
                player.paste("Invite code", if has_letter { "x" } else { "OWN" });
                if has_letter {
                    player.press(Key::Backspace, Modifiers::NONE);
                }
                player.replace("Address", &address(&new));
                let (_, hello) = tokio::join!(player.refused(), refuse(&new, REFUSED));
                assert_eq!(hello.invite_code, if has_letter { "" } else { "OWN" });
            }
        }

        let mut other = Player::new(&TempDir::new().unwrap());
        other.paste("Invite code", "FIRST");
        other.paste("Name", "Ben");
        other.paste("Address", &address(&new));
        let (_, hello) = tokio::join!(other.refused(), refuse(&new, REFUSED));
        assert_eq!(hello.invite_code, "FIRST");
    }

    /// Tries many orders of what a player can do. Each letter of a code is typed for the server at
    /// the address, or for the next one if there is none.
    #[test]
    fn no_letter_of_a_code_goes_to_another_server() {
        const ADDRESSES: [&str; 5] = [
            "a.example.com",
            "A.example.com/play",
            "b.example.com",
            "",
            "my server",
        ];
        const SERVERS: [Option<char>; 5] = [Some('a'), Some('a'), Some('b'), None, None];
        let folder = TempDir::new().unwrap();
        let (mut sent, mut random) = (0, 1_u64);
        for round in 0..2000 {
            let mut player = Player::new(&folder);
            let mut server = None;
            // The server of each letter.
            let mut letters: Vec<Option<char>> = Vec::new();
            let mut did = Vec::new();
            for _ in 0..12 {
                random = random
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                let chance = (random >> 33) as usize;
                let action = chance % 8;
                did.push(action);
                match action {
                    0..=2 => {
                        let chosen = chance / 8 % ADDRESSES.len();
                        did.push(chosen);
                        player.replace("Address", ADDRESSES[chosen]);
                        server = SERVERS[chosen];
                        assert_eq!(player.page.address, ADDRESSES[chosen]);
                    }
                    3 | 4 => {
                        let letter = char::from_u32('\u{4e00}' as u32 + letters.len() as u32);
                        let paste = Event::Paste(letter.unwrap().to_string());
                        letters.push(server);
                        if action == 3 {
                            player.focus("Invite code");
                            player.draw(vec![paste]);
                        } else {
                            let id = Id::unique("Invite code");
                            let field = player.context.read_response(id).unwrap().rect.center();
                            let button = |pressed| Event::PointerButton {
                                pos: field,
                                button: egui::PointerButton::Primary,
                                pressed,
                                modifiers: Modifiers::NONE,
                            };
                            let moved = Event::PointerMoved(field);
                            let click = [moved, button(true), button(false), paste.clone()];
                            player.draw(click.into());
                            // The field takes nothing in the picture with the click.
                            player.draw(vec![paste]);
                        }
                    }
                    5 => player.focus("Name"),
                    6 => {
                        player.focus("Invite code");
                        let (key, modifiers) = [
                            (Key::Z, Modifiers::COMMAND),
                            (Key::Backspace, Modifiers::NONE),
                        ][chance / 8 % 2];
                        player.press(key, modifiers);
                    }
                    _ => {
                        player.press(Key::Enter, Modifiers::NONE);
                        let code = player.page.take_code();
                        // Without an address, nothing is sent.
                        for letter in code.chars().filter(|_| server.is_some()) {
                            let owner = letters[letter as usize - '\u{4e00}' as usize];
                            assert!(owner.is_none() || owner == server, "{round}: {did:?}");
                            sent += 1;
                        }
                    }
                }
                let address = Id::unique("Address");
                let is_left = !player.context.memory(|memory| memory.has_focus(address));
                if is_left && server.is_some() {
                    for owner in &mut letters {
                        *owner = owner.or(server);
                    }
                }
            }
        }
        assert!(sent > 500, "only {sent} letters were sent");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn nothing_can_be_changed_while_joining() {
        let folder = TempDir::new().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let mut player = Player::new(&folder);
        player.paste("Address", &address);
        player.paste("Name", "Ann");
        for _ in 0..3 {
            player.press(Key::Enter, Modifiers::NONE);
            assert!(player.page.advance().is_none());
            for field in ["Address", "Name", "Invite code"] {
                player.paste(field, "x");
            }
            sleep(Duration::from_millis(100)).await;
        }
        let page = &player.page;
        assert_eq!((&page.address, page.name.as_str()), (&address, "Ann"));
        assert_eq!(page.code.text, "");
        let _first = listener.accept().await.unwrap();
        let second = timeout(Duration::from_millis(500), listener.accept()).await;
        assert!(second.is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_code_is_not_used_if_the_login_cannot_be_kept() {
        let folder = TempDir::new().unwrap();
        let logins = folder.path().join("logins");
        let url = address::complete_url("127.0.0.1:1").unwrap();
        Store::new(&logins, &url).write("Ann", "TOKEN").unwrap();
        let file = fs::read_dir(&logins)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        fs::remove_file(&file).unwrap();
        // In the way of the new file.
        fs::create_dir(file.with_extension("new")).unwrap();

        let mut player = Player::new(&folder);
        player.paste("Address", "127.0.0.1:1");
        player.paste("Name", "Ann");
        player.paste("Invite code", "CODE");
        assert!(player.refused().await.contains("Your login cannot be kept"));
    }
}
