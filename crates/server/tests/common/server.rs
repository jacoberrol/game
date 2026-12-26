//! Runs the server program.
#![allow(dead_code, reason = "not every test program uses all of it")]

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};

use tempfile::TempDir;

use crate::common::Player;

pub const PROGRAM: &str = env!("CARGO_BIN_EXE_game-server");

pub struct ServerProcess {
    pub child: Child,
    pub address: String,
    /// Holds the world, unless the test chose a file.
    _folder: TempDir,
}

impl ServerProcess {
    pub fn start() -> Self {
        Self::spawn(Command::new(PROGRAM).arg("--no-login"))
    }

    pub fn open(world: &Path) -> Self {
        Self::spawn(
            Command::new(PROGRAM)
                .args(["--no-login", "--world"])
                .arg(world),
        )
    }

    /// The world is `world.db` in the current folder, unless `command` chooses another file.
    pub fn spawn(command: &mut Command) -> Self {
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
    pub fn interrupt(mut self) {
        let id = self.child.id().to_string();
        let sent = Command::new("kill").args(["-INT", &id]).status().unwrap();
        assert!(sent.success());
        assert!(self.child.wait().unwrap().success());
    }

    pub async fn connect(&self) -> Player {
        Player::connect(&self.address).await
    }

    /// Connects and gets welcomed.
    pub async fn join(&self) -> Player {
        Player::join(&self.address, "bot").await
    }
}

impl Drop for ServerProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// What a server that should not start says.
pub fn refusal_to_start(command: &mut Command) -> String {
    let mut child = command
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
