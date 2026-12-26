//! Plays in a real window, for what can only go wrong on Windows.
#![cfg(windows)]

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use rusqlite::Connection;

const PROGRAM: &str = env!("CARGO_BIN_EXE_game-client");

#[test]
fn the_program_says_its_version() {
    let output = Command::new(PROGRAM).arg("--version").output().unwrap();

    let version = concat!("game-client ", env!("CARGO_PKG_VERSION"));
    assert!(output.status.success(), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), version);
}

#[test]
fn a_solo_game_is_saved_and_opened_again() {
    let folder = tempfile::TempDir::new().unwrap();
    let folder = folder.path().join("Zoë's games 世界");
    fs::create_dir(&folder).unwrap();
    let world = folder.join("my world ж.db");

    play(&world, &folder, &["--name", "Ann", "--seed", "7"], 1);
    play(&world, &folder, &["--name", "Ben"], 2);

    let world = Connection::open(&world).unwrap();
    let count = |sql| world.query_row(sql, [], |row| row.get::<_, i64>(0));
    assert_eq!(count("SELECT seed FROM world"), Ok(7));
    assert_eq!(count("SELECT count(*) FROM players"), Ok(2));
}

/// Plays until there are `bars` files of bars in the folder for application data, which each player
/// gets after joining. Then closes the window.
fn play(world: &Path, app_data: &Path, options: &[&str], bars: usize) {
    let mut client = Command::new(PROGRAM)
        .args(["--solo", "--world"])
        .arg(world)
        .args(options)
        .env("APPDATA", app_data)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let kept = app_data.join("game-client").join("bars");
    let start = Instant::now();
    let has_joined = || fs::read_dir(&kept).is_ok_and(|files| files.count() >= bars);
    // Without a graphics card, it takes about 10 seconds.
    while !has_joined() && start.elapsed() < Duration::from_secs(120) {
        sleep(Duration::from_millis(100));
    }
    let joined = has_joined();
    // Without /F, it asks the window to close.
    let id = client.id().to_string();
    let mut close = Command::new("taskkill");
    let closed = close.args(["/PID", &id]).output().unwrap();
    let start = Instant::now();
    while client.try_wait().unwrap().is_none() && start.elapsed() < Duration::from_secs(30) {
        sleep(Duration::from_millis(100));
    }
    // Does nothing if it has ended.
    let _ = client.kill();
    let output = client.wait_with_output().unwrap();

    assert!(joined, "{output:?}");
    assert_eq!(output.status.code(), Some(0), "{closed:?} {output:?}");
    // The computers of GitHub have no sound device, and the game goes on without one.
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("there is no sound"), "{said}");
}
