//! Runs the server program and talks to it over a WebSocket.

mod common;

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use common::{Player, frame, hello};
use game_proto::{
    Input, MAX_CLIENT_MESSAGE_SIZE, PROTOCOL_VERSION, Ping, Pong, Vector, client_message,
    server_message,
};
use game_server::Config;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{sleep, timeout};
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::{Error, Message};

const PROGRAM: &str = env!("CARGO_BIN_EXE_game-server");

struct ServerProcess {
    child: Child,
    address: String,
    /// Holds the world, unless the test chose a file.
    _folder: TempDir,
}

impl ServerProcess {
    fn start() -> Self {
        Self::spawn(&mut Command::new(PROGRAM))
    }

    fn open(world: &Path) -> Self {
        Self::spawn(Command::new(PROGRAM).arg("--world").arg(world))
    }

    /// The world is `world.db` in the current folder, unless `command` chooses another file.
    fn spawn(command: &mut Command) -> Self {
        let folder = TempDir::new().unwrap();
        let mut child = command
            .current_dir(folder.path())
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
        Self {
            child,
            address,
            _folder: folder,
        }
    }

    /// Presses Control-C and waits for the end.
    fn interrupt(mut self) {
        let id = self.child.id().to_string();
        let sent = Command::new("kill").args(["-INT", &id]).status().unwrap();
        assert!(sent.success());
        assert!(self.child.wait().unwrap().success());
    }

    async fn connect(&self) -> Player {
        Player::connect(&self.address).await
    }

    /// Connects and gets welcomed.
    async fn join(&self) -> Player {
        Player::join(&self.address, "bot").await
    }
}

impl Drop for ServerProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn ping(id: u64) -> Message {
    frame(Some(client_message::Message::Ping(Ping { id })))
}

fn pong(id: u64) -> server_message::Message {
    server_message::Message::Pong(Pong { id })
}

fn refused(code: u16, reason: &str) -> Result<server_message::Message, (u16, String)> {
    Err((code, reason.to_string()))
}

#[tokio::test]
async fn only_a_matching_hello_is_welcomed() {
    let server = ServerProcess::start();

    server.join().await;

    let mut player = server.connect().await;
    player.send(hello(PROTOCOL_VERSION + 1, "bot")).await;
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
async fn names_are_checked() {
    let server = ServerProcess::start();
    let longest = "\u{e9}".repeat(24);

    for name in ["J", "Jake J", &longest, &format!("  {longest}  ")] {
        let mut player = server.connect().await;
        player.send(hello(PROTOCOL_VERSION, name)).await;
        let answer = player.receive().await;
        assert!(
            matches!(answer, Ok(server_message::Message::Welcome(_))),
            "{name:?}: {answer:?}"
        );
    }

    let length = "the name must have 1 to 24 characters";
    let control = "the name must not have control characters";
    let too_long = format!("{longest}x");
    for (name, reason) in [
        ("", length),
        ("   ", length),
        (&too_long, length),
        ("a\nb", control),
        ("a\u{7f}b", control),
    ] {
        let mut player = server.connect().await;
        player.send(hello(PROTOCOL_VERSION, name)).await;
        assert_eq!(player.receive().await, refused(1008, reason), "{name:?}");
    }
}

#[tokio::test]
async fn a_bad_message_closes_only_that_connection() {
    let server = ServerProcess::start();
    let mut other = Player::join(&server.address, "other").await;

    let undecodable = Message::Binary(vec![0xff].into());
    let oversized = Message::Binary(vec![0; MAX_CLIENT_MESSAGE_SIZE + 1].into());
    let cases = [
        (hello(PROTOCOL_VERSION, "bot"), 1008, "hello sent twice"),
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
        .arg(PROGRAM)
        .stderr(Stdio::piped());
    let mut server = ServerProcess::spawn(&mut command);
    let mut player = Player::join(&server.address, "other").await;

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
    let config = Config {
        join_limit,
        ..Config::default()
    };
    tokio::spawn(game_server::serve(listener, config));

    let mut joined = Player::join(&address, "bot").await;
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

#[tokio::test]
async fn a_second_connection_with_the_same_name_closes_the_first() {
    let server = ServerProcess::start();
    let mut old = server.join().await;
    let mut other = Player::join(&server.address, "Bot").await;

    let mut new = server.join().await;

    let reason = "someone joined with the same name from another connection";
    let closed = timeout(Duration::from_secs(5), old.receive()).await;
    assert_eq!(closed.unwrap(), refused(1008, reason));
    for player in [&mut new, &mut other] {
        player.send(ping(1)).await;
        assert_eq!(player.receive().await, Ok(pong(1)));
    }
}

/// Walks away from the start and returns the place where the player then stands still.
async fn walk(player: &mut Player, start: &Vector) -> Vector {
    let mut number = 0;
    let mut last = *start;
    let walking = async {
        loop {
            let Ok(server_message::Message::Positions(update)) = player.receive_any().await else {
                continue;
            };
            let place = update.position.unwrap();
            let far = (place.x - start.x).hypot(place.z - start.z) > 1.0;
            if far && update.on_ground && place == last {
                return place;
            }
            last = place;
            if !far {
                // Two steps for each update.
                for _ in 0..2 {
                    number += 1;
                    let input = Input {
                        number,
                        forward: 1.0,
                        jump: true,
                        ..Input::default()
                    };
                    let input = client_message::Message::Input(input);
                    player.send(frame(Some(input))).await;
                }
            }
        }
    };
    (timeout(Duration::from_secs(20), walking).await).expect("the player gets away")
}

#[tokio::test]
async fn a_player_is_in_the_same_place_after_a_restart() {
    let folder = TempDir::new().unwrap();
    let world = folder.path().join("my world.db");

    let server = ServerProcess::open(&world);
    let (mut player, start) = Player::join_at(&server.address, "Ann").await;
    let place = walk(&mut player, &start).await;
    server.interrupt();

    let server = ServerProcess::open(&world);
    let (mut player, returned) = Player::join_at(&server.address, "Ann").await;
    assert_eq!(returned, place);
    let place = walk(&mut player, &returned).await;
    // Much longer than a second, so that even a slow computer has saved by then.
    sleep(Duration::from_secs(3)).await;
    // Kills the program.
    drop(server);

    let server = ServerProcess::open(&world);
    let (_, returned) = Player::join_at(&server.address, "Ann").await;
    assert_eq!(returned, place);
}

/// What a server that should not start says.
fn refusal(world: &Path, seed: &str) -> String {
    let mut child = Command::new(PROGRAM)
        .args(["--listen", "127.0.0.1:0", "--seed", seed, "--world"])
        .arg(world)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    // Ends without a line if the program does.
    (BufReader::new(child.stdout.take().unwrap()).read_line(&mut line)).unwrap();
    if !line.is_empty() {
        child.kill().unwrap();
    }
    let output = child.wait_with_output().unwrap();
    assert_eq!(line, "");
    assert_eq!(output.status.code(), Some(1));
    String::from_utf8(output.stderr).unwrap()
}

#[test]
fn a_world_that_cannot_be_used_is_refused_before_listening() {
    let folder = TempDir::new().unwrap();
    let world = folder.path().join("world.db");
    let server = ServerProcess::open(&world);

    let message = refusal(&world, "1");
    assert!(
        message.contains("another server or solo game is using it"),
        "{message}"
    );

    drop(server);
    let message = refusal(&world, "2");
    assert!(message.contains("made with seed 1, not 2"), "{message}");
}
