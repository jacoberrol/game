use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use game_core::address::is_private;
use game_server::{ClockOptions, Config, Logins, SavingError, WorldFile};
use tokio::net::TcpListener;

/// The game server. Control-C or SIGTERM saves the world and stops it.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Address and port to accept players on
    #[arg(long, default_value = "127.0.0.1:7000")]
    listen: SocketAddr,
    /// File that keeps the world, made if it does not exist
    #[arg(long, value_name = "FILE", default_value = "world.db", global = true)]
    world: PathBuf,
    /// Number a new world is generated from [default: 1]
    #[arg(long)]
    seed: Option<u64>,
    #[command(flatten)]
    clock: ClockOptions,
    /// Let everyone join under any name, without invite codes. Only on this computer, unless
    /// --home-network is given too. Never use it behind a proxy, which can make even that public
    #[arg(long)]
    no_login: bool,
    /// With --no-login, also accept players on a private network address, such as 192.168.1.5
    #[arg(long, requires = "no_login")]
    home_network: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Decide who can join. Works also while the server runs
    #[command(subcommand)]
    Invite(InviteCommand),
}

#[derive(Subcommand)]
enum InviteCommand {
    /// Make a code that lets one player join, within 7 days
    New {
        /// Give the code to this player of the world, who needs it to join from now on. What they
        /// joined with before stops working once they use it
        #[arg(long)]
        name: Option<String>,
    },
    /// List all codes, but not the letters
    List,
    /// Take back a code that was not used
    Revoke {
        /// Its number in the list
        number: i64,
    },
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
    if let Some(Command::Invite(command)) = args.command {
        return invite(&args.world, command);
    }
    let open_to = open_to(args.listen.ip(), args.no_login, args.home_network)?;
    let listener = TcpListener::bind(args.listen)
        .await
        .map_err(|error| format!("cannot listen on {}: {error}", args.listen))?;
    let world = WorldFile::open(&args.world, args.seed)?;
    println!("listening on {}", listener.local_addr()?);
    let logins = match open_to {
        None => Some(Logins::open(&args.world)?),
        Some(whom) => {
            eprintln!("NO LOGINS: everyone on {whom} can join under any name");
            None
        }
    };
    let config = Config {
        world: Some(world),
        logins,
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

/// Who can join under any name, if there are no logins. Fails if those can be strangers.
fn open_to(
    address: IpAddr,
    no_login: bool,
    home_network: bool,
) -> Result<Option<&'static str>, String> {
    if !no_login {
        Ok(None)
    } else if address.is_loopback() {
        Ok(Some("this computer"))
    } else if !is_private(address) {
        Err(format!(
            "Strangers may reach {address}, so players need logins. Leave out --no-login, or \
             listen only on 127.0.0.1 or on the address of this computer in a private network"
        ))
    } else if home_network {
        Ok(Some("this network"))
    } else {
        Err(format!(
            "Everyone who reaches {address} could join under any name. Leave out --no-login, or \
             add --home-network if you trust everyone on that network"
        ))
    }
}

fn invite(world: &Path, command: InviteCommand) -> Result<(), SavingError> {
    let mut logins = Logins::open(world)?;
    match command {
        InviteCommand::New { name } => {
            let code = logins.invite(name.as_deref())?;
            let name = name.unwrap_or("<name>".to_owned());
            println!("{code}");
            println!();
            println!(
                "It works once, within 7 days, and is not shown again. The player joins with:"
            );
            println!("cargo play --server <address> --name '{name}' --invite");
        }
        InviteCommand::List => {
            println!("Number  Made (UTC)        State       For");
            for invite in logins.invites()? {
                let name = invite.name.unwrap_or("a new player".to_owned());
                let (number, made, state) = (invite.number, invite.made, invite.state);
                println!("{number:<6}  {made}  {state:<10}  {name}");
            }
        }
        InviteCommand::Revoke { number } => {
            logins.take_back(number)?;
            println!("Code {number} does not work any more");
        }
    }
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_people_on_the_same_computer_or_network_can_need_no_login() {
        let open_to = |address: &str, home| open_to(address.parse().unwrap(), true, home).ok();
        for (address, alone, with_home_network) in [
            ("127.0.0.1", Some("this computer"), Some("this computer")),
            ("::1", Some("this computer"), Some("this computer")),
            ("192.168.1.5", None, Some("this network")),
            ("10.0.0.5", None, Some("this network")),
            ("fd00::5", None, Some("this network")),
            ("0.0.0.0", None, None),
            ("::", None, None),
            ("::ffff:0.0.0.0", None, None),
            ("192.0.2.1", None, None),
            ("2001:db8::1", None, None),
        ] {
            assert_eq!(open_to(address, false).flatten(), alone, "{address}");
            assert_eq!(
                open_to(address, true).flatten(),
                with_home_network,
                "{address}"
            );
        }
        assert_eq!(super::open_to([0; 4].into(), false, false), Ok(None));
    }
}
