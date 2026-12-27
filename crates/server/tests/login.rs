//! Runs the server program with logins, and the commands for invite codes beside it.
//!
//! One test goes through everything that needs the program, because starting it takes long.

mod common;
#[path = "common/server.rs"]
mod server;

use std::fs::{self, File};
use std::path::Path;
use std::process::{Command, Output};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use common::{Player, frame, hello};
use game_proto::server_message::Message as Received;
use game_proto::{Hello, PROTOCOL_VERSION, Ping, Pong, Welcome, client_message};
use rusqlite::{Connection, TransactionBehavior};
use server::{PROGRAM, ServerProcess, refusal_to_start};
use tempfile::TempDir;
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;
use tokio::task::JoinSet;
use tokio::time::{Instant, sleep, timeout};

const VERSION_4: &str = include_str!("worlds/version-4.sql");

type Refused = (u16, String);

fn start(world: &Path, log: &File) -> ServerProcess {
    let log = log.try_clone().unwrap();
    ServerProcess::spawn(Command::new(PROGRAM).arg("--world").arg(world).stderr(log))
}

fn invite(world: &Path, arguments: &[&str]) -> Output {
    let mut command = Command::new(PROGRAM);
    command.arg("invite").args(arguments);
    command.arg("--world").arg(world).output().unwrap()
}

fn new_code(world: &Path, arguments: &[&str]) -> String {
    let output = invite(world, &[&["new"], arguments].concat());
    assert!(output.status.success(), "{output:?}");
    let shown = String::from_utf8(output.stdout).unwrap();
    shown.lines().next().unwrap().to_owned()
}

/// Tries to join with a code or a token. One of them is empty.
async fn join(
    server: &ServerProcess,
    name: &str,
    invite_code: &str,
    token: &str,
) -> Result<(Player, Welcome), Refused> {
    say_hello(server.connect().await, name, invite_code, token).await
}

async fn say_hello(
    mut player: Player,
    name: &str,
    invite_code: &str,
    token: &str,
) -> Result<(Player, Welcome), Refused> {
    let hello = Hello {
        protocol_version: PROTOCOL_VERSION,
        name: name.to_owned(),
        invite_code: invite_code.to_owned(),
        token: token.to_owned(),
    };
    let hello = client_message::Message::Hello(hello);
    player.send(frame(Some(hello))).await;
    match player.receive_any().await? {
        Received::Welcome(welcome) => Ok((player, welcome)),
        other => panic!("expected the welcome, got {other:?}"),
    }
}

async fn refusal(server: &ServerProcess, name: &str, code: &str, token: &str) -> Refused {
    let began = Instant::now();
    let refused = join(server, name, code, token).await.err().unwrap();
    // Whatever is wrong, so that nobody can try many.
    assert!(began.elapsed() >= Duration::from_secs(1), "{refused:?}");
    refused
}

async fn answers_pings(player: &mut Player) {
    let ping = client_message::Message::Ping(Ping { id: 1 });
    player.send(frame(Some(ping))).await;
    let answer = timeout(Duration::from_millis(500), player.receive()).await;
    assert_eq!(answer.unwrap(), Ok(Received::Pong(Pong { id: 1 })));
}

#[tokio::test]
async fn players_join_with_codes_and_tokens() {
    let folder = TempDir::new().unwrap();
    let world = &folder.path().join("world.db");
    (Connection::open(world).unwrap())
        .execute_batch(VERSION_4)
        .unwrap();
    let log_path = folder.path().join("log");
    let log = File::create(&log_path).unwrap();
    // Making a code never migrates a world.
    let old = invite(world, &["new"]);
    assert!(String::from_utf8_lossy(&old.stderr).contains("older format"));
    let server = start(world, &log);

    let code = &new_code(world, &[]);
    let (one, other) = tokio::join!(
        join(&server, "Cid", code, ""),
        join(&server, "Dan", code, ""),
    );
    let (cid, wrong_code) = match (one, other) {
        (Ok((_, welcome)), Err(refused)) => (("Cid", welcome.token), refused),
        (Err(refused), Ok((_, welcome))) => (("Dan", welcome.token), refused),
        _ => panic!("the code has to work exactly once"),
    };
    // A token that a player has got is never lost.
    drop(server);
    let server = start(world, &log);
    let (mut playing, welcome) = join(&server, "ignored", "", &cid.1).await.unwrap();
    assert_eq!(welcome.token, "");
    let names = loop {
        if let Received::PlayerList(list) = playing.receive_any().await.unwrap() {
            break list.players;
        }
    };
    assert_eq!(names[0].name, cid.0);

    // Whatever others try, the player goes on playing.
    let code = &new_code(world, &[]);
    let taken_back = &new_code(world, &[]);
    assert!(invite(world, &["revoke", "3"]).status.success());
    let own_name = &cid.0.to_uppercase();
    let failures = async {
        let (none, token, unknown, back, own, old_name) = tokio::join!(
            refusal(&server, cid.0, "", ""),
            refusal(&server, cid.0, "", "WRONG"),
            refusal(&server, cid.0, "WRONG", ""),
            refusal(&server, cid.0, taken_back, ""),
            refusal(&server, own_name, code, ""),
            refusal(&server, "Ann", code, ""),
        );
        assert!(none.1.contains("needs an invite code"), "{none:?}");
        assert!(token.1.contains("login does not work"), "{token:?}");
        assert_eq!([&unknown, &back], [&wrong_code; 2]);
        assert!(own.1.contains("taken"), "{own:?}");
        assert_eq!(old_name, own);
        assert_eq!(wrong_code.0, 1008);
    };
    tokio::join!(failures, answers_pings(&mut playing));
    answers_pings(&mut playing).await;

    // Ann played before there were logins, and gets everything back. Then she loses her token.
    let ann = &new_code(world, &["--name", "Ann"]);
    let (mut lost, welcome) = join(&server, "Ann", ann, "").await.unwrap();
    assert_eq!(welcome.inventory.unwrap().items[&2], 5000);
    let again = &new_code(world, &["--name", "Ann"]);
    let (_ann, newest) = join(&server, "Ann", again, "").await.unwrap();
    let closed = timeout(Duration::from_secs(5), lost.receive()).await;
    assert!(
        closed
            .unwrap()
            .unwrap_err()
            .1
            .contains("another connection")
    );
    refusal(&server, "Ann", "", &welcome.token).await;

    let list = String::from_utf8(invite(world, &["list"]).stdout).unwrap();
    let states: Vec<_> = (list.lines().skip(1))
        .map(|line| line.split_whitespace().nth(3).unwrap())
        .collect();
    assert_eq!(states, ["used", "open", "taken", "used", "used"], "{list}");

    // The newest changes are still in the log of SQLite.
    let mut kept = list.into_bytes();
    for file in ["log", "world.db", "world.db-wal", "world.db.v4-backup"] {
        kept.extend(fs::read(folder.path().join(file)).unwrap());
    }
    let contains = |text: &str| kept.windows(text.len()).any(|part| part == text.as_bytes());
    assert!(contains("wrong token") && contains("taken back") && contains(cid.0));
    for secret in [code, taken_back, ann, again] {
        assert!(!contains(secret) && !contains(&secret.replace('-', "")));
    }
    for secret in [&cid.1, &welcome.token, &newest.token] {
        assert_eq!(secret.len(), 52);
        assert!(!contains(secret));
    }
}

/// Opens a connection and says nothing. Ends when the server closes it.
async fn idle(address: String) {
    // On a Mac, only 128 connections can wait to be accepted.
    let mut stream = loop {
        match TcpStream::connect(&address).await {
            Ok(stream) => break stream,
            Err(_) => sleep(Duration::from_millis(5)).await,
        }
    };
    let _ = stream.read(&mut [0]).await;
}

#[tokio::test]
async fn connections_that_never_join_keep_nobody_out() {
    let folder = TempDir::new().unwrap();
    let world = &folder.path().join("world.db");
    let log = File::create(folder.path().join("log")).unwrap();
    let server = start(world, &log);

    // A refused login loses its place to others while it waits for the answer.
    let mut refused = server.connect().await;
    let began = Instant::now();
    refused.send(hello(PROTOCOL_VERSION, "Ann")).await;
    let mut idles = JoinSet::new();
    for _ in 0..150 {
        idles.spawn(idle(server.address.clone()));
    }
    assert!(refused.is_cut_off().await);
    assert!(began.elapsed() < Duration::from_secs(1));
    drop(idles);

    // A login that waits for the disk goes on, although so many newer connections come.
    let code = &new_code(world, &[]);
    let mut other = Connection::open(world).unwrap();
    let writing = other.transaction_with_behavior(TransactionBehavior::Immediate);
    let flood = async {
        // The login waits for the file by then, or the test would show nothing.
        sleep(Duration::from_millis(200)).await;
        let mut idles = JoinSet::new();
        for _ in 0..150 {
            idles.spawn(idle(server.address.clone()));
        }
        // The first of them had to go too.
        for _ in 0..20 {
            idles.join_next().await.unwrap().unwrap();
        }
        writing.unwrap().rollback().unwrap();
        idles
    };
    let (joined, idles) = tokio::join!(join(&server, "Ann", code, ""), flood);
    let (mut old, welcome) = joined.unwrap();
    drop(idles);

    let mut idles = JoinSet::new();
    let closed = Arc::new(AtomicU32::new(0));
    for _ in 0..200 {
        let (address, closed) = (server.address.clone(), closed.clone());
        idles.spawn(async move {
            loop {
                idle(address.clone()).await;
                closed.fetch_add(1, Ordering::Relaxed);
            }
        });
    }
    while closed.load(Ordering::Relaxed) < 200 {
        sleep(Duration::from_millis(1)).await;
    }
    // Not at the moment when many of them open again.
    sleep(Duration::from_millis(100)).await;
    let began = Instant::now();
    let connected = server.connect().await;
    // As if the player was far away.
    sleep(Duration::from_millis(100)).await;
    let joined = say_hello(connected, "Ann", "", &welcome.token).await;
    let (mut new, _) = joined.unwrap();
    assert!(began.elapsed() < Duration::from_secs(1));
    // Whoever has joined has no place that somebody could take, and still gets the reason.
    let reason = old.receive().await.unwrap_err().1;
    assert!(reason.contains("another connection"), "{reason}");
    answers_pings(&mut new).await;
}

#[test]
fn a_server_that_strangers_can_reach_does_not_start_without_logins() {
    let folder = TempDir::new().unwrap();
    let world = folder.path().join("world.db");
    let mut command = Command::new(PROGRAM);
    command.args(["--listen", "0.0.0.0:0", "--no-login", "--home-network"]);
    let said = refusal_to_start(command.arg("--world").arg(&world));
    assert!(said.contains("Strangers may reach 0.0.0.0"), "{said}");
    assert!(!world.exists());
}
