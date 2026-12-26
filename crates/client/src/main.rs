//! The game client.

// Otherwise, a double click would open a terminal too.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod app_icon;
mod audio;
mod backdrop;
mod bar;
mod canvas;
mod explored;
mod hud;
mod icons;
mod inventory;
mod land;
mod limiter;
mod login;
mod map;
mod menu;
mod network;
mod noise;
mod notices;
mod overlay;
mod page;
mod players;
mod prediction;
mod preview;
mod screenshot;
mod server_clock;
mod session;
mod solo;
mod sound;
mod start_page;
mod start_window;
mod storage;
mod strollers;
mod tell;
mod time_skip;
mod window;
mod world;

use std::error::Error;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::error::ErrorKind;
use clap::{CommandFactory, Parser};
use game_server::ClockOptions;

use crate::login::Login;
use crate::session::Session;
use crate::solo::Solo;
use crate::start_page::StartPage;
use crate::window::{Files, First};

/// The name of players who did not choose one.
const DEFAULT_NAME: &str = "Player";

/// The game client. Joins a server and opens a window, unless asked for a screenshot.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Server to join, instead of asking for one. Use wss://, unless it is on this computer or in
    /// your home network
    #[arg(
        long,
        value_name = "URL",
        overrides_with = "server",
        value_parser = network::check_url
    )]
    server: Option<String>,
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
    /// Name that other players see, up to 24 characters [default: Player, or the one of your login]
    #[arg(long)]
    name: Option<String>,
    /// Ask for an invite code, which gives you a login on the server with --name. Only needed once
    #[arg(long, requires = "server")]
    invite: bool,
    /// Show an item that turns, and again each time its file in data/items is saved
    #[arg(long, value_name = "ITEM", num_args = 0..=1,
        conflicts_with_all = ["server", "solo", "sounds"])]
    preview: Option<Option<String>>,
    /// Make a file for a new item first, such as building/glow_stone, and show it
    #[arg(long, value_name = "FOLDER/ITEM", requires = "preview")]
    new: Option<String>,
    /// Draw a fixed scene, or the item of --preview, to a PNG file and exit, without opening a window
    #[arg(long, value_name = "FILE")]
    screenshot: Option<PathBuf>,
    /// Save the sound effects as WAV files in a folder and exit, without opening a window
    #[arg(long, value_name = "FOLDER", conflicts_with = "screenshot")]
    sounds: Option<PathBuf>,
    #[command(flatten)]
    options: screenshot::Options,
}

fn main() -> ExitCode {
    let args = Args::try_parse().unwrap_or_else(|answer| tell::exit(&answer));
    if !args.solo && !args.clock.is_empty() {
        let problem = "only a solo game can change the clock; for others, the server does";
        tell::exit(&Args::command().error(ErrorKind::MissingRequiredArgument, problem));
    }
    if args.server.is_none() && !args.solo && args.name.is_some() {
        let problem = "a name needs --server or --solo; without them, the game asks for it";
        tell::exit(&Args::command().error(ErrorKind::MissingRequiredArgument, problem));
    }
    let item = match (&args.preview, &args.new) {
        (Some(None), None) | (Some(Some(_)), Some(_)) => {
            let problem = "write one item, such as `cargo preview lantern`, or \
                           `cargo preview --new building/glow_stone` for a new one";
            tell::exit(&Args::command().error(ErrorKind::MissingRequiredArgument, problem));
        }
        (preview, new) => new.clone().or(preview.clone().flatten()),
    };
    if let Some(id) = &args.new {
        match preview::create(id, Path::new(preview::DATA)) {
            Ok(done) => println!("{done}\n"),
            Err(problem) => {
                tell::error(&problem);
                return ExitCode::FAILURE;
            }
        }
    }
    match catch_unwind(AssertUnwindSafe(|| run(args, item))) {
        Ok(Ok(())) => ExitCode::SUCCESS,
        Ok(Err(error)) => {
            tell::error(&error.to_string());
            ExitCode::FAILURE
        }
        Err(panic) => {
            tell::error(&tell::mistake(&*panic));
            // What a program ends with after a panic.
            ExitCode::from(101)
        }
    }
}

fn run(args: Args, item: Option<String>) -> Result<(), Box<dyn Error>> {
    if let Some(folder) = &args.sounds {
        sound::save(folder)
    } else if let (Some(path), Some(item)) = (&args.screenshot, &item) {
        screenshot::save_preview(path, item, &args.options)
    } else if let Some(path) = &args.screenshot {
        screenshot::save(path, &args.options)
    } else if let Some(item) = item {
        preview::run(item)
    } else {
        play(args)
    }
}

fn play(args: Args) -> Result<(), Box<dyn Error>> {
    let everything = args.solo && !args.normal;
    let (name, login) = match &args.server {
        Some(server) => login::choose(server, args.name, args.invite)?,
        None if args.solo => (args.name.unwrap_or(DEFAULT_NAME.to_owned()), Login::None),
        None => {
            let folder = bar::folder().ok_or("The system does not say where to keep files")?;
            return window::run(First::Page(Box::new(StartPage::new(folder))), None);
        }
    };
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
        (None, false) => args.server.clone(),
    };
    let bar = (world.as_ref()).and_then(|world| bar::path("bars", world, &name));
    // Without a file, the next world is another one.
    let is_kept = !args.solo || args.world.is_some();
    let map = (world.filter(|_| is_kept)).and_then(|world| bar::path("maps", &world, &name));
    let server = (solo.as_ref().map(|solo| solo.url.clone())).or(args.server);
    let server = server.ok_or("there is no server to join")?;
    let session = Session::new(server.clone(), name.clone(), login, everything)?;
    if let Some(count) = args.people {
        strollers::start(server, session.position(), &name, count)?;
    }
    window::run(First::Game(Box::new(session), Files { bar, map }), solo)
}
