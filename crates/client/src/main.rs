//! The game client.

mod camera;
mod decorations;
mod flight;
mod mesh;
mod network;
mod overlay;
mod players;
mod prediction;
mod render;
mod screenshot;
mod session;
mod solo;
mod terrain;
mod window;
mod world;

use std::error::Error;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use game_server::Config;

/// The game client. Joins a server and opens a window, unless asked for a screenshot.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Server to join; use wss:// for TLS
    #[arg(
        long,
        value_name = "URL",
        default_value = "ws://127.0.0.1:7000/play",
        value_parser = network::check_url
    )]
    server: String,
    /// Play alone in a world of your own, without a server
    #[arg(long, conflicts_with = "server")]
    solo: bool,
    /// Number the solo world is generated from
    #[arg(long, requires = "solo", default_value_t = Config::default().seed)]
    seed: u64,
    /// Name that other players see, up to 24 characters
    #[arg(long, default_value = "Player")]
    name: String,
    /// Draw a fixed scene to a PNG file and exit, without opening a window
    #[arg(long, value_name = "FILE")]
    screenshot: Option<PathBuf>,
    /// Draw a small house from close up instead
    #[arg(long, requires = "screenshot")]
    close: bool,
}

fn main() -> ExitCode {
    let args = Args::parse();
    let result = match &args.screenshot {
        Some(path) => screenshot::save(path, args.close),
        None => play(args),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn play(args: Args) -> Result<(), Box<dyn Error>> {
    let server = if args.solo {
        solo::start(args.seed)?
    } else {
        args.server
    };
    window::run(server, args.name, args.solo)
}
