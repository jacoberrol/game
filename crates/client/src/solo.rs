//! Playing alone: the game server runs inside the client, and only this computer can reach it.

use std::error::Error;
use std::net::{Ipv4Addr, TcpListener};
use std::sync::mpsc::channel;

use game_server::{ClockOptions, Config};

/// Starts a world of its own and returns the address to join. It runs until the program ends.
pub fn start(seed: u64, clock: ClockOptions) -> Result<String, Box<dyn Error>> {
    // The system chooses a free port.
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .map_err(|error| format!("cannot start the world: {error}"))?;
    let address = listener.local_addr()?;
    listener.set_nonblocking(true)?;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let (step_times, steps) = channel();
    std::thread::Builder::new()
        .name("solo server".to_owned())
        .spawn(move || {
            runtime.block_on(async {
                let listener = tokio::net::TcpListener::from_std(listener)
                    .expect("the listener can be used by the runtime");
                let config = Config {
                    seed,
                    clock,
                    step_times: Some(step_times),
                    ..Config::default()
                };
                game_server::serve(listener, config).await
            })
        })?;
    // The first step shows that the world runs. If it cannot, for example because a file in
    // `data/` is invalid, its thread prints the reason and drops the sender.
    steps
        .recv()
        .map_err(|_| "cannot start the world; the reason is above")?;
    Ok(format!("ws://{address}/play"))
}
