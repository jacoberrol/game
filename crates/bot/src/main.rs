//! Headless client that walks around or builds, and measures round-trip delay and bandwidth.

mod build;
mod claim;
mod walk;

use std::collections::{HashSet, VecDeque};
use std::error::Error;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use futures_util::{SinkExt, StreamExt};
use game_core::address::is_this_computer;
use game_core::position::BlockPos;
use game_proto::{
    AllowPlayer, ClientMessage, Hello, MAX_SERVER_MESSAGE_SIZE, PROTOCOL_VERSION, Ping,
    ServerMessage, Welcome, client_message, server_message,
};
use prost::Message as _;
use tokio::net::TcpStream;
use tokio::time::{Instant, MissedTickBehavior, interval, sleep_until, timeout};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::http::Uri;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async_with_config};

use crate::build::Builder;
use crate::claim::Claimer;
use crate::walk::Walker;

/// Time between inputs. The server runs 20 steps a second.
const STEP: Duration = Duration::from_millis(50);

/// A bot starts walking or building once no land has arrived for this long.
const SETTLED: Duration = Duration::from_secs(1);

/// Joins a game server, walks around, and reports round-trip delay and bandwidth. Exits
/// non-zero if a connection fails, a pong is missing or the server breaks the protocol.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Server to connect to; use wss:// for TLS
    #[arg(long, default_value = "ws://127.0.0.1:7000/play")]
    url: String,
    /// Seconds between pings
    #[arg(long, default_value = "1", value_name = "SECONDS", value_parser = positive_seconds)]
    interval: Duration,
    /// Seconds to run; the last ping is sent at the end
    #[arg(long, default_value = "10", value_name = "SECONDS", value_parser = positive_seconds)]
    duration: Duration,
    /// Seconds to wait for each pong, and for the connection to be ready
    #[arg(long, default_value = "10", value_name = "SECONDS", value_parser = positive_seconds)]
    pong_timeout: Duration,
    /// Number of players to join as
    #[arg(long, default_value = "1", value_parser = clap::value_parser!(u32).range(1..))]
    bots: u32,
    /// Dig and place blocks around the start instead of walking
    #[arg(long)]
    build: bool,
    /// Claim the plots that the bot comes to
    #[arg(long)]
    claim: bool,
    /// Allow this player to change what the bot claims
    #[arg(long, value_name = "NAME", requires = "claim")]
    allow: Option<String>,
    /// Read an invite code for each bot from the input, one on each line
    #[arg(long)]
    invite: bool,
}

fn positive_seconds(text: &str) -> Result<Duration, String> {
    let seconds: f64 = text.parse().map_err(|_| "not a number".to_string())?;
    match Duration::try_from_secs_f64(seconds) {
        Ok(duration) if !duration.is_zero() => Ok(duration),
        _ => Err("must be more than 0".to_string()),
    }
}

type Connection = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// What one bot measured. Traffic is the size of all messages, without the small overhead of
/// WebSocket, TLS and TCP.
#[derive(Default)]
struct Report {
    round_trips: Vec<Duration>,
    received: usize,
    sent: usize,
    /// Time and bytes received until the land around the bot had arrived.
    joining: (Duration, usize),
    /// Set once the bot walks or builds.
    walking: Option<Walking>,
    /// Items got and placed, if the bot builds.
    built: Option<(u32, u32)>,
}

struct Walking {
    since: Instant,
    /// Traffic before walking.
    received: usize,
    sent: usize,
    /// Set at the end.
    seconds: f64,
    meters: f64,
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = Arc::new(Args::parse());
    let mut lines = std::io::stdin().lines();
    let bots: Vec<_> = (1..=args.bots)
        .map(|number| {
            let code = args.invite.then(|| lines.next()?.ok()).flatten();
            tokio::spawn(run_bot(args.clone(), number, code.unwrap_or_default()))
        })
        .collect();
    let mut reports = Vec::new();
    let mut failed = false;
    for bot in bots {
        match bot.await {
            Ok(Some((report, succeeded))) => {
                reports.push(report);
                failed |= !succeeded;
            }
            Ok(None) | Err(_) => failed = true,
        }
    }
    if !reports.is_empty() {
        print_reports(&reports);
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// Plays as one bot and returns what it measured and whether it lasted to the end, or `None`
/// if it could not join. Prints the reason if it fails.
async fn run_bot(args: Arc<Args>, number: u32, invite_code: String) -> Option<(Report, bool)> {
    let name = format!("bot-{number}");
    let mut report = Report::default();
    let joining = connect(&args.url, &name, invite_code, &mut report);
    let (connection, welcome) = match timeout(args.pong_timeout, joining).await {
        Ok(Ok(joined)) => joined,
        Ok(Err(error)) => {
            eprintln!("{name} could not connect: {error}");
            return None;
        }
        Err(_) => {
            eprintln!(
                "{name} could not connect: no welcome within {:?}",
                args.pong_timeout
            );
            return None;
        }
    };
    let connected = Instant::now();
    println!("{name} connected to {}", args.url);

    let mut walker = Walker::new(number);
    let mut builder = match args
        .build
        .then(|| Builder::new(number, &welcome))
        .transpose()
    {
        Ok(builder) => builder,
        Err(error) => {
            eprintln!("{name} cannot use the welcome: {error}");
            return None;
        }
    };
    let mut claimer = (args.claim).then(|| Claimer::new(name.clone()));
    let result = play(
        &args,
        connection,
        &mut walker,
        builder.as_mut(),
        claimer.as_mut(),
        &mut report,
    )
    .await;
    report.built = builder.map(|builder| (builder.got, builder.placed));
    let elapsed = connected.elapsed().as_secs_f64();
    if let Some(walking) = &mut report.walking {
        walking.seconds = walking.since.elapsed().as_secs_f64();
        walking.meters = walker.meters();
    }
    let succeeded = result.is_ok();
    match result {
        Ok(()) => {
            println!("{name} had no disconnect in {elapsed:.1} s");
        }
        Err(error) => {
            eprintln!("{name} failed after {elapsed:.1} s: {error}");
        }
    }
    Some((report, succeeded))
}

/// Prints all round trips together, and the average traffic of one player.
fn print_reports(reports: &[Report]) {
    let mut round_trips: Vec<_> = (reports.iter())
        .flat_map(|report| report.round_trips.iter().copied())
        .collect();
    round_trips.sort_unstable();
    if let (Some(median), Some(p99)) = (percentile(&round_trips, 50), percentile(&round_trips, 99))
    {
        println!(
            "{} pongs, round trip median {:.2} ms, p99 {:.2} ms",
            round_trips.len(),
            median.as_secs_f64() * 1000.0,
            p99.as_secs_f64() * 1000.0
        );
    }
    let joining = |value: fn(&Report) -> f64| average(reports.iter().map(value));
    println!(
        "joining, per player: received {:.0} kB in {:.1} s",
        joining(|report| report.joining.1 as f64 / 1000.0),
        joining(|report| report.joining.0.as_secs_f64()),
    );
    let built = reports.iter().filter_map(|report| report.built);
    if let Some((got, placed)) = built.reduce(|a, b| (a.0 + b.0, a.1 + b.1)) {
        println!("building, all players: got {got} items, placed {placed} blocks");
    }
    let walks: Vec<_> = (reports.iter())
        .filter_map(|report| Some((report, report.walking.as_ref()?)))
        .collect();
    if walks.is_empty() {
        println!("walking: not started");
        return;
    }
    let walking = |value: fn(&Report, &Walking) -> f64| {
        average(walks.iter().map(|(report, walking)| value(report, walking)))
    };
    println!(
        "walking, per player: received {:.1} kB/s, sent {:.1} kB/s, went {:.0} m in {:.1} s",
        walking(|report, walking| {
            (report.received - walking.received) as f64 / 1000.0 / walking.seconds
        }),
        walking(|report, walking| (report.sent - walking.sent) as f64 / 1000.0 / walking.seconds),
        walking(|_, walking| walking.meters),
        walking(|_, walking| walking.seconds),
    );
}

fn average(values: impl ExactSizeIterator<Item = f64>) -> f64 {
    let count = values.len() as f64;
    values.sum::<f64>() / count
}

/// Connects, says hello and waits for the welcome.
async fn connect(
    url: &str,
    name: &str,
    invite_code: String,
    report: &mut Report,
) -> Result<(Connection, Welcome), Box<dyn Error + Send + Sync>> {
    let uri: Uri = url.parse()?;
    let is_safe = uri.scheme_str() == Some("wss") || uri.host().is_some_and(is_this_computer);
    if !invite_code.is_empty() && !is_safe {
        return Err("an invite code needs wss://".into());
    }
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_SERVER_MESSAGE_SIZE))
        .max_frame_size(Some(MAX_SERVER_MESSAGE_SIZE));
    // No keepalive: it would hide whether a host cuts idle connections.
    let disable_nagle = true;
    let (mut connection, _) = connect_async_with_config(url, Some(config), disable_nagle).await?;
    let hello = client_message::Message::Hello(Hello {
        protocol_version: PROTOCOL_VERSION,
        name: name.to_owned(),
        invite_code,
        token: String::new(),
    });
    send(&mut connection, hello, report).await?;
    match next_message(&mut connection, report).await? {
        server_message::Message::Welcome(welcome) => Ok((connection, welcome)),
        other => Err(format!("expected welcome, got {other:?}").into()),
    }
}

/// Pings at the start, at every interval and at the end, and collects round-trip times. In
/// between it sends an input every step, and walks or builds once the land around it has arrived.
async fn play(
    args: &Args,
    mut connection: Connection,
    walker: &mut Walker,
    mut builder: Option<&mut Builder>,
    mut claimer: Option<&mut Claimer>,
    report: &mut Report,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    use server_message::Message;

    let start = Instant::now();
    let end = start + args.duration;
    let mut next_ping = Some(start);
    let mut next_id = 0;
    // Pings without a pong yet, oldest first.
    let mut waiting: VecDeque<(u64, Instant)> = VecDeque::new();
    let mut steps = interval(STEP);
    // Keeps to 20 inputs a second on average.
    steps.set_missed_tick_behavior(MissedTickBehavior::Burst);
    let mut last_land = start;
    let mut columns = HashSet::new();
    if let Some(name) = args.allow.clone() {
        let allow = AllowPlayer {
            name,
            allowed: true,
        };
        let allow = client_message::Message::AllowPlayer(allow);
        send(&mut connection, allow, report).await?;
    }

    while next_ping.is_some() || !waiting.is_empty() {
        let deadline = waiting.front().map(|(_, sent)| *sent + args.pong_timeout);
        tokio::select! {
            // Read first, so a pong that has arrived is never counted as late.
            biased;
            message = next_message(&mut connection, report) => match message? {
                Message::Pong(pong) => match waiting.pop_front() {
                    Some((id, sent)) if pong.id == id => report.round_trips.push(sent.elapsed()),
                    oldest => {
                        let expected = oldest.map(|(id, _)| id);
                        return Err(format!("got {pong:?}, expected pong {expected:?}").into());
                    }
                },
                Message::Positions(positions) => {
                    walker.update(&positions);
                    if let Some(builder) = &mut builder {
                        builder.update(&positions);
                    }
                    if let Some(claimer) = &mut claimer {
                        claimer.update(&positions);
                    }
                }
                Message::ChunkColumn(column) => {
                    if !columns.insert((column.x, column.z)) {
                        return Err(format!("got column {}, {} twice", column.x, column.z).into());
                    }
                    if report.walking.is_none() {
                        last_land = Instant::now();
                        report.joining = (last_land - start, report.received);
                    }
                    if let Some(builder) = &mut builder {
                        builder.insert(&column)?;
                    }
                }
                Message::DropColumns(dropped) => for column in dropped.columns {
                    if !columns.remove(&(column.x, column.z)) {
                        let (x, z) = (column.x, column.z);
                        return Err(format!("told to drop column {x}, {z} without having it").into());
                    }
                    if let Some(builder) = &mut builder {
                        builder.remove(column.x, column.z);
                    }
                },
                Message::ChangedBlocks(changed) => for block in changed.blocks {
                    let at = block.position.unwrap_or_default();
                    let pos = BlockPos::new(at.x, at.y, at.z).ok_or("a block outside the world")?;
                    let chunk = pos.chunk();
                    if !columns.contains(&(chunk.x() as i32, chunk.z() as i32)) {
                        return Err(format!("told to change {at:?} without having it").into());
                    }
                    if let Some(builder) = &mut builder {
                        builder.change(pos, &block)?;
                    }
                },
                Message::Inventory(inventory) => if let Some(builder) = &mut builder {
                    builder.carry(inventory);
                },
                Message::Estates(estates) => if let Some(claimer) = &claimer {
                    claimer.estates(&estates);
                },
                Message::Refused(refused) => if let Some(claimer) = &claimer {
                    claimer.refused(&refused);
                },
                Message::PlayerList(_) | Message::Animals(_) => {}
                Message::Welcome(_) => return Err("welcomed twice".into()),
                Message::StorageContents(_)
                | Message::StorageClosed(_) => return Err("an answer without a request".into()),
            },
            () = sleep_until(deadline.unwrap_or(end)), if deadline.is_some() => {
                return Err(format!("no pong within {:?}", args.pong_timeout).into());
            }
            () = sleep_until(next_ping.unwrap_or(end)), if next_ping.is_some() => {
                waiting.push_back((next_id, Instant::now()));
                let ping = client_message::Message::Ping(Ping { id: next_id });
                send(&mut connection, ping, report).await?;
                next_id += 1;
                next_ping = next_ping
                    .filter(|at| *at < end)
                    .map(|at| end.min(at + args.interval));
            }
            _ = steps.tick() => {
                if report.walking.is_none() && last_land.elapsed() >= SETTLED {
                    report.walking = Some(Walking {
                        since: Instant::now(),
                        received: report.received,
                        sent: report.sent,
                        seconds: 0.0,
                        meters: 0.0,
                    });
                    if builder.is_none() {
                        walker.start();
                    }
                }
                let mut input = walker.next_input();
                if let Some(builder) = &mut builder
                    && report.walking.is_some()
                {
                    builder.act(&mut input);
                }
                if let Some(claimer) = &mut claimer
                    && report.walking.is_some()
                {
                    claimer.act(&mut input);
                }
                let input = client_message::Message::Input(input);
                send(&mut connection, input, report).await?;
            }
        }
    }
    Ok(())
}

async fn next_message(
    connection: &mut Connection,
    report: &mut Report,
) -> Result<server_message::Message, Box<dyn Error + Send + Sync>> {
    while let Some(frame) = connection.next().await {
        match frame? {
            Message::Binary(bytes) => {
                report.received += bytes.len();
                let message = ServerMessage::decode(bytes)?.message;
                return Ok(message.ok_or("empty or unknown message")?);
            }
            Message::Text(_) => return Err("got text instead of a binary message".into()),
            Message::Close(Some(close)) => {
                let code = u16::from(close.code);
                return Err(
                    format!("the server closed the stream: {code} {}", close.reason).into(),
                );
            }
            Message::Close(None) => break,
            // The library answers these while reading on.
            Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {}
        }
    }
    Err("the server closed the stream".into())
}

async fn send(
    connection: &mut Connection,
    message: client_message::Message,
    report: &mut Report,
) -> Result<(), tokio_tungstenite::tungstenite::Error> {
    let message = ClientMessage {
        message: Some(message),
    };
    let bytes = message.encode_to_vec();
    report.sent += bytes.len();
    connection.send(Message::Binary(bytes.into())).await
}

/// Nearest-rank percentile of sorted times.
fn percentile(sorted: &[Duration], percent: usize) -> Option<Duration> {
    let rank = (sorted.len() * percent).div_ceil(100);
    sorted.get(rank.checked_sub(1)?).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_code_is_sent_only_encrypted_or_to_this_computer() {
        // Nothing answers at either address.
        for (url, refused) in [
            ("ws://game.invalid/play", true),
            ("ws://127.0.0.1:1/", false),
        ] {
            let joining = connect(url, "bot-1", "CODE".to_owned(), &mut Report::default()).await;
            let error = joining.err().unwrap().to_string();
            assert_eq!(error == "an invite code needs wss://", refused, "{error}");
        }
    }

    #[test]
    fn percentiles_use_nearest_rank() {
        let times: Vec<_> = (1..=200).map(Duration::from_millis).collect();
        assert_eq!(percentile(&times, 50), Some(Duration::from_millis(100)));
        assert_eq!(percentile(&times, 99), Some(Duration::from_millis(198)));
        assert_eq!(percentile(&times[..1], 99), Some(Duration::from_millis(1)));
        assert_eq!(percentile(&[], 50), None);
    }
}
