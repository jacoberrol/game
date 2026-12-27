//! The connection to the server, on its own thread.
//!
//! It connects, checks everything the server sends, and connects again when that fails. The
//! window gets [`Event`]s from a queue and never waits for the network.

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use game_core::address::is_this_computer;
use game_core::block::Facing;
use game_core::building::{self, BlockRules};
use game_core::catalog::ItemNumbers;
use game_core::chunk::Chunk;
use game_core::clock::Clock;
use game_core::herds::{self, Walk};
use game_core::inventory::Inventory;
use game_core::movement;
use game_core::name;
use game_core::plots;
use game_core::position::{BlockPos, PlotPos};
use game_core::{CHUNK_SIZE, WORLD_HEIGHT};
use game_draw::{Column, in_world};
use game_proto::{
    BlockPosition, ChangedBlock, ChunkColumn, ClientMessage, Estate, Hello, MAX_CHANGED_BLOCKS,
    MAX_ESTATES, MAX_SERVER_MESSAGE_SIZE, PROTOCOL_VERSION, PlotPosition, Positions, Refusal,
    Refused, ServerMessage, StorageClosed, StorageContents, Vector, Welcome, client_message,
    server_message,
};
use glam::{IVec2, Vec3};
use prost::Message as _;
use tokio::net::TcpStream;
use tokio::sync::mpsc::{
    Receiver, Sender, UnboundedReceiver, UnboundedSender, channel, unbounded_channel,
};
use tokio::time::{sleep, timeout, timeout_at};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::http::Uri;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async_with_config};

use crate::game::server_clock::ServerClock;
use crate::game::world::World;
use crate::login::Login;

/// Time to connect and get the welcome.
const JOIN_LIMIT: Duration = Duration::from_secs(10);
/// The connection counts as lost after this long without a position update.
const SILENCE_LIMIT: Duration = Duration::from_secs(5);
/// Waits before connecting again. The last one repeats.
const RETRY_DELAYS: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(5),
];

/// Events that wait for the window. When it is full, the network waits. A server sends far
/// less than this between two frames, except for land.
pub const EVENT_QUEUE: usize = 256;
/// Most bytes that wait to be sent. Bounds the automatic replies to a server that sends pings
/// and never reads. Inputs need much less.
const MAX_WRITE_BUFFER_SIZE: usize = 1024 * 1024;
/// Most players that a server can list. The game is made for about 20.
const MAX_PLAYERS: usize = 256;
/// Most columns that a server can drop at once. More than a client ever has.
const MAX_DROPPED_COLUMNS: usize = 1024;
/// Most animals that a server can send at once.
const MAX_ANIMALS: usize = 4096;
/// Longest description of a problem to keep, in characters. It can quote the server.
const MAX_DETAILS_LENGTH: usize = 300;

/// Longest player name to show, in characters. The server allows no more.
const MAX_NAME_LENGTH: usize = 24;
/// Farthest from 0 that a position can be, in blocks. More than the size of the world.
const MAX_POSITION: f64 = 10_000.0;
/// Fastest possible movement, in blocks per second. More than the movement settings allow.
const MAX_SPEED: f64 = 1_000.0;

/// What happened, in order.
pub enum Event {
    /// A new game starts. Everything from an earlier connection is outdated.
    Joined(Box<Joined>),
    /// The name of every player by ID.
    PlayerList(HashMap<u32, String>),
    Positions(Update),
    Column(Column, Vec<Chunk>),
    DropColumns(Vec<Column>),
    /// The new number of each block that changed.
    ChangedBlocks(Vec<(BlockPos, u16)>),
    /// These are new or do something else now.
    Animals(Vec<Animal>),
    /// Everything that the player carries now.
    Inventory(Inventory),
    /// Everything in a storage that the player opened. The limit is not known here.
    StorageContents(BlockPos, Inventory),
    /// The player can no longer use this storage.
    StorageClosed(BlockPos),
    /// The server did not do what the input with this number asked for.
    Refused(u64, Refusal),
    /// Everything that belongs now to each of these players, by name.
    Estates(Vec<(String, plots::Estate)>),
    Disconnected {
        problem: Problem,
        /// How long until the next attempt, or `None` if there is none.
        retry_in: Option<Duration>,
    },
}

pub struct Joined {
    /// The player's own ID.
    pub id: u32,
    pub world: World,
    pub rules: BlockRules,
    pub inventory: Inventory,
    pub herds: herds::Settings,
    /// Tells this world apart from any other at the same address.
    pub identity: u64,
    /// Where new players start: the block with their feet.
    pub start: BlockPos,
    pub spawn: movement::Player,
    /// Where the player looked when leaving.
    pub look: Look,
    pub clock: ServerClock,
    /// Where to send the inputs of this connection.
    pub outbound: UnboundedSender<client_message::Message>,
}

/// A direction in radians, as in an input.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    pub yaw: f64,
    pub pitch: f64,
}

/// Where everyone is.
#[derive(Debug, Clone)]
pub struct Update {
    pub received: Instant,
    /// The last input that the server handled.
    pub last_input: u64,
    /// The player's own state after that input.
    pub body: movement::Player,
    pub others: Vec<OtherPlayer>,
    /// Only in some updates.
    pub clock: Option<ServerClock>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OtherPlayer {
    pub id: u32,
    /// The middle of the feet.
    pub position: Vec3,
    /// Radians, growing to the right.
    pub yaw: f32,
}

/// An animal of a herd. All of its way is in one plot.
#[derive(Debug, Clone, PartialEq)]
pub struct Animal {
    pub id: u32,
    /// When its wool is back, unless it has it.
    pub regrown: Option<Instant>,
    pub walk: Walk,
    /// When it left the first place, which can be long ago.
    pub started: Instant,
    pub received: Instant,
}

/// Why there is no connection. Each holds the details.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// Nothing that speaks our protocol answers at the address.
    NoServer(String),
    Lost(String),
    /// The server does not let this client in, so trying again is pointless.
    Refused(String),
}

impl Problem {
    /// The same problem with details that are short enough to show, on one line.
    fn shortened(self) -> Self {
        let shorten = |details: String| {
            let mut short: String = details.chars().take(MAX_DETAILS_LENGTH).collect();
            if short.len() < details.len() {
                short.push_str("...");
            }
            short.split_whitespace().collect::<Vec<_>>().join(" ")
        };
        match self {
            Self::NoServer(details) => Self::NoServer(shorten(details)),
            Self::Lost(details) => Self::Lost(shorten(details)),
            Self::Refused(details) => Self::Refused(shorten(details)),
        }
    }
}

/// Longest token to accept, in characters.
const MAX_TOKEN_LENGTH: usize = 200;

/// Starts connecting. All of it stops as soon as the returned queue is dropped.
pub fn start(url: String, name: String, login: Login) -> std::io::Result<Receiver<Event>> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let (events, queue) = channel(EVENT_QUEUE);
    std::thread::Builder::new()
        .name("network".to_owned())
        .spawn(move || {
            runtime.block_on(async {
                tokio::select! {
                    _ = run(&url, &name, login, &events) => {}
                    // Also while it waits for a server.
                    () = events.closed() => {}
                }
            });
        })?;
    Ok(queue)
}

/// The window no longer takes events.
struct Gone;

async fn report(events: &Sender<Event>, event: Event) -> Result<(), Gone> {
    events.send(event).await.map_err(|_| Gone)
}

/// Stays connected until the server refuses the client.
async fn run(url: &str, name: &str, mut login: Login, events: &Sender<Event>) -> Result<(), Gone> {
    let mut failures = 0;
    loop {
        let problem = match timeout(JOIN_LIMIT, join(url, name, &mut login)).await {
            Ok(Ok((connection, joined, items, outbound))) => {
                failures = 0;
                report(events, Event::Joined(joined)).await?;
                play(connection, &items, outbound, events).await?
            }
            Ok(Err(problem)) => problem,
            Err(_) => Problem::NoServer(format!("no welcome within {JOIN_LIMIT:?}")),
        };
        let retry_in = match problem {
            Problem::Refused(_) => None,
            _ => Some(RETRY_DELAYS[failures.min(RETRY_DELAYS.len() - 1)]),
        };
        let problem = problem.shortened();
        report(events, Event::Disconnected { problem, retry_in }).await?;
        let Some(delay) = retry_in else {
            return Ok(());
        };
        failures += 1;
        sleep(delay).await;
    }
}

pub type Connection = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// What the window wants to send.
type Outbound = UnboundedReceiver<client_message::Message>;

/// Connects and checks the welcome.
async fn join(
    url: &str,
    name: &str,
    login: &mut Login,
) -> Result<(Connection, Box<Joined>, Items, Outbound), Problem> {
    let (connection, mut welcome) = connect(url, name, login).await?;
    if let Login::Code { store, .. } = login {
        let token = std::mem::take(&mut welcome.token);
        let is_token = token.len() <= MAX_TOKEN_LENGTH
            && token.bytes().all(|byte| byte.is_ascii_alphanumeric());
        if token.is_empty() || !is_token {
            return Err(bad_data("a login"));
        }
        if let Err(error) = store.write(name, &token) {
            eprintln!("cannot keep your login, so ask for another invite code: {error}");
        }
        *login = Login::Token(token);
    }
    let (outbound, queue) = unbounded_channel();
    let (joined, items) = read_welcome(welcome, outbound).map_err(bad_data)?;
    Ok((connection, Box::new(joined), items, queue))
}

/// Connects, says hello and waits for the welcome.
pub async fn connect(
    url: &str,
    name: &str,
    login: &Login,
) -> Result<(Connection, Welcome), Problem> {
    let (invite_code, token) = match login {
        Login::None => ("", ""),
        Login::Token(token) => ("", token.as_str()),
        Login::Code { code, .. } => (code.as_str(), ""),
    };
    let uri: Uri = url.parse().unwrap_or_default();
    let is_safe = uri.scheme_str() == Some("wss") || uri.host().is_some_and(is_this_computer);
    if !matches!(login, Login::None) && !is_safe {
        return Err(Problem::Refused(
            "others could read your login on the way. Use wss:// instead of ws://".to_owned(),
        ));
    }
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_SERVER_MESSAGE_SIZE))
        .max_frame_size(Some(MAX_SERVER_MESSAGE_SIZE))
        .max_write_buffer_size(MAX_WRITE_BUFFER_SIZE);
    let disable_nagle = true;
    // Another program can use the port. On a Mac, AirPlay answers on 7000 with status 403.
    let (mut connection, _) = connect_async_with_config(url, Some(config), disable_nagle)
        .await
        .map_err(|error| Problem::NoServer(error.to_string()))?;
    let hello = client_message::Message::Hello(Hello {
        protocol_version: PROTOCOL_VERSION,
        name: name.to_owned(),
        invite_code: invite_code.to_owned(),
        token: token.to_owned(),
    });
    // If this fails, reading tells why.
    let _ = send(&mut connection, hello).await;
    let server_message::Message::Welcome(welcome) = next_message(&mut connection).await? else {
        return Err(bad_data("the first message is not a welcome"));
    };
    Ok((connection, welcome))
}

/// Passes on messages and events until the connection fails, and returns why.
async fn play(
    mut connection: Connection,
    items: &Items,
    mut outbound: Outbound,
    events: &Sender<Event>,
) -> Result<Problem, Gone> {
    let mut last_sent = 0;
    let mut last_update = Instant::now();
    loop {
        let deadline = (last_update + SILENCE_LIMIT).into();
        let silent = || Problem::Lost(format!("nothing from the server for {SILENCE_LIMIT:?}"));
        tokio::select! {
            message = timeout_at(deadline, next_message(&mut connection)) => {
                let event = match message {
                    Ok(Ok(message)) => read_message(message, items, last_sent),
                    Ok(Err(problem)) => return Ok(problem),
                    Err(_) => return Ok(silent()),
                };
                let event = match event {
                    Ok(event) => event,
                    Err(reason) => return Ok(bad_data(reason)),
                };
                if let Event::Positions(update) = &event {
                    last_update = update.received;
                }
                // Also checked here, because other messages can arrive without a pause, and
                // the queue can be full.
                let deadline = last_update + SILENCE_LIMIT;
                if Instant::now() > deadline {
                    return Ok(silent());
                }
                match timeout_at(deadline.into(), report(events, event)).await {
                    Ok(reported) => reported?,
                    Err(_) => return Ok(silent()),
                }
            }
            message = outbound.recv() => {
                let message = message.ok_or(Gone)?;
                if let client_message::Message::Input(input) = &message {
                    last_sent = input.number;
                }
                match timeout_at(deadline, send(&mut connection, message)).await {
                    // If sending fails, reading tells why.
                    Ok(_) => {}
                    Err(_) => return Ok(silent()),
                }
            }
        }
    }
}

pub async fn send(
    connection: &mut Connection,
    message: client_message::Message,
) -> Result<(), tokio_tungstenite::tungstenite::Error> {
    let message = ClientMessage {
        message: Some(message),
    };
    let bytes = message.encode_to_vec();
    connection.send(Message::Binary(bytes.into())).await
}

pub async fn next_message(connection: &mut Connection) -> Result<server_message::Message, Problem> {
    while let Some(frame) = connection.next().await {
        match frame.map_err(|error| Problem::Lost(error.to_string()))? {
            Message::Binary(bytes) => {
                let message = ServerMessage::decode(bytes).map_err(bad_data)?.message;
                return message.ok_or_else(|| bad_data("empty or unknown message"));
            }
            Message::Text(_) => return Err(bad_data("text instead of a binary message")),
            Message::Close(Some(close)) if close.code == CloseCode::Policy => {
                return Err(Problem::Refused(close.reason.to_string()));
            }
            Message::Close(Some(close)) => {
                let code = u16::from(close.code);
                return Err(Problem::Lost(format!(
                    "the server closed the connection: {code} {}",
                    close.reason
                )));
            }
            Message::Close(None) => break,
            // The library answers these while reading on.
            Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {}
        }
    }
    Err(Problem::Lost("the server closed the connection".to_owned()))
}

fn bad_data(reason: impl ToString) -> Problem {
    Problem::Lost(format!(
        "the server sent something this game does not understand: {}",
        reason.to_string()
    ))
}

/// What it takes to read an inventory.
struct Items {
    numbers: ItemNumbers,
    carry_limit: u32,
}

impl Items {
    fn read(&self, inventory: game_proto::Inventory) -> Result<Inventory, &'static str> {
        let items = (inventory.items.into_iter())
            .map(|(number, count)| {
                let id = u16::try_from(number).ok().and_then(|n| self.numbers.id(n));
                Ok((id.ok_or("an item number")?.to_owned(), count))
            })
            .collect::<Result<Vec<_>, &str>>()?;
        Inventory::with_items(self.carry_limit, items).ok_or("too many items")
    }
}

fn read_welcome(
    welcome: Welcome,
    outbound: UnboundedSender<client_message::Message>,
) -> Result<(Joined, Items), String> {
    let files = welcome.item_files();
    let numbers = (welcome.item_numbers.iter())
        .map(|(number, id)| {
            let number = u16::try_from(*number).map_err(|_| "a block number")?;
            Ok((number, id.clone()))
        })
        .collect::<Result<BTreeMap<_, _>, &str>>()?;
    let world =
        World::parse(&files, &welcome.movement, numbers).map_err(|error| error.to_string())?;
    let building =
        building::Settings::parse(&welcome.building).map_err(|error| error.to_string())?;
    let items = Items {
        numbers: world.numbers.clone(),
        carry_limit: building.carry_limit(),
    };
    let clock = read_clock(welcome.clock.ok_or("a missing clock")?)?;
    if !welcome.yaw.is_finite() || !welcome.pitch.is_finite() {
        return Err("a look direction".to_owned());
    }
    let joined = Joined {
        id: welcome.player_id,
        herds: herds::Settings::parse(&welcome.herds, &world.catalog)?,
        identity: welcome.world,
        start: read_block(welcome.start)?,
        rules: BlockRules::new(building, &world.catalog, &world.numbers),
        inventory: items.read(welcome.inventory.unwrap_or_default())?,
        world,
        spawn: movement::Player {
            position: vector(welcome.spawn, MAX_POSITION)?,
            velocity: [0.0; 3],
            on_ground: true,
        },
        look: Look {
            yaw: welcome.yaw,
            pitch: welcome.pitch,
        },
        clock,
        outbound,
    };
    Ok((joined, items))
}

/// Checks a message that came after the welcome. `last_sent` is the number of the last input
/// that was sent.
fn read_message(
    message: server_message::Message,
    items: &Items,
    last_sent: u64,
) -> Result<Event, String> {
    use server_message::Message;
    match message {
        Message::PlayerList(list) => {
            check_count(list.players.len(), MAX_PLAYERS, "players")?;
            let names = list.players.into_iter().map(|player| {
                let name = player.name.chars().filter(|c| !c.is_control());
                (player.id, name.take(MAX_NAME_LENGTH).collect())
            });
            Ok(Event::PlayerList(names.collect()))
        }
        Message::Positions(positions) => read_positions(positions, last_sent),
        Message::ChunkColumn(column) => read_column(&column),
        Message::DropColumns(dropped) => {
            check_count(dropped.columns.len(), MAX_DROPPED_COLUMNS, "columns")?;
            let columns = dropped.columns.iter();
            Ok(Event::DropColumns(
                columns
                    .map(|column| IVec2::new(column.x, column.z))
                    .collect(),
            ))
        }
        Message::ChangedBlocks(changed) => {
            check_count(changed.blocks.len(), MAX_CHANGED_BLOCKS, "changed blocks")?;
            let blocks = changed.blocks.iter().map(read_changed_block);
            Ok(Event::ChangedBlocks(blocks.collect::<Result<_, _>>()?))
        }
        Message::Animals(message) => {
            check_count(message.animals.len(), MAX_ANIMALS, "animals")?;
            let animals = message.animals.into_iter().map(read_animal);
            Ok(Event::Animals(animals.collect::<Result<_, _>>()?))
        }
        Message::Inventory(inventory) => Ok(Event::Inventory(items.read(inventory)?)),
        Message::StorageContents(StorageContents { position, contents }) => {
            let pos = read_block(position)?;
            let contents = items.read(contents.ok_or("a storage without contents")?)?;
            Ok(Event::StorageContents(pos, contents))
        }
        Message::StorageClosed(StorageClosed { position }) => {
            Ok(Event::StorageClosed(read_block(position)?))
        }
        Message::Refused(Refused { input, reason }) => {
            check_input(input, last_sent)?;
            let reason = Refusal::try_from(reason).map_err(|_| "a reason")?;
            Ok(Event::Refused(input, reason))
        }
        Message::Estates(message) => {
            check_count(message.estates.len(), MAX_ESTATES, "estates")?;
            let estates = message.estates.into_iter().map(read_estate);
            Ok(Event::Estates(estates.collect::<Result<_, _>>()?))
        }
        Message::Welcome(_) => Err("a second welcome".to_owned()),
        Message::Pong(_) => Err("a pong without a ping".to_owned()),
    }
}

fn check_count(count: usize, limit: usize, what: &str) -> Result<(), String> {
    if count > limit {
        return Err(format!("{count} {what}, but the limit is {limit}"));
    }
    Ok(())
}

fn check_input(number: u64, last_sent: u64) -> Result<(), &'static str> {
    if number > last_sent {
        return Err("an input that was never sent");
    }
    Ok(())
}

fn read_positions(positions: Positions, last_sent: u64) -> Result<Event, String> {
    check_input(positions.last_input, last_sent)?;
    check_count(positions.others.len(), MAX_PLAYERS, "players")?;
    let others = (positions.others.iter())
        .map(|other| {
            let position = Vec3::new(other.x, other.y, other.z);
            if !position.is_finite()
                || position.abs().max_element() > MAX_POSITION as f32
                || !other.yaw.is_finite()
            {
                return Err("a position out of range");
            }
            Ok(OtherPlayer {
                id: other.id,
                position,
                yaw: other.yaw,
            })
        })
        .collect::<Result<_, _>>()?;
    Ok(Event::Positions(Update {
        received: Instant::now(),
        last_input: positions.last_input,
        body: movement::Player {
            position: vector(positions.position, MAX_POSITION)?,
            velocity: vector(positions.velocity, MAX_SPEED)?,
            on_ground: positions.on_ground,
        },
        others,
        clock: positions.clock.map(read_clock).transpose()?,
    }))
}

fn read_clock(clock: game_proto::Clock) -> Result<ServerClock, &'static str> {
    let clock = Clock {
        season: clock.season,
        time: clock.time,
        year_length: clock.year_length,
        day_length: clock.day_length,
        latitude: clock.latitude,
    };
    Ok(ServerClock {
        clock: clock.check()?,
        received: Instant::now(),
    })
}

fn read_changed_block(changed: &ChangedBlock) -> Result<(BlockPos, u16), &'static str> {
    let block = u16::try_from(changed.block).map_err(|_| "a block number")?;
    Ok((read_block(changed.position)?, block))
}

fn read_block(position: Option<BlockPosition>) -> Result<BlockPos, &'static str> {
    let BlockPosition { x, y, z } = position.ok_or("a missing block position")?;
    BlockPos::new(x, y, z).ok_or("a block outside the world")
}

fn read_animal(animal: game_proto::Animal) -> Result<Animal, &'static str> {
    let places = animal
        .places
        .into_iter()
        .map(|place| read_block(Some(place)));
    let facing = usize::try_from(animal.facing).ok();
    let facing = facing.and_then(|facing| Facing::ALL.get(facing));
    let walk = Walk::new(
        places.collect::<Result<_, _>>()?,
        *facing.ok_or("the facing of an animal")?,
    );
    let walk = walk.ok_or("the way of an animal")?;
    if (walk.places().iter()).any(|place| place.plot() != walk.end().plot()) {
        return Err("an animal that leaves its plot");
    }
    let received = Instant::now();
    let elapsed = Duration::from_millis(animal.elapsed.into());
    Ok(Animal {
        id: animal.id,
        regrown: (animal.regrows > 0)
            .then(|| received + Duration::from_millis(animal.regrows.into())),
        walk,
        started: received.checked_sub(elapsed).unwrap_or(received),
        received,
    })
}

fn read_estate(estate: Estate) -> Result<(String, plots::Estate), String> {
    for name in estate.allowed.iter().chain([&estate.owner]) {
        name::check(name)?;
    }
    let plot = |PlotPosition { x, z }| PlotPos::new(x, z).ok_or("a plot outside the world");
    let read = plots::Estate {
        plots: (estate.plots.into_iter().map(plot)).collect::<Result<_, _>>()?,
        allowed: estate.allowed.into_iter().collect(),
    };
    Ok((estate.owner, read))
}

fn read_column(message: &ChunkColumn) -> Result<Event, String> {
    let column = IVec2::new(message.x, message.z);
    if !in_world(column) || message.chunks.len() != (WORLD_HEIGHT / CHUNK_SIZE) as usize {
        return Err("land outside the world".to_owned());
    }
    let chunks = (message.chunks.iter())
        .map(|chunk| Chunk::decode(chunk))
        .collect::<Result<_, _>>()
        .map_err(|error| error.to_string())?;
    Ok(Event::Column(column, chunks))
}

/// The numbers of a vector, if they are all there and no larger than `limit`.
fn vector(vector: Option<Vector>, limit: f64) -> Result<[f64; 3], &'static str> {
    let Vector { x, y, z } = vector.ok_or("a missing position")?;
    let numbers = [x, y, z];
    // Not true for NaN.
    if numbers.iter().all(|number| number.abs() <= limit) {
        Ok(numbers)
    } else {
        Err("a position out of range")
    }
}

#[cfg(test)]
mod tests {
    use game_proto::{ColumnPosition, DropColumns, ListedPlayer, Pong};
    use server_message::Message;

    use super::*;
    use crate::address::check_url;
    use crate::game::world::tests::{BUILDING, HERDS, MOVEMENT, item_files};

    const ORIGIN: Option<Vector> = Some(Vector {
        x: 1.0,
        y: 2.0,
        z: 3.0,
    });

    fn welcome() -> Welcome {
        Welcome {
            player_id: 1,
            spawn: ORIGIN,
            items: item_files(),
            movement: MOVEMENT.to_owned(),
            herds: HERDS.to_owned(),
            start: Some(BlockPosition { x: 1, y: 2, z: 3 }),
            world: 7,
            item_numbers: [(1, "something new".to_owned())].into(),
            clock: Some(clock()),
            building: BUILDING.to_owned(),
            inventory: Some(inventory([(1, 5)])),
            yaw: 1.0,
            pitch: 0.5,
            token: String::new(),
        }
    }

    fn inventory<const N: usize>(items: [(u32, u32); N]) -> game_proto::Inventory {
        game_proto::Inventory {
            items: items.into(),
        }
    }

    /// Reads a message after the fifth input.
    fn read_later(message: Message) -> Result<Event, String> {
        let (_, items) = read_welcome(welcome(), unbounded_channel().0)?;
        read_message(message, &items, 5)
    }

    fn clock() -> game_proto::Clock {
        game_proto::Clock {
            season: 0.2,
            time: 0.4,
            year_length: 600.0,
            day_length: 10.0,
            latitude: 54.0,
        }
    }

    fn positions() -> Positions {
        Positions {
            last_input: 5,
            position: ORIGIN,
            velocity: ORIGIN,
            ..Default::default()
        }
    }

    fn column() -> ChunkColumn {
        ChunkColumn {
            x: 0,
            z: 63,
            chunks: vec![Chunk::default().encode(); 4],
        }
    }

    #[test]
    fn bad_welcomes_are_errors() {
        let read = |welcome| read_welcome(welcome, unbounded_channel().0);
        assert!(read(welcome()).is_ok());

        let invalid = |change: fn(&mut Welcome)| {
            let mut welcome = welcome();
            change(&mut welcome);
            assert!(read(welcome).is_err());
        };
        invalid(|welcome| *welcome = Welcome::default());
        invalid(|welcome| welcome.spawn = None);
        invalid(|welcome| welcome.spawn.as_mut().unwrap().y = f64::NAN);
        invalid(|welcome| welcome.items[0].text = "raw = true".to_owned());
        invalid(|welcome| welcome.movement = String::new());
        invalid(|welcome| welcome.clock = None);
        invalid(|welcome| welcome.clock.as_mut().unwrap().time = f64::NAN);
        invalid(|welcome| welcome.clock.as_mut().unwrap().season = 1.5);
        invalid(|welcome| welcome.clock.as_mut().unwrap().day_length = 0.0);
        invalid(|welcome| welcome.clock.as_mut().unwrap().year_length = f64::INFINITY);
        invalid(|welcome| welcome.clock.as_mut().unwrap().latitude = 1e300);
        invalid(|welcome| welcome.building = String::new());
        invalid(|welcome| welcome.herds = String::new());
        invalid(|welcome| welcome.start = None);
        invalid(|welcome| welcome.start.as_mut().unwrap().x = 2048);
        invalid(|welcome| welcome.yaw = f64::NAN);
        invalid(|welcome| welcome.pitch = f64::INFINITY);
        invalid(|welcome| welcome.inventory = Some(inventory([(2, 1)])));
        invalid(|welcome| drop(welcome.item_numbers.insert(70_000, "large".to_owned())));
        invalid(|welcome| drop(welcome.item_numbers.insert(3, "after a gap".to_owned())));
    }

    #[test]
    fn bad_messages_are_errors() {
        let read = read_later;
        assert!(read(Message::Positions(positions())).is_ok());
        assert!(read(Message::ChunkColumn(column())).is_ok());
        // Columns that the client does not have are nothing to worry about.
        let columns = vec![ColumnPosition { x: -1, z: i32::MAX }];
        assert!(read(Message::DropColumns(DropColumns { columns })).is_ok());

        assert!(read(Message::Welcome(welcome())).is_err());
        assert!(read(Message::Pong(Pong { id: 0 })).is_err());
        let invalid = |change: fn(&mut Positions)| {
            let mut positions = positions();
            change(&mut positions);
            assert!(read(Message::Positions(positions)).is_err());
        };
        invalid(|positions| positions.last_input = 6);
        invalid(|positions| {
            positions.clock = Some(game_proto::Clock {
                time: f64::NAN,
                ..clock()
            });
        });
        invalid(|positions| positions.position = None);
        invalid(|positions| positions.velocity = None);
        invalid(|positions| positions.position.as_mut().unwrap().x = f64::INFINITY);
        invalid(|positions| positions.velocity.as_mut().unwrap().y = 1e300);
        invalid(|positions| {
            positions.others.push(game_proto::OtherPlayer {
                yaw: f32::NAN,
                ..Default::default()
            });
        });
        let animal = || {
            let place = |x| BlockPosition { x, y: 2, z: 3 };
            game_proto::Animal {
                places: vec![place(30), place(31)],
                facing: 1,
                elapsed: u32::MAX,
                ..Default::default()
            }
        };
        let read_one = |animal| {
            let animals = vec![animal];
            read(Message::Animals(game_proto::Animals { animals }))
        };
        assert!(read_one(animal()).is_ok());
        let invalid = |change: fn(&mut game_proto::Animal)| {
            let mut animal = animal();
            change(&mut animal);
            assert!(read_one(animal).is_err());
        };
        invalid(|animal| animal.places.clear());
        invalid(|animal| animal.places[0].x = 29);
        invalid(|animal| animal.places[0].y = 4);
        invalid(|animal| animal.places[1].y = 128);
        invalid(|animal| animal.facing = 4);
        invalid(|animal| animal.places = vec![animal.places[0]; 100_000]);
        // Into another plot.
        invalid(|animal| animal.places.iter_mut().for_each(|place| place.x += 1));
        let animals = vec![animal(); MAX_ANIMALS + 1];
        assert!(read(Message::Animals(game_proto::Animals { animals })).is_err());

        let invalid = |change: fn(&mut ChunkColumn)| {
            let mut column = column();
            change(&mut column);
            assert!(read(Message::ChunkColumn(column)).is_err());
        };
        invalid(|column| column.x = -1);
        invalid(|column| column.z = 64);
        invalid(|column| drop(column.chunks.pop()));
        invalid(|column| column.chunks[1].truncate(3));
    }

    #[test]
    fn bad_changes_and_inventories_are_errors() {
        let changed = |x, block, count| {
            let position = Some(game_proto::BlockPosition { x, y: 2, z: 3 });
            let block = ChangedBlock { position, block };
            read_later(Message::ChangedBlocks(game_proto::ChangedBlocks {
                blocks: vec![block; count],
            }))
        };
        let Ok(Event::ChangedBlocks(blocks)) = changed(1, 7, MAX_CHANGED_BLOCKS) else {
            panic!("the changes are valid");
        };
        assert_eq!(blocks[0], (BlockPos::new(1, 2, 3).unwrap(), 7));
        assert!(changed(1, 7, MAX_CHANGED_BLOCKS + 1).is_err());
        assert!(changed(-1, 7, 1).is_err());
        assert!(changed(1, 70_000, 1).is_err());
        let nowhere = ChangedBlock::default();
        let nowhere = game_proto::ChangedBlocks {
            blocks: vec![nowhere],
        };
        assert!(read_later(Message::ChangedBlocks(nowhere)).is_err());

        // More than the carry limit is fine.
        let carried = read_later(Message::Inventory(inventory([(1, 5000)])));
        let Ok(Event::Inventory(carried)) = carried else {
            panic!("the inventory is valid");
        };
        assert_eq!(carried.count("something new"), 5000);
        for number in [0, 2, 70_000] {
            assert!(read_later(Message::Inventory(inventory([(number, 1)]))).is_err());
        }
    }

    #[test]
    fn bad_storages_are_errors() {
        let read = |x, contents| {
            let position = Some(BlockPosition { x, y: 2, z: 3 });
            read_later(Message::StorageContents(StorageContents {
                position,
                contents,
            }))
        };
        // A storage can hold more than a player.
        let Ok(Event::StorageContents(pos, contents)) = read(1, Some(inventory([(1, 9000)])))
        else {
            panic!("the contents are valid");
        };
        assert_eq!(pos, BlockPos::new(1, 2, 3).unwrap());
        assert_eq!(contents.count("something new"), 9000);
        assert!(read(-1, Some(inventory([]))).is_err());
        assert!(read(1, None).is_err());
        assert!(read(1, Some(inventory([(2, 1)]))).is_err());
        let nowhere = StorageContents {
            position: None,
            contents: Some(inventory([])),
        };
        assert!(read_later(Message::StorageContents(nowhere)).is_err());

        let closed = |position| read_later(Message::StorageClosed(StorageClosed { position }));
        let position = |y| Some(BlockPosition { x: 1, y, z: 3 });
        assert!(matches!(closed(position(2)), Ok(Event::StorageClosed(at)) if at == pos));
        assert!(closed(position(-2)).is_err());
        assert!(closed(None).is_err());
    }

    #[test]
    fn refusals_need_an_input_that_was_sent_and_a_known_reason() {
        let read = |input, reason| read_later(Message::Refused(Refused { input, reason }));
        let reason = Refusal::DoorwayNotClear;
        let refused = read(5, reason.into());
        assert!(matches!(refused, Ok(Event::Refused(5, why)) if why == reason));
        assert!(read(6, reason.into()).is_err());
        assert!(read(5, 1000).is_err());
    }

    #[test]
    fn bad_estates_are_errors() {
        let read = |owner: &str, x, allowed: &str, count| {
            let estate = Estate {
                owner: owner.to_owned(),
                plots: vec![PlotPosition { x, z: 63 }],
                allowed: vec![allowed.to_owned()],
            };
            let estates = vec![estate; count];
            read_later(Message::Estates(game_proto::Estates { estates }))
        };
        let Ok(Event::Estates(estates)) = read("Ann", 0, "Ben", MAX_ESTATES) else {
            panic!("the estates are valid");
        };
        let ann = plots::Estate {
            plots: vec![PlotPos::new(0, 63).unwrap()],
            allowed: ["Ben".to_owned()].into(),
        };
        assert_eq!(estates[0], ("Ann".to_owned(), ann));
        assert!(read("Ann", 0, "Ben", MAX_ESTATES + 1).is_err());
        assert!(read("Ann", 64, "Ben", 1).is_err());
        assert!(read("Ann", -1, "Ben", 1).is_err());
        assert!(read("", 0, "Ben", 1).is_err());
        assert!(read("Ann", 0, &"x".repeat(25), 1).is_err());
    }

    #[test]
    fn too_many_players_or_columns_are_errors() {
        let read = read_later;
        let everyone = |count| {
            Message::Positions(Positions {
                others: vec![Default::default(); count],
                ..positions()
            })
        };
        let list = |count| {
            Message::PlayerList(game_proto::PlayerList {
                players: vec![ListedPlayer::default(); count],
            })
        };
        let dropped = |count| {
            Message::DropColumns(DropColumns {
                columns: vec![ColumnPosition::default(); count],
            })
        };
        assert!(read(everyone(MAX_PLAYERS)).is_ok());
        assert!(read(list(MAX_PLAYERS)).is_ok());
        assert!(read(dropped(MAX_DROPPED_COLUMNS)).is_ok());

        assert!(read(everyone(MAX_PLAYERS + 1)).is_err());
        assert!(read(list(MAX_PLAYERS + 1)).is_err());
        assert!(read(dropped(MAX_DROPPED_COLUMNS + 1)).is_err());
    }

    #[test]
    fn names_are_made_short_and_printable() {
        let players = vec![ListedPlayer {
            id: 7,
            name: format!("two\nlines{}", "!".repeat(1000)),
        }];
        let list = Message::PlayerList(game_proto::PlayerList { players });

        let Ok(Event::PlayerList(names)) = read_later(list) else {
            panic!("the list is valid");
        };
        assert_eq!(names[&7], format!("twolines{}", "!".repeat(16)));
    }

    #[tokio::test]
    async fn only_encrypted_connections_leave_the_network_and_only_they_carry_logins() {
        // Nothing listens there, so no secret would arrive.
        for (host, is_allowed, takes_login) in [
            ("localhost", true, true),
            ("127.0.0.1", true, true),
            ("[::1]", true, true),
            ("192.168.1.5", true, false),
            ("10.0.0.5", true, false),
            ("[fd00::5]", true, false),
            ("192.0.2.1", false, false),
            ("example.com", false, false),
            ("localhost.example.com", false, false),
            ("127.0.0.1.example.com", false, false),
        ] {
            let url = format!("ws://{host}:1/play");
            assert_eq!(check_url(&url).is_ok(), is_allowed, "{url}");
            assert!(check_url(&format!("wss://{host}:1/play")).is_ok());
            if takes_login {
                continue;
            }
            let login = Login::Token("SECRET".to_owned());
            let refused = connect(&url, "Ann", &login).await.err().unwrap();
            let Problem::Refused(reason) = refused else {
                panic!("{url}: {refused:?}");
            };
            assert!(reason.contains("Use wss://"), "{reason}");
        }
    }
}
