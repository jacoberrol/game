//! One game on a server: turns events from the network and the player's input into what the
//! window shows. Makes no graphics calls.

use std::collections::HashMap;
use std::sync::mpsc::Receiver;
use std::time::Instant;

use game_core::movement::{Input, Settings, SolidBlocks};
use game_core::position::BlockPos;
use glam::{DVec3, Vec3};
use tokio::sync::mpsc::UnboundedSender;

use crate::network::{self, Event, Joined, OtherPlayer, Problem, Update};
use crate::players::Players;
use crate::prediction::{Clock, Prediction};
use crate::terrain::{Terrain, VIEW_DISTANCE};
use crate::textures::Texture;

pub struct Session {
    url: String,
    events: Receiver<Event>,
    status: Status,
    clock: Clock,
    /// The current game, or the last one after losing the connection.
    game: Option<Game>,
}

enum Status {
    /// For the first time.
    Connecting,
    Playing,
    Disconnected {
        problem: Problem,
        /// Still set during the next attempt.
        retry_at: Option<Instant>,
    },
}

pub struct Game {
    pub terrain: Terrain,
    pub movement: Settings,
    solid: SolidBlocks,
    prediction: Prediction,
    others: Players,
    names: HashMap<u32, String>,
    inputs: UnboundedSender<game_proto::Input>,
}

/// Something to tell the player about the connection.
#[derive(Debug, PartialEq, Eq)]
pub struct Message {
    pub title: String,
    pub lines: Vec<String>,
}

impl Session {
    /// Starts to connect.
    pub fn new(url: String, name: String) -> std::io::Result<Self> {
        Ok(Self {
            events: network::start(url.clone(), name)?,
            url,
            status: Status::Connecting,
            clock: Clock::new(Instant::now()),
            game: None,
        })
    }

    pub fn game_mut(&mut self) -> Option<&mut Game> {
        self.game.as_mut()
    }

    /// Takes in everything that arrived. Returns the block textures if a new game started.
    pub fn receive(&mut self) -> Option<Vec<Texture>> {
        let mut new_textures = None;
        while let Ok(event) = self.events.try_recv() {
            new_textures = self.handle(event).or(new_textures);
        }
        new_textures
    }

    fn handle(&mut self, event: Event) -> Option<Vec<Texture>> {
        match event {
            Event::Joined(joined) => {
                let (game, textures) = Game::new(*joined);
                self.game = Some(game);
                self.status = Status::Playing;
                return Some(textures);
            }
            Event::Disconnected { problem, retry_in } => {
                self.status = Status::Disconnected {
                    problem,
                    retry_at: retry_in.map(|delay| Instant::now() + delay),
                };
            }
            event => {
                if let Some(game) = &mut self.game {
                    game.receive(event);
                }
            }
        }
        None
    }

    /// When [`tick`](Self::tick) has something to do again.
    pub fn next_tick(&self) -> Instant {
        self.clock.next()
    }

    /// Moves the player by the ticks that are due. Returns whether there were any.
    pub fn tick(&mut self, now: Instant, input: Input) -> bool {
        let due = self.clock.take_due(now);
        if let Some(game) = &mut self.game {
            let playing = matches!(self.status, Status::Playing);
            for _ in 0..due {
                game.tick(playing, input);
            }
        }
        due > 0
    }

    /// Where the player's eyes are, or `None` before the first game.
    pub fn eyes(&self, now: Instant) -> Option<Vec3> {
        let game = self.game.as_ref()?;
        let feet = game.prediction.view(&self.clock, now);
        Some((feet + DVec3::Y * game.movement.eye_height()).as_vec3())
    }

    /// What to show over the view, or `None` while playing.
    pub fn message(&self, now: Instant) -> Option<Message> {
        let (title, mut lines, retry_at) = match &self.status {
            Status::Playing => return None,
            Status::Connecting => (format!("Connecting to {}", self.url), vec![], None),
            Status::Disconnected { problem, retry_at } => {
                let (title, lines) = match problem {
                    Problem::NoServer(details) => (
                        format!("No game server answers at {}", self.url),
                        vec![
                            "Start one with: cargo serve".to_owned(),
                            "Or join another one with: cargo play --server <url>".to_owned(),
                            format!("({details})"),
                        ],
                    ),
                    Problem::Lost(details) => {
                        ("Connection lost".to_owned(), vec![format!("({details})")])
                    }
                    Problem::Refused(reason) => (
                        "The server did not let you in".to_owned(),
                        vec![reason.clone()],
                    ),
                };
                (title, lines, *retry_at)
            }
        };
        if let Some(retry_at) = retry_at {
            let left = retry_at.saturating_duration_since(now);
            lines.push(match left.as_millis().div_ceil(1000) {
                0 => "Trying again now".to_owned(),
                seconds => format!("Trying again in {seconds} s"),
            });
        }
        Some(Message { title, lines })
    }
}

impl Game {
    fn new(joined: Joined) -> (Self, Vec<Texture>) {
        let world = joined.world;
        let game = Self {
            terrain: Terrain::new(world.looks, VIEW_DISTANCE),
            movement: world.movement,
            solid: world.solid,
            prediction: Prediction::new(joined.spawn, Instant::now()),
            others: Players::default(),
            names: HashMap::new(),
            inputs: joined.inputs,
        };
        (game, world.textures)
    }

    fn receive(&mut self, event: Event) {
        match event {
            Event::PlayerList(names) => self.names = names,
            Event::Positions(update) => {
                self.correct(&update, Instant::now());
                self.others.update(update.received, &update.others);
            }
            Event::Column(column, chunks) => self.terrain.insert(column, chunks),
            Event::DropColumns(columns) => {
                for column in columns {
                    self.terrain.remove(column);
                }
            }
            // About the connection.
            Event::Joined(_) | Event::Disconnected { .. } => {}
        }
    }

    /// Returns how far off the prediction was, in blocks.
    fn correct(&mut self, update: &Update, now: Instant) -> f64 {
        let is_solid = |pos: BlockPos| self.solid.is_solid(self.terrain.block(pos));
        self.prediction.correct(
            &self.movement,
            update.last_input,
            update.body,
            is_solid,
            now,
        )
    }

    fn tick(&mut self, playing: bool, input: Input) {
        let position = DVec3::from(self.prediction.body().position).as_vec3();
        // Missing land would stop the player here and not on the server, so wait for it.
        if !playing || !self.terrain.has_land_around(position) {
            self.prediction.rest();
            return;
        }
        let is_solid = |pos: BlockPos| self.solid.is_solid(self.terrain.block(pos));
        let number = self.prediction.tick(&self.movement, input, is_solid);
        // If the connection is gone, an event says so soon.
        let _ = self.inputs.send(game_proto::Input {
            number,
            right: input.right,
            forward: input.forward,
            jump: input.jump,
            yaw: input.yaw,
            pitch: input.pitch,
        });
    }

    /// The other players and their names, if known.
    pub fn others(&self, now: Instant) -> impl Iterator<Item = (OtherPlayer, Option<&str>)> {
        (self.others.at(now)).map(|other| {
            let name = self.names.get(&other.id).map(String::as_str);
            (other, name)
        })
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::sync::mpsc::RecvTimeoutError;
    use std::time::Duration;

    use futures_util::{SinkExt, StreamExt};
    use game_proto::{Pong, ServerMessage, Welcome, server_message};
    use game_server::Config;
    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::task::{JoinHandle, JoinSet};
    use tokio::time::sleep;
    use tokio_tungstenite::accept_async;
    use tokio_tungstenite::tungstenite::Message as Frame;

    use super::*;
    use crate::world::tests::{ITEMS, MOVEMENT, RECIPES};
    use prost::Message as _;

    /// Half of the added round trip.
    const DELAY: Duration = Duration::from_millis(40);

    async fn listen() -> (TcpListener, SocketAddr) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        (listener, address)
    }

    async fn start_server() -> SocketAddr {
        let (listener, address) = listen().await;
        tokio::spawn(game_server::serve(listener, Config::default()));
        address
    }

    /// Passes everything on to the server `DELAY` later, plus up to `variation`. Aborting it
    /// cuts all connections.
    fn start_relay(
        listener: TcpListener,
        server: SocketAddr,
        variation: Duration,
    ) -> JoinHandle<()> {
        tokio::spawn(async move {
            let mut connections = JoinSet::new();
            while let Ok((player, _)) = listener.accept().await {
                let server = TcpStream::connect(server).await.unwrap();
                player.set_nodelay(true).unwrap();
                server.set_nodelay(true).unwrap();
                let (from_player, to_player) = player.into_split();
                let (from_server, to_server) = server.into_split();
                connections.spawn(pass_on(from_player, to_server, variation));
                connections.spawn(pass_on(from_server, to_player, variation));
            }
        })
    }

    async fn pass_on(
        mut from: impl AsyncRead + Unpin,
        mut to: impl AsyncWrite + Unpin,
        variation: Duration,
    ) {
        let (queue, mut waiting) = tokio::sync::mpsc::unbounded_channel();
        let read = async move {
            let mut bytes = vec![0; 64 * 1024];
            // Any numbers that look random will do.
            let mut random = 1_u32;
            while let Ok(count @ 1..) = from.read(&mut bytes).await {
                random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let extra = variation * (random >> 24) / 255;
                let due = tokio::time::Instant::now() + DELAY + extra;
                queue.send((due, bytes[..count].to_vec())).unwrap();
            }
        };
        let write = async move {
            while let Some((due, bytes)) = waiting.recv().await {
                tokio::time::sleep_until(due).await;
                if to.write_all(&bytes).await.is_err() {
                    return;
                }
            }
        };
        tokio::join!(read, write);
    }

    fn join(address: SocketAddr, name: &str) -> Session {
        Session::new(format!("ws://{address}/play"), name.to_owned()).unwrap()
    }

    /// Runs the session as the window does, until `done`.
    async fn play_until(session: &mut Session, what: &str, done: impl Fn(&Session) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !done(session) {
            assert!(Instant::now() < deadline, "not in time: {what}");
            session.receive();
            session.tick(Instant::now(), Input::default());
            sleep(Duration::from_millis(5)).await;
        }
    }

    fn can_walk(session: &Session) -> bool {
        (session.game.as_ref()).is_some_and(|game| {
            let position = DVec3::from(game.prediction.body().position).as_vec3();
            session.message(Instant::now()).is_none() && game.terrain.has_land_around(position)
        })
    }

    fn title(session: &Session) -> String {
        (session.message(Instant::now())).map_or(String::new(), |message| message.title)
    }

    /// What happened during a walk.
    #[derive(Default, Debug)]
    struct Walk {
        /// The size of every correction, in blocks.
        corrections: Vec<f64>,
        ticks_in_air: u32,
        ticks_against_walls: u32,
    }

    impl Walk {
        fn largest_correction(&self) -> f64 {
            self.corrections.iter().copied().fold(0.0, f64::max)
        }

        /// Plays with the same input for a while.
        async fn go(&mut self, session: &mut Session, input: Input, time: Duration) {
            let end = Instant::now() + time;
            while Instant::now() < end {
                while let Ok(event) = session.events.try_recv() {
                    if let (Event::Positions(update), Some(game)) = (&event, &mut session.game) {
                        // Handling it again below changes nothing.
                        self.corrections.push(game.correct(update, Instant::now()));
                    }
                    session.handle(event);
                }
                let ticked = session.tick(Instant::now(), input);
                assert_eq!(session.message(Instant::now()), None);

                let body = session.game.as_ref().unwrap().prediction.body();
                if ticked && input != Input::default() {
                    self.ticks_in_air += u32::from(!body.on_ground);
                    let blocked = body.velocity[0] == 0.0 || body.velocity[2] == 0.0;
                    self.ticks_against_walls += u32::from(blocked);
                }
                sleep(Duration::from_millis(5)).await;
            }
        }

        /// Walks in all directions, first against the hills and then jumping over them.
        async fn around(session: &mut Session) -> Self {
            let mut walk = Self::default();
            for turn in 0..8_u32 {
                let input = Input {
                    right: 0.5,
                    forward: 1.0,
                    jump: turn % 2 == 1,
                    yaw: 0.4 + f64::from(turn / 2) * std::f64::consts::FRAC_PI_2,
                    pitch: 0.0,
                };
                walk.go(session, input, Duration::from_millis(500)).await;
            }
            assert!(walk.ticks_in_air > 5, "{walk:?}");
            assert!(walk.ticks_against_walls > 5, "{walk:?}");
            assert!(walk.corrections.len() > 20, "{walk:?}");
            walk
        }

        /// Stands still until both sides have caught up, and checks that they agree.
        async fn settle(session: &mut Session) {
            let mut walk = Self::default();
            let still = Input::default();
            walk.go(session, still, Duration::from_millis(1000)).await;
            let last = &walk.corrections[walk.corrections.len() - 3..];
            assert_eq!(last, [0.0; 3], "{walk:?}");
            let game = session.game.as_ref().unwrap();
            let body = DVec3::from(game.prediction.body().position);
            assert_eq!(game.prediction.view(&session.clock, Instant::now()), body);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn steady_delay_needs_no_corrections() {
        let (listener, address) = listen().await;
        start_relay(listener, start_server().await, Duration::ZERO);
        let mut session = join(address, "steady");
        play_until(&mut session, "land", can_walk).await;

        let walk = Walk::around(&mut session).await;

        // Much less than a pixel.
        assert!(walk.largest_correction() < 0.001, "{walk:?}");
        Walk::settle(&mut session).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn varying_delay_and_wrong_predictions_settle_exactly() {
        let (listener, address) = listen().await;
        // Half in each direction.
        let variation = Duration::from_millis(10);
        start_relay(listener, start_server().await, variation);
        let mut session = join(address, "varying");
        play_until(&mut session, "land", can_walk).await;

        Walk::around(&mut session).await;
        Walk::settle(&mut session).await;

        // Now the client believes that it is somewhere else.
        let game = session.game.as_mut().unwrap();
        game.prediction.misplace(DVec3::new(0.7, 1.5, -0.4));
        let mut walk = Walk::default();
        let still = Input::default();
        walk.go(&mut session, still, Duration::from_millis(300))
            .await;
        assert!(walk.largest_correction() > 0.1, "{walk:?}");
        Walk::settle(&mut session).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn two_players_see_each_other() {
        let server = start_server().await;
        let mut ann = join(server, "Ann");
        let mut ben = join(server, "Ben");

        let sees = |session: &Session, name| {
            (session.game.as_ref()).is_some_and(|game| {
                game.others(Instant::now())
                    .any(|(_, seen)| seen == Some(name))
            })
        };
        play_until(&mut ann, "Ben", |ann| sees(ann, "Ben")).await;
        play_until(&mut ben, "Ann", |ben| sees(ben, "Ann")).await;
        drop(ben);
        play_until(&mut ann, "Ben leaving", |ann| !sees(ann, "Ben")).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_lost_connection_is_shown_and_joined_again() {
        let server = start_server().await;
        let (listener, address) = listen().await;
        let relay = start_relay(listener, server, Duration::ZERO);
        let mut session = join(address, "loser");
        play_until(&mut session, "land", can_walk).await;

        relay.abort();
        let lost = |session: &Session| title(session) == "Connection lost";
        play_until(&mut session, "losing the connection", lost).await;
        // The last view stays.
        assert!(session.eyes(Instant::now()).is_some());

        let listener = TcpListener::bind(address).await.unwrap();
        start_relay(listener, server, Duration::ZERO);
        play_until(&mut session, "joining again", can_walk).await;
        let mut walk = Walk::default();
        let forward = Input {
            forward: 1.0,
            ..Input::default()
        };
        walk.go(&mut session, forward, Duration::from_millis(500))
            .await;
        assert_ne!(session.game.unwrap().prediction.body().velocity, [0.0; 3]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_player_sees_why_and_does_not_retry() {
        let mut session = join(start_server().await, "a name that is much too long");

        let refused = |session: &Session| title(session) == "The server did not let you in";
        play_until(&mut session, "the refusal", refused).await;

        let message = session.message(Instant::now()).unwrap();
        assert_eq!(message.lines, ["the name must have 1 to 24 characters"]);
        let ended = session.events.recv_timeout(Duration::from_secs(5));
        assert!(matches!(ended, Err(RecvTimeoutError::Disconnected)));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn another_program_on_the_port_is_no_game_server() {
        let (listener, address) = listen().await;
        // Like AirPlay on a Mac.
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let _ = stream.read(&mut [0; 4096]).await;
                let answer = b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n";
                let _ = stream.write_all(answer).await;
            }
        });
        let mut session = join(address, "early");

        let missing = |session: &Session| title(session).starts_with("No game server answers");
        play_until(&mut session, "the explanation", missing).await;

        let lines = (session.message(Instant::now()).unwrap().lines).join("\n");
        for part in [
            "cargo serve",
            "--server <url>",
            "403",
            "Trying again in 1 s",
        ] {
            assert!(lines.contains(part), "{lines}");
        }
    }

    /// Welcomes players and then sends them `next`, if any, and nothing else.
    async fn start_fake_server(next: Option<server_message::Message>) -> SocketAddr {
        let welcome = server_message::Message::Welcome(Welcome {
            spawn: Some(Default::default()),
            items: ITEMS.to_owned(),
            recipes: RECIPES.to_owned(),
            movement: MOVEMENT.to_owned(),
            ..Default::default()
        });
        let (listener, address) = listen().await;
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let mut player = accept_async(stream).await.unwrap();
                for message in [Some(welcome.clone()), next.clone()].into_iter().flatten() {
                    let message = ServerMessage {
                        message: Some(message),
                    };
                    let frame = Frame::Binary(message.encode_to_vec().into());
                    player.send(frame).await.unwrap();
                }
                while let Some(Ok(_)) = player.next().await {}
            }
        });
        address
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn bad_data_ends_the_connection() {
        let pong = server_message::Message::Pong(Pong { id: 1 });
        let mut session = join(start_fake_server(Some(pong)).await, "victim");

        let lost = |session: &Session| title(session) == "Connection lost";
        play_until(&mut session, "losing the connection", lost).await;

        let lines = (session.message(Instant::now()).unwrap().lines).join("\n");
        assert!(lines.contains("does not understand"), "{lines}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_silent_server_counts_as_lost_after_five_seconds() {
        let mut session = join(start_fake_server(None).await, "patient");
        let joined = |session: &Session| session.game.is_some();
        play_until(&mut session, "the welcome", joined).await;
        let start = Instant::now();

        let lost = |session: &Session| title(session) == "Connection lost";
        play_until(&mut session, "losing the connection", lost).await;

        let waited = start.elapsed().as_secs_f64();
        assert!((4.5..8.0).contains(&waited), "{waited}");
    }
}
