//! Stops the server program the way systemd does.
#![cfg(unix)]

mod common;

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

use common::Player;
use rusqlite::Connection;
use tempfile::TempDir;

#[tokio::test]
async fn sigterm_saves_everything_and_ends_without_an_error() {
    let folder = TempDir::new().unwrap();
    let world = folder.path().join("world.db");
    let mut server = Command::new(env!("CARGO_BIN_EXE_game-server"))
        .args(["--no-login", "--listen", "127.0.0.1:0", "--world"])
        .arg(&world)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(server.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let address = line.trim().strip_prefix("listening on ").unwrap();

    // Joining is the newest change. It is only in memory until the next save.
    let _player = Player::join(address, "Ann").await;
    let id = server.id().to_string();
    let killed = Command::new("kill").args(["-TERM", &id]).status().unwrap();
    assert!(killed.success());
    let status = server.wait().unwrap();

    assert!(status.success(), "{status}");
    // SQLite removes it when everything is in the world file.
    assert!(!folder.path().join("world.db-wal").exists());
    let sql = "SELECT count(*) FROM players WHERE name = 'Ann'";
    let saved: i64 = (Connection::open(&world).unwrap())
        .query_row(sql, [], |row| row.get(0))
        .unwrap();
    assert_eq!(saved, 1);
}
