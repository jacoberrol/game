//! The game client.

mod audio;
mod bar;
mod body;
mod camera;
mod decorations;
mod figure;
mod flight;
mod foliage;
mod glow;
mod hair;
mod highlight;
mod hud;
mod icons;
mod inventory;
mod joinery;
mod light;
mod limiter;
mod menu;
mod mesh;
mod network;
mod noise;
mod notices;
mod overlay;
mod page;
mod people;
mod players;
mod pose;
mod prediction;
mod random;
mod region;
mod render;
mod screenshot;
mod server_clock;
mod session;
mod slopes;
mod solo;
mod sound;
mod storage;
mod strollers;
mod terrain;
mod time_skip;
mod window;
mod world;

use std::error::Error;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::error::ErrorKind;
use clap::{CommandFactory, Parser};
use game_server::ClockOptions;

use crate::session::Session;
use crate::solo::Solo;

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
    /// File that keeps the solo world, made if it does not exist. Without it, nothing is saved
    #[arg(long, value_name = "FILE", requires = "solo")]
    world: Option<PathBuf>,
    /// Number a new solo world is generated from [default: 1]
    #[arg(long, requires = "solo")]
    seed: Option<u64>,
    /// Play with the rules of a shared server: gather what you build with. Without this, you have
    /// every item, and what you carry in a saved world is kept for later
    #[arg(long, requires = "solo")]
    normal: bool,
    /// Let people walk around in the solo world, up to 20, for testing the graphics
    #[arg(long, value_name = "N", requires = "solo",
        value_parser = clap::value_parser!(u8).range(1..=i64::from(strollers::MAX_COUNT)))]
    people: Option<u8>,
    #[command(flatten)]
    clock: ClockOptions,
    /// Name that other players see, up to 24 characters
    #[arg(long, default_value = "Player")]
    name: String,
    /// Draw a fixed scene to a PNG file and exit, without opening a window
    #[arg(long, value_name = "FILE")]
    screenshot: Option<PathBuf>,
    /// Save the sound effects as WAV files in a folder and exit, without opening a window
    #[arg(long, value_name = "FOLDER", conflicts_with = "screenshot")]
    sounds: Option<PathBuf>,
    #[command(flatten)]
    options: screenshot::Options,
}

fn main() -> ExitCode {
    let args = Args::parse();
    if !args.solo && !args.clock.is_empty() {
        let problem = "only a solo game can change the clock; for others, the server does";
        let error = Args::command().error(ErrorKind::MissingRequiredArgument, problem);
        error.exit();
    }
    let result = if let Some(folder) = &args.sounds {
        sound::save(folder)
    } else if let Some(path) = &args.screenshot {
        screenshot::save(path, &args.options)
    } else {
        play(args)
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
    let everything = args.solo && !args.normal;
    let solo = if args.solo {
        let world = args.world.as_deref();
        Some(Solo::start(world, args.seed, args.clock, everything)?)
    } else {
        None
    };
    let world = match (&args.world, everything) {
        // The server has made the file by now.
        (Some(path), _) => Some(format!("{everything} {}", path.canonicalize()?.display())),
        (None, true) => Some("everything".to_owned()),
        // Such a world is a new one each time.
        (None, false) => (!args.solo).then(|| args.server.clone()),
    };
    let bar = world.and_then(|world| bar::path(&world, &args.name));
    let server = solo.as_ref().map_or(args.server, |solo| solo.url.clone());
    let session = Session::new(server.clone(), args.name.clone(), everything)?;
    if let Some(count) = args.people {
        strollers::start(server, session.position(), &args.name, count)?;
    }
    window::run(session, solo, bar)
}
