//! The page to choose a server, for players who start the game without a terminal.

use std::fs;
use std::path::PathBuf;

use egui::{Align2, Color32, Id, Key, Rect, Ui, Vec2, pos2, text_edit, vec2};
use game_core::name;
use game_draw::Material;

use crate::bar;
use crate::hud::paper;
use crate::login::{Login, Store};
use crate::network;
use crate::overlay::{INK, PAPER};
use crate::page::{self, MISSING, PALE_INK, Style, plain, strong};
use crate::screenshot::Start;
use crate::session::{Message, Session};

/// Sizes in points.
const WIDTH: f32 = 440.0;
const MARGIN: Vec2 = vec2(30.0, 24.0);
const TITLE: f32 = 52.0;
const LABEL: f32 = 24.0;
const FIELD: f32 = 40.0;
const GAP: f32 = 14.0;
const BUTTON: f32 = 48.0;

/// Behind a problem, and in a field to write into.
const WARNING: Color32 = Color32::from_rgb(248, 216, 192);
const OPEN: Color32 = Color32::from_rgb(255, 250, 238);

/// The smallest window that has room for the page.
pub const ROOM: Vec2 = vec2(WIDTH + 40.0, 560.0);

/// The file with the server of the last time.
const LAST_SERVER: &str = "last_server.txt";

/// What is typed on the page. It has no `Debug`, because the code is secret.
pub struct StartPage {
    /// Where the client keeps its files.
    folder: PathBuf,
    address: String,
    name: String,
    code: String,
    /// The name of the login that the player has at an address.
    known: Option<(String, Option<String>)>,
    /// The address of a server that did not accept the login.
    refused: Option<String>,
    /// Why the player did not get in.
    problem: Option<Message>,
    /// While the client waits for the server.
    joining: Option<Joining>,
    /// The player wants to join.
    pressed: bool,
    /// The keys are for the first field once it is drawn.
    first_field: bool,
}

/// A server that has not answered yet.
struct Joining {
    session: Session,
    url: String,
    name: String,
}

/// A game that the player got into.
pub struct Joined {
    pub session: Session,
    /// The colors of its blocks.
    pub materials: Vec<Material>,
    pub url: String,
    pub name: String,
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
            code: String::new(),
            folder,
            known: None,
            refused: None,
            problem: None,
            joining: None,
            pressed: false,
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

    /// Joins a server when the player wants to, and returns the game once there is one.
    pub fn advance(&mut self) -> Option<Joined> {
        if std::mem::take(&mut self.pressed) && self.joining.is_none() {
            // Not shown again, whatever happens.
            let code = std::mem::take(&mut self.code).trim().to_owned();
            match self.join(code) {
                Ok(joining) => (self.problem, self.joining) = (None, Some(joining)),
                Err((title, line)) => {
                    let (title, lines) = (title.to_owned(), vec![line]);
                    self.problem = Some(Message { title, lines });
                }
            }
        }
        let mut joining = self.joining.take()?;
        if let Some(materials) = joining.session.receive() {
            let Joining { session, url, name } = joining;
            let text = format!("{}\n{name}\n", self.address.trim());
            if let Err(error) = bar::write(&self.folder.join(LAST_SERVER), &text) {
                eprintln!("cannot remember the server: {error}");
            }
            return Some(Joined {
                session,
                materials,
                url,
                name,
            });
        }
        if let Some((problem, is_refused)) = joining.session.problem() {
            self.problem = Some(problem);
            self.refused = is_refused.then(|| self.address.clone());
        } else {
            self.joining = Some(joining);
        }
        None
    }

    /// Starts to join, or says what is wrong in a title and a line.
    fn join(&self, code: String) -> Result<Joining, (&'static str, String)> {
        if self.address.trim().is_empty() {
            let line = "The person who runs the server knows it.".to_owned();
            return Err(("Write the address of a server", line));
        }
        let url = network::complete_url(&self.address)
            .map_err(|reason| ("This address does not work", reason))?;
        let store = Store::new(&self.folder.join("logins"), &url);
        let known =
            (store.read()).map_err(|error| ("Your login cannot be read", error.to_string()))?;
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
        Ok(Joining { session, url, name })
    }

    /// The name of the player's login at the address, if there is one.
    fn known_name(&mut self) -> Option<String> {
        if (self.known.as_ref()).is_none_or(|(address, _)| *address != self.address) {
            let name = network::complete_url(&self.address).ok().and_then(|url| {
                let store = Store::new(&self.folder.join("logins"), &url);
                Some(store.read().ok()??.0)
            });
            self.known = Some((self.address.clone(), name));
        }
        self.known.as_ref().and_then(|(_, name)| name.clone())
    }

    pub fn draw(&mut self, ui: &mut Ui, screen: Rect) {
        if std::mem::take(&mut self.first_field) {
            ui.memory_mut(|memory| memory.request_focus(Id::unique("Address")));
        }
        let width = WIDTH.min(screen.width() - 20.0);
        let room = width - 2.0 * MARGIN.x;
        let is_joining = self.joining.is_some();
        let mut known = self.known_name();
        let needs_code = known.is_none() || self.refused.as_ref() == Some(&self.address);

        let problem = self.problem.as_ref().map(|problem| {
            let text =
                |text: &str, style: Style| page::wrap(ui.painter(), text, style, room - 28.0);
            let mut texts = vec![text(&problem.title, plain(17.0).colored(MISSING))];
            texts.extend((problem.lines.iter()).map(|line| text(&sentence(line), plain(14.5))));
            texts
        });
        let problem_height = problem.as_ref().map_or(0.0, |texts| {
            texts.iter().map(|text| text.size().y + 3.0).sum::<f32>() + 15.0 + GAP
        });
        let fields = if needs_code { 3.0 } else { 2.0 };
        let height = TITLE + problem_height + fields * (LABEL + FIELD + GAP) + 6.0 + BUTTON;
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
                draw_field(ui, field, label, text, is_open && !is_joining, is_secret);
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
        }
        if needs_code {
            let note = "from its owner, only needed once";
            row(ui, "Invite code", note, &mut self.code, true, true);
        }

        let button = Rect::from_min_size(pos2(inner.left(), top + 6.0), vec2(room, BUTTON));
        let text = if is_joining { "Connecting ..." } else { "Join" };
        let (button, clicked) = if is_joining {
            paper(ui.painter(), button, 11.0, PAPER, 1.6, 5);
            (button, false)
        } else {
            page::press(ui, button, Id::unique("join"), 5, true)
        };
        let style = strong(19.0);
        let left = button.center().x - page::width(ui.painter(), text, style) / 2.0;
        page::write(
            ui.painter(),
            pos2(left, button.center().y),
            text,
            style,
            room,
        );
        self.pressed |= clicked || ui.input(|input| input.key_pressed(Key::Enter));
    }
}

/// Texts for the terminal often start with a small letter.
fn sentence(text: &str) -> String {
    let mut letters = text.chars();
    let first = letters.next().into_iter().flat_map(char::to_uppercase);
    first.chain(letters).collect()
}

/// Draws a field to write into, or only its text if it is not open.
fn draw_field(
    ui: &mut Ui,
    area: Rect,
    name: &str,
    text: &mut String,
    is_open: bool,
    is_secret: bool,
) {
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
    ui.put(area.shrink2(vec2(14.0, 8.0)), edit);
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use egui::{Context, Event, Modifiers, Pos2, RawInput, Shape};
    use game_server::{Config, Logins, WorldFile};
    use tempfile::TempDir;
    use tokio::net::TcpListener;
    use tokio::time::{sleep, timeout};

    use super::*;

    /// A player in front of the page.
    struct Player {
        context: Context,
        page: StartPage,
    }

    impl Player {
        fn new(folder: &TempDir) -> Self {
            Self {
                context: Context::default(),
                page: StartPage::new(folder.path().to_owned()),
            }
        }

        /// Draws once and returns all texts.
        fn draw(&mut self, events: Vec<Event>) -> Vec<String> {
            let screen = Rect::from_min_size(Pos2::ZERO, ROOM);
            let input = RawInput {
                screen_rect: Some(screen),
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
                assert!(screen.contains_rect(rect), "{}", text.galley.text());
                Some(text.galley.text().to_owned())
            });
            texts.collect()
        }

        fn paste(&mut self, field: &str, text: &str) {
            (self.context).memory_mut(|memory| memory.request_focus(Id::unique(field)));
            self.draw(vec![Event::Paste(text.to_owned())]);
        }

        fn press_enter(&mut self) {
            self.draw(vec![Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::default(),
            }]);
        }

        /// Waits for the game, or returns what the page says instead.
        async fn join(&mut self) -> Result<Joined, String> {
            self.press_enter();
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
        let url = network::complete_url(&address).unwrap();
        let store = Store::new(&folder.path().join("logins"), &url);
        store.write("Ben", "LOST").unwrap();
        let mut lost = Player::new(&folder);
        let refused = lost.refused().await;
        assert!(refused.contains("Your login does not work"), "{refused}");
        assert!(refused.contains("Invite code"), "{refused}");
        lost.paste("Invite code", &second);
        assert_eq!(lost.join().await.ok().unwrap().name, "Ben");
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
        let undo = Event::Key {
            key: Key::Z,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        };
        player.draw(vec![undo]);
        assert_eq!(player.page.code, "");
    }
}
