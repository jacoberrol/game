use std::error::Error;
use std::net::SocketAddr;

use clap::Parser;
use game_server::{ClockOptions, Config};
use tokio::net::TcpListener;

/// The game server.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Address and port to accept players on
    #[arg(long, default_value = "127.0.0.1:7000")]
    listen: SocketAddr,
    /// Number the world is generated from
    #[arg(long, default_value_t = Config::default().seed)]
    seed: u64,
    #[command(flatten)]
    clock: ClockOptions,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args = Args::parse();
    let listener = TcpListener::bind(args.listen)
        .await
        .map_err(|error| format!("cannot listen on {}: {error}", args.listen))?;
    println!("listening on {}", listener.local_addr()?);
    let config = Config {
        seed: args.seed,
        clock: args.clock,
        ..Config::default()
    };
    game_server::serve(listener, config).await
}
