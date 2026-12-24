//! The game client.

mod camera;
mod mesh;
mod render;
mod screenshot;
mod terrain;
mod textures;
mod window;
mod world;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;

/// The game client. Opens a window, unless asked for a screenshot.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Draw a fixed scene to a PNG file and exit, without opening a window
    #[arg(long, value_name = "FILE")]
    screenshot: Option<PathBuf>,
}

fn main() -> ExitCode {
    let args = Args::parse();
    let result = match &args.screenshot {
        Some(path) => screenshot::save(path),
        None => window::run(),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
