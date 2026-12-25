//! The game server. This file is the network side; one thread in [`simulation`] owns the game.

mod clock;
mod pace;
#[doc(hidden)]
pub mod saving;
mod simulation;
#[cfg(test)]
#[path = "../tests/common/stock.rs"]
mod stock;
mod world;

use std::fmt::Display;
use std::io::Write;
use std::pin::pin;
use std::sync::mpsc::Sender;
use std::time::Duration;

use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use game_core::catalog::{Catalog, CatalogError};
use game_proto::{
    ClientMessage, Hello, MAX_CLIENT_MESSAGE_SIZE, MAX_SERVER_MESSAGE_SIZE, PROTOCOL_VERSION, Pong,
    ServerMessage, client_message, server_message,
};
use prost::Message as _;
use prost::bytes::Bytes;
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, sleep, timeout, timeout_at};
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tokio_tungstenite::tungstenite::{Error, Message};
use tokio_tungstenite::{WebSocketStream, accept_hdr_async_with_config};

pub use crate::clock::ClockOptions;
pub use crate::saving::{Error as SavingError, WorldFile};
use crate::simulation::{Accepted, Join, PlayerRequest};

/// Messages waiting for one player before the server stops reading from them. Few, so that
/// positions are recent when they are sent.
const OUTBOUND_QUEUE: usize = 16;

/// Longest player name in characters.
const MAX_NAME_LENGTH: usize = 24;

/// How long a refused player has to receive the reason.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);

/// Keeps a repeating accept error from using all the CPU.
const ACCEPT_RETRY_DELAY: Duration = Duration::from_millis(100);

type Socket = WebSocketStream<TcpStream>;

/// The text of the files with all items and recipes.
#[derive(Clone, Debug)]
pub struct CatalogText {
    pub items: String,
    pub recipes: String,
}

impl Default for CatalogText {
    /// The files in `data/`, which are built in.
    fn default() -> Self {
        Self {
            items: include_str!("../../../data/items.toml").to_owned(),
            recipes: include_str!("../../../data/recipes.toml").to_owned(),
        }
    }
}

impl CatalogText {
    fn parse(&self) -> Result<Catalog, CatalogError> {
        Catalog::parse(&self.items, &self.recipes)
    }
}

pub struct Config {
    /// Where the world is saved. Without a file, it ends with the server.
    pub world: Option<WorldFile>,
    /// What a world without a file is generated from.
    pub seed: u64,
    /// The items and recipes of a world without a file.
    pub catalog: CatalogText,
    pub clock: ClockOptions,
    /// Whether this is a solo game, where the player may move to any free place at once.
    pub solo: bool,
    /// Whether the players of a solo game have every item without limit. What they carry in the
    /// world is kept for later. A shared server ignores this.
    pub everything: bool,
    /// How long a new connection has to complete the WebSocket handshake and send a valid
    /// hello.
    pub join_limit: Duration,
    /// How long sending one message may take, or land to arrive, before the player is
    /// disconnected.
    pub send_limit: Duration,
    /// Gets the time each simulation step took. Closes if the simulation stops.
    pub step_times: Option<Sender<Duration>>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            world: None,
            seed: saving::DEFAULT_SEED,
            catalog: CatalogText::default(),
            clock: ClockOptions::default(),
            solo: false,
            everything: false,
            join_limit: Duration::from_secs(10),
            send_limit: Duration::from_secs(10),
            step_times: None,
        }
    }
}

/// Serves players on `listener` until the returned future is dropped, which is like a stop, but
/// does not wait until the world is saved.
///
/// # Panics
///
/// If the simulation thread fails, because nobody can play without it.
pub async fn serve(listener: TcpListener, config: Config) -> Result<(), SavingError> {
    serve_until(listener, config, std::future::pending()).await
}

/// Serves players on `listener` until `stop`, and then saves the world. Fails if that is not
/// possible.
///
/// # Panics
///
/// If the simulation thread fails, because nobody can play without it.
pub async fn serve_until(
    listener: TcpListener,
    config: Config,
    stop: impl Future<Output = ()>,
) -> Result<(), SavingError> {
    let (joins, new_players) = std::sync::mpsc::channel();
    let (running, stopping) = std::sync::mpsc::channel();
    let (ended, mut end) = oneshot::channel();
    let (join_limit, send_limit) = (config.join_limit, config.send_limit);
    std::thread::spawn(move || {
        // Nobody waits for the result if the server was dropped.
        let _ = ended.send(simulation::run(config, new_players, &stopping));
    });
    tokio::select! {
        _ = &mut end => panic!("the simulation stopped"),
        never = accept(listener, joins, join_limit, send_limit) => never,
        () = stop => {}
    }
    // Tells the simulation to stop.
    drop::<std::sync::mpsc::Sender<()>>(running);
    end.await.expect("the simulation stops without a panic")
}

/// Writes a line to the terminal or log. Unlike `eprintln`, it does not panic if that fails, for
/// example because the disk is full, so that the game goes on.
fn log(message: impl Display) {
    let _ = writeln!(std::io::stderr(), "{message}");
}

async fn accept(
    listener: TcpListener,
    joins: Sender<Join>,
    join_limit: Duration,
    send_limit: Duration,
) -> ! {
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let joins = joins.clone();
                tokio::spawn(handle_connection(stream, joins, join_limit, send_limit));
            }
            // For example, too many open files. Players who already joined can keep playing.
            Err(error) => {
                log(format!("cannot accept a connection: {error}"));
                sleep(ACCEPT_RETRY_DELAY).await;
            }
        }
    }
}

async fn handle_connection(
    stream: TcpStream,
    joins: Sender<Join>,
    join_limit: Duration,
    send_limit: Duration,
) {
    let join_deadline = Instant::now() + join_limit;
    // Only costs delay if it fails.
    let _ = stream.set_nodelay(true);
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_CLIENT_MESSAGE_SIZE))
        .max_frame_size(Some(MAX_CLIENT_MESSAGE_SIZE))
        // Bounds the automatic replies to a player who sends pings and never reads.
        .max_write_buffer_size(2 * MAX_SERVER_MESSAGE_SIZE);
    // No keepalive: we are still measuring whether hosts cut idle connections.
    let handshake = accept_hdr_async_with_config(stream, check_path, Some(config));
    let Ok(Ok(socket)) = timeout_at(join_deadline, handshake).await else {
        return;
    };

    let (sink, mut inbound) = socket.split();
    let (outbound, queue) = mpsc::channel(OUTBOUND_QUEUE);
    let mut writing = pin!(write_messages(sink, queue, send_limit));
    let result = tokio::select! {
        biased;
        result = run_player(&mut inbound, outbound, joins, join_deadline) => result,
        // The connection failed or is too slow.
        _ = &mut writing => return,
    };
    if let Err(refusal) = result {
        // Nothing to do if this fails or takes too long: the connection is dropped anyway.
        let _ = timeout(CLOSE_TIMEOUT, async {
            // Finish sending the replies from before the refusal.
            let sink = writing.await;
            refuse(sink, inbound, refusal).await
        })
        .await;
    }
}

fn check_path(request: &Request, response: Response) -> Result<Response, ErrorResponse> {
    if request.uri().path() == "/play" {
        return Ok(response);
    }
    let mut not_found = ErrorResponse::new(None);
    *not_found.status_mut() = StatusCode::NOT_FOUND;
    Err(not_found)
}

/// Sends queued messages until the queue closes, the connection fails, or one message takes
/// longer than `send_limit`.
async fn write_messages(
    mut sink: SplitSink<Socket, Message>,
    mut queue: mpsc::Receiver<Message>,
    send_limit: Duration,
) -> SplitSink<Socket, Message> {
    while let Some(message) = queue.recv().await {
        let sending = sink.send(message);
        if !matches!(timeout(send_limit, sending).await, Ok(Ok(()))) {
            break;
        }
    }
    sink
}

/// Tells the player why the server is closing the connection.
async fn refuse(
    mut sink: SplitSink<Socket, Message>,
    inbound: SplitStream<Socket>,
    reason: CloseFrame,
) -> Result<(), Error> {
    sink.send(Message::Close(Some(reason))).await?;
    let Ok(mut socket) = sink.reunite(inbound) else {
        unreachable!("both halves come from the same socket");
    };
    // Closing with unread data resets the connection, and the player could lose the reason.
    let stream = socket.get_mut();
    stream.shutdown().await?;
    tokio::io::copy(stream, &mut tokio::io::sink()).await?;
    Ok(())
}

/// Handles one player's messages until the player leaves, or returns why to refuse them.
async fn run_player(
    inbound: &mut SplitStream<Socket>,
    outbound: mpsc::Sender<Message>,
    joins: Sender<Join>,
    join_deadline: Instant,
) -> Result<(), CloseFrame> {
    use client_message::Message;

    let Ok(first) = timeout_at(join_deadline, next_message(inbound)).await else {
        return Err(broken_rule("no hello in time"));
    };
    let Some(first) = first? else {
        return Ok(());
    };
    let Received::Message(ClientMessage {
        message: Some(Message::Hello(hello)),
    }) = first
    else {
        return Err(broken_rule("the first message must be hello"));
    };
    let name = check_hello(&hello)?;

    let (accepted, accept) = oneshot::channel();
    let join = Join {
        name,
        outbound: outbound.clone(),
        accepted,
    };
    if joins.send(join).is_err() {
        return Ok(());
    }
    // The simulation queues the welcome before it accepts, so no pong can come first.
    // Dropping `requests` tells it that the player left.
    let Ok(Accepted { requests, replaced }) = accept.await else {
        return Ok(());
    };
    tokio::select! {
        biased;
        // Also closes when the simulation stops.
        replaced = replaced => match replaced {
            Ok(()) => Err(broken_rule("someone joined with the same name from another connection")),
            Err(_) => Ok(()),
        },
        result = pass_on_messages(inbound, outbound, requests) => result,
    }
}

/// Handles a joined player's messages until the player leaves, or returns why to refuse them.
async fn pass_on_messages(
    inbound: &mut SplitStream<Socket>,
    outbound: mpsc::Sender<Message>,
    requests: mpsc::Sender<PlayerRequest>,
) -> Result<(), CloseFrame> {
    use client_message::Message;

    while let Some(next) = next_message(inbound).await? {
        let next = match next {
            Received::Message(next) => next.message,
            Received::Pong(content) => {
                // If this fails, so does the next message.
                let _ = requests.send(PlayerRequest::Pong(content)).await;
                continue;
            }
        };
        let delivered = match next {
            Some(Message::Input(input)) => requests.send(PlayerRequest::Input(input)).await.is_ok(),
            Some(Message::MoveTo(to)) => requests.send(PlayerRequest::MoveTo(to)).await.is_ok(),
            Some(Message::Ping(ping)) => {
                let pong = encode(server_message::Message::Pong(Pong { id: ping.id }));
                outbound.send(pong).await.is_ok()
            }
            Some(Message::Hello(_)) => return Err(broken_rule("hello sent twice")),
            None => return Err(broken_rule("empty or unknown message")),
        };
        if !delivered {
            // The simulation dropped the player, or the connection failed. The callers notice
            // both and know what to do.
            std::future::pending::<()>().await;
        }
    }
    Ok(())
}

/// The player's name, or why they cannot join.
fn check_hello(hello: &Hello) -> Result<String, CloseFrame> {
    if hello.protocol_version != PROTOCOL_VERSION {
        return Err(broken_rule(format!(
            "server uses protocol version {PROTOCOL_VERSION}, client uses {}",
            hello.protocol_version
        )));
    }
    let name = hello.name.trim();
    if !(1..=MAX_NAME_LENGTH).contains(&name.chars().count()) {
        return Err(broken_rule(format!(
            "the name must have 1 to {MAX_NAME_LENGTH} characters"
        )));
    }
    if name.contains(char::is_control) {
        return Err(broken_rule("the name must not have control characters"));
    }
    Ok(name.to_owned())
}

fn encode(message: server_message::Message) -> Message {
    let message = ServerMessage {
        message: Some(message),
    };
    Message::Binary(message.encode_to_vec().into())
}

/// What a player sends.
enum Received {
    Message(ClientMessage),
    /// The answer to a ping of the WebSocket, with the same content.
    Pong(Bytes),
}

/// The player's next message, or `None` once the connection has ended.
async fn next_message(inbound: &mut SplitStream<Socket>) -> Result<Option<Received>, CloseFrame> {
    while let Some(frame) = inbound.next().await {
        match frame {
            Ok(Message::Binary(bytes)) => {
                return match ClientMessage::decode(bytes) {
                    Ok(message) => Ok(Some(Received::Message(message))),
                    Err(_) => Err(refusal(CloseCode::Invalid, "undecodable message")),
                };
            }
            // Only text has to be UTF-8.
            Ok(Message::Text(_)) | Err(Error::Utf8(_)) => {
                return Err(refusal(
                    CloseCode::Unsupported,
                    "messages must be binary, not text",
                ));
            }
            Err(Error::Capacity(_)) => {
                return Err(refusal(
                    CloseCode::Size,
                    format!("message larger than {MAX_CLIENT_MESSAGE_SIZE} bytes"),
                ));
            }
            Ok(Message::Pong(content)) => return Ok(Some(Received::Pong(content))),
            // The library answers these while reading on.
            Ok(Message::Ping(_) | Message::Close(_) | Message::Frame(_)) => {}
            Err(_) => return Ok(None),
        }
    }
    Ok(None)
}

fn broken_rule(reason: impl Into<String>) -> CloseFrame {
    refusal(CloseCode::Policy, reason)
}

fn refusal(code: CloseCode, reason: impl Into<String>) -> CloseFrame {
    CloseFrame {
        code,
        reason: reason.into().into(),
    }
}
