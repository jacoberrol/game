//! Playing alone: the game server runs inside the client, and only this computer can reach it.

use std::error::Error;
use std::net::{Ipv4Addr, TcpListener};
use std::path::Path;
use std::sync::mpsc::channel;
use std::thread::JoinHandle;

use game_core::catalog::built_in_items;
use game_server::{ClockOptions, Config, SavingError, WorldFile};
use tokio::sync::oneshot;

/// A world of one's own. It stops when this is dropped, but only [`stop`](Self::stop) waits
/// until it is saved.
pub struct Solo {
    /// The address to join.
    pub url: String,
    stop: oneshot::Sender<()>,
    server: JoinHandle<Result<(), SavingError>>,
}

impl Solo {
    /// Starts the world in the file `world`, or without one, a new world that is not saved. With
    /// `everything`, players have every item without limit, and a [`Session`] has to know it.
    ///
    /// [`Session`]: crate::game::session::Session
    pub fn start(
        world: Option<&Path>,
        seed: Option<u64>,
        clock: ClockOptions,
        everything: bool,
    ) -> Result<Self, Box<dyn Error>> {
        // Whoever has just changed an item sees the mistake and nothing else.
        built_in_items()?;
        let world = world.map(|path| WorldFile::open(path, seed)).transpose();
        let mut config = Config {
            world: world.map_err(|error| -> Box<dyn Error> { error })?,
            clock,
            solo: true,
            everything,
            ..Config::default()
        };
        config.seed = seed.unwrap_or(config.seed);
        // The system chooses a free port.
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .map_err(|error| format!("cannot start the world: {error}"))?;
        let address = listener.local_addr()?;
        listener.set_nonblocking(true)?;

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (step_times, steps) = channel();
        config.step_times = Some(step_times);
        let (stop, stopped) = oneshot::channel();
        let server = std::thread::Builder::new()
            .name("solo server".to_owned())
            .spawn(move || runtime.block_on(serve(listener, config, stopped)))?;
        // The first step shows that the world runs. If it cannot, for example because a file in
        // `data/` is invalid, its thread prints the reason and drops the sender.
        steps
            .recv()
            .map_err(|_| "the world cannot start, because of a mistake in the game")?;
        Ok(Self {
            url: format!("ws://{address}/play"),
            stop,
            server,
        })
    }

    /// Stops the world and waits until it is saved.
    pub fn stop(self) -> Result<(), SavingError> {
        // Fails if it has already stopped, and then its thread knows why.
        let _ = self.stop.send(());
        (self.server.join()).unwrap_or_else(|_| {
            Err(
                "The world stopped before it was closed, because of a mistake in the game. \
                 What you did last may be missing"
                    .into(),
            )
        })
    }
}

/// Runs the world until it is stopped. Control-C in the terminal also saves it, and then ends the
/// whole program.
async fn serve(
    listener: TcpListener,
    config: Config,
    stopped: oneshot::Receiver<()>,
) -> Result<(), SavingError> {
    let listener = tokio::net::TcpListener::from_std(listener)?;
    let mut interrupted = false;
    let stop = async {
        tokio::select! {
            _ = stopped => {}
            Ok(()) = tokio::signal::ctrl_c() => interrupted = true,
        }
    };
    let result = game_server::serve_until(listener, config, stop).await;
    if interrupted {
        if let Err(error) = &result {
            eprintln!("{error}");
        }
        // What the system reports for a program that Control-C ended.
        std::process::exit(130);
    }
    result
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use super::*;

    #[test]
    fn a_solo_world_is_only_for_this_computer_and_saved_by_a_stop() {
        let folder = tempfile::TempDir::new().unwrap();
        let path = folder.path().join("world.db");
        let start = |seed| Solo::start(Some(&path), seed, ClockOptions::default(), false);

        let solo = start(Some(3)).unwrap();
        let address = solo.url.strip_prefix("ws://").unwrap();
        let address: SocketAddr = address.strip_suffix("/play").unwrap().parse().unwrap();
        assert!(address.ip().is_loopback(), "others can reach {address}");
        assert!(WorldFile::open(&path, None).is_err(), "it is in use");
        solo.stop().unwrap();

        let error = start(Some(4)).err().unwrap().to_string();
        assert!(error.contains("made with seed 3"), "{error}");
        start(None).unwrap().stop().unwrap();
    }
}
