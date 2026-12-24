//! Runs the server program and talks to it over a WebSocket.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use game_proto::{
    ClientMessage, Hello, MAX_CLIENT_MESSAGE_SIZE, PROTOCOL_VERSION, Ping, Pong, ServerMessage,
    Welcome, client_message, server_message,
};
use prost::Message as _;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{sleep, timeout};
use tokio_tungstenite::tungstenite::{Error, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

struct ServerProcess {
    child: Child,
    address: String,
}

impl ServerProcess {
    fn start() -> Self {
        Self::spawn(&mut Command::new(env!("CARGO_BIN_EXE_game-server")))
    }

    fn spawn(command: &mut Command) -> Self {
        let mut child = command
            .args(["--listen", "127.0.0.1:0"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let address = line.trim().strip_prefix("listening on ").unwrap();
        let address = address.to_string();
        Self { child, address }
    }

    async fn connect(&self) -> Player {
        Player::connect(&self.address).await
    }

    /// Connects and gets welcomed.
    async fn join(&self) -> Player {
        Player::join(&self.address).await
    }
}

impl Drop for ServerProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Player(WebSocketStream<MaybeTlsStream<TcpStream>>);

impl Player {
    async fn connect(address: &str) -> Self {
        let url = format!("ws://{address}/play");
        Self(connect_async(url).await.unwrap().0)
    }

    /// Connects and gets welcomed.
    async fn join(address: &str) -> Self {
        let mut player = Self::connect(address).await;
        player.send(hello(PROTOCOL_VERSION)).await;
        assert_eq!(player.receive().await, Ok(welcome()));
        player
    }

    async fn send(&mut self, frame: Message) {
        self.0.send(frame).await.unwrap();
    }

    /// The next message, or the code and reason the server closed the connection with.
    async fn receive(&mut self) -> Result<server_message::Message, (u16, String)> {
        match self.0.next().await.unwrap().unwrap() {
            Message::Binary(bytes) => Ok(ServerMessage::decode(bytes).unwrap().message.unwrap()),
            Message::Close(Some(close)) => Err((close.code.into(), close.reason.to_string())),
            other => panic!("unexpected frame {other:?}"),
        }
    }
}

fn frame(message: Option<client_message::Message>) -> Message {
    Message::Binary(ClientMessage { message }.encode_to_vec().into())
}

fn hello(protocol_version: u32) -> Message {
    frame(Some(client_message::Message::Hello(Hello {
        protocol_version,
    })))
}

fn ping(id: u64) -> Message {
    frame(Some(client_message::Message::Ping(Ping { id })))
}

fn pong(id: u64) -> server_message::Message {
    server_message::Message::Pong(Pong { id })
}

fn welcome() -> server_message::Message {
    server_message::Message::Welcome(Welcome {})
}

fn refused(code: u16, reason: &str) -> Result<server_message::Message, (u16, String)> {
    Err((code, reason.to_string()))
}

#[tokio::test]
async fn only_a_matching_hello_is_welcomed() {
    let server = ServerProcess::start();

    server.join().await;

    let mut player = server.connect().await;
    player.send(hello(PROTOCOL_VERSION + 1)).await;
    let reason = format!(
        "server uses protocol version {PROTOCOL_VERSION}, client uses {}",
        PROTOCOL_VERSION + 1
    );
    assert_eq!(player.receive().await, refused(1008, &reason));

    let mut player = server.connect().await;
    player.send(ping(1)).await;
    let reason = "the first message must be hello";
    assert_eq!(player.receive().await, refused(1008, reason));
}

#[tokio::test]
async fn a_bad_message_closes_only_that_connection() {
    let server = ServerProcess::start();
    let mut other = server.join().await;

    let undecodable = Message::Binary(vec![0xff].into());
    let oversized = Message::Binary(vec![0; MAX_CLIENT_MESSAGE_SIZE + 1].into());
    let cases = [
        (hello(PROTOCOL_VERSION), 1008, "hello sent twice"),
        (frame(None), 1008, "empty or unknown message"),
        (
            Message::text("hi"),
            1003,
            "messages must be binary, not text",
        ),
        (undecodable, 1007, "undecodable message"),
        (oversized, 1009, "message larger than 65536 bytes"),
    ];
    for (id, (bad, code, reason)) in (0..).zip(cases) {
        let mut player = server.join().await;
        player.send(ping(1)).await;
        player.send(ping(2)).await;
        player.send(bad).await;
        // Earlier messages are still answered, in order.
        assert_eq!(player.receive().await, Ok(pong(1)));
        assert_eq!(player.receive().await, Ok(pong(2)));
        assert_eq!(player.receive().await, refused(code, reason));

        other.send(ping(id)).await;
        assert_eq!(other.receive().await, Ok(pong(id)));
    }
}

#[tokio::test]
async fn other_paths_are_not_found() {
    let server = ServerProcess::start();

    let result = connect_async(format!("ws://{}/", server.address)).await;

    let Err(Error::Http(response)) = result else {
        panic!("expected an HTTP error, got {result:?}");
    };
    assert_eq!(response.status(), 404);
}

#[tokio::test]
async fn recovers_after_running_out_of_file_descriptors() {
    let mut command = Command::new("sh");
    command
        .args(["-c", "ulimit -n 32 && exec \"$0\" \"$@\""])
        .arg(env!("CARGO_BIN_EXE_game-server"))
        .stderr(Stdio::piped());
    let mut server = ServerProcess::spawn(&mut command);
    let mut player = server.join().await;

    let mut idle = Vec::new();
    for _ in 0..40 {
        idle.push(TcpStream::connect(&server.address).await.unwrap());
    }
    // Stays open until the end, so the server can keep logging.
    let mut log = BufReader::new(server.child.stderr.take().unwrap());
    let mut line = String::new();
    log.read_line(&mut line).unwrap();
    assert!(line.starts_with("cannot accept a connection: "), "{line}");

    player.send(ping(1)).await;
    assert_eq!(player.receive().await, Ok(pong(1)));

    let recovered = timeout(Duration::from_secs(5), async {
        // On macOS, an accept that runs out of descriptors also drops the waiting connection.
        // So the new player joins only once the server has closed every idle connection.
        for mut stream in idle {
            // Either call may fail if the connection was dropped that way.
            let _ = stream.shutdown().await;
            let _ = stream.read(&mut [0]).await;
        }
        server.join().await
    });
    recovered.await.expect("the server accepts players again");
}

#[tokio::test]
async fn only_joined_players_may_stay_idle() {
    let join_limit = Duration::from_millis(500);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    tokio::spawn(game_server::serve_with_join_limit(listener, join_limit));

    let mut joined = Player::join(&address).await;
    let mut no_handshake = TcpStream::connect(&address).await.unwrap();
    let mut no_hello = Player::connect(&address).await;

    let closed = timeout(Duration::from_secs(5), async {
        assert_eq!(no_handshake.read(&mut [0]).await.unwrap(), 0);
        assert_eq!(no_hello.receive().await, refused(1008, "no hello in time"));
    });
    closed.await.expect("the server closes both connections");

    sleep(join_limit).await;
    joined.send(ping(1)).await;
    assert_eq!(joined.receive().await, Ok(pong(1)));
}
