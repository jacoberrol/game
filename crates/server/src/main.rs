use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use game_server::{ClockOptions, Config, SavingError, WorldFile};
use tokio::net::TcpListener;

/// The game server. Control-C or SIGTERM saves the world and stops it.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Address and port to accept players on
    #[arg(long, default_value = "127.0.0.1:7000")]
    listen: SocketAddr,
    /// File that keeps the world, made if it does not exist
    #[arg(long, value_name = "FILE", default_value = "world.db")]
    world: PathBuf,
    /// Number a new world is generated from [default: 1]
    #[arg(long)]
    seed: Option<u64>,
    #[command(flatten)]
    clock: ClockOptions,
}

#[tokio::main]
async fn main() -> ExitCode {
    match run(Args::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(args: Args) -> Result<(), SavingError> {
    let listener = TcpListener::bind(args.listen)
        .await
        .map_err(|error| format!("cannot listen on {}: {error}", args.listen))?;
    let world = WorldFile::open(&args.world, args.seed)?;
    println!("listening on {}", listener.local_addr()?);
    let config = Config {
        world: Some(world),
        clock: args.clock,
        ..Config::default()
    };
    let stop = async {
        if let Err(error) = stop_signal().await {
            eprintln!("Stopping will not save the last second: {error}");
            std::future::pending().await
        }
    };
    game_server::serve_until(listener, config, stop).await
}

/// Ends when the program should stop. Control-C asks for that in a terminal, and SIGTERM is how
/// systemd and `kill` do it.
#[cfg(unix)]
async fn stop_signal() -> std::io::Result<()> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut terminate = signal(SignalKind::terminate())?;
    tokio::select! {
        result = tokio::signal::ctrl_c() => result,
        _ = terminate.recv() => Ok(()),
    }
}

#[cfg(not(unix))]
async fn stop_signal() -> std::io::Result<()> {
    tokio::signal::ctrl_c().await
}
