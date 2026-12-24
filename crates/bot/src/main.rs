//! Headless client that measures round-trip delay and reports disconnects.

use std::collections::VecDeque;
use std::error::Error;
use std::process::ExitCode;
use std::time::Duration;

use clap::Parser;
use futures_util::{SinkExt, StreamExt};
use game_proto::{
    ClientMessage, Hello, MAX_SERVER_MESSAGE_SIZE, PROTOCOL_VERSION, Ping, ServerMessage,
    client_message, server_message,
};
use prost::Message as _;
use tokio::net::TcpStream;
use tokio::time::{Instant, sleep_until, timeout};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async_with_config};

/// Pings a game server and reports round-trip delay. Exits non-zero if the connection fails or
/// a pong is missing.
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
}

fn positive_seconds(text: &str) -> Result<Duration, String> {
    let seconds: f64 = text.parse().map_err(|_| "not a number".to_string())?;
    match Duration::try_from_secs_f64(seconds) {
        Ok(duration) if !duration.is_zero() => Ok(duration),
        _ => Err("must be more than 0".to_string()),
    }
}

type Connection = WebSocketStream<MaybeTlsStream<TcpStream>>;

#[tokio::main]
async fn main() -> ExitCode {
    let args = Args::parse();

    let connection = match timeout(args.pong_timeout, connect(&args.url)).await {
        Ok(Ok(connection)) => connection,
        Ok(Err(error)) => {
            eprintln!("could not connect: {error}");
            return ExitCode::FAILURE;
        }
        Err(_) => {
            eprintln!(
                "could not connect: no welcome within {:?}",
                args.pong_timeout
            );
            return ExitCode::FAILURE;
        }
    };
    let connected = Instant::now();
    println!("connected to {}", args.url);

    let mut round_trips = Vec::new();
    let result = ping(&args, connection, &mut round_trips).await;
    let elapsed = connected.elapsed().as_secs_f64();

    round_trips.sort_unstable();
    match (percentile(&round_trips, 50), percentile(&round_trips, 99)) {
        (Some(median), Some(p99)) => println!(
            "{} pongs, round trip median {:.2} ms, p99 {:.2} ms",
            round_trips.len(),
            median.as_secs_f64() * 1000.0,
            p99.as_secs_f64() * 1000.0
        ),
        _ => println!("0 pongs"),
    }
    match result {
        Ok(()) => {
            println!("no disconnect in {elapsed:.1} s");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("failed after {elapsed:.1} s: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Connects, says hello and waits for the welcome.
async fn connect(url: &str) -> Result<Connection, Box<dyn Error>> {
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_SERVER_MESSAGE_SIZE))
        .max_frame_size(Some(MAX_SERVER_MESSAGE_SIZE));
    // No keepalive: it would hide whether a host cuts idle connections.
    let disable_nagle = true;
    let (mut connection, _) = connect_async_with_config(url, Some(config), disable_nagle).await?;
    connection
        .send(client_frame(client_message::Message::Hello(Hello {
            protocol_version: PROTOCOL_VERSION,
        })))
        .await?;
    match next_message(&mut connection).await? {
        server_message::Message::Welcome(_) => Ok(connection),
        other => Err(format!("expected welcome, got {other:?}").into()),
    }
}

/// Pings at the start, at every interval and at the end, and collects round-trip times.
async fn ping(
    args: &Args,
    mut connection: Connection,
    round_trips: &mut Vec<Duration>,
) -> Result<(), Box<dyn Error>> {
    let start = Instant::now();
    let end = start + args.duration;
    let mut next_ping = Some(start);
    let mut next_id = 0;
    // Pings without a pong yet, oldest first.
    let mut waiting: VecDeque<(u64, Instant)> = VecDeque::new();

    while next_ping.is_some() || !waiting.is_empty() {
        let deadline = waiting.front().map(|(_, sent)| *sent + args.pong_timeout);
        tokio::select! {
            // Read first, so a pong that has arrived is never counted as late.
            biased;
            message = next_message(&mut connection) => match (message?, waiting.pop_front()) {
                (server_message::Message::Pong(pong), Some((id, sent))) if pong.id == id => {
                    round_trips.push(sent.elapsed());
                }
                (other, oldest) => {
                    let expected = oldest.map(|(id, _)| id);
                    return Err(format!("got {other:?}, expected pong {expected:?}").into());
                }
            },
            () = sleep_until(deadline.unwrap_or(end)), if deadline.is_some() => {
                return Err(format!("no pong within {:?}", args.pong_timeout).into());
            }
            () = sleep_until(next_ping.unwrap_or(end)), if next_ping.is_some() => {
                waiting.push_back((next_id, Instant::now()));
                let ping = client_message::Message::Ping(Ping { id: next_id });
                connection.send(client_frame(ping)).await?;
                next_id += 1;
                next_ping = next_ping
                    .filter(|at| *at < end)
                    .map(|at| end.min(at + args.interval));
            }
        }
    }
    Ok(())
}

async fn next_message(
    connection: &mut Connection,
) -> Result<server_message::Message, Box<dyn Error>> {
    while let Some(frame) = connection.next().await {
        match frame? {
            Message::Binary(bytes) => {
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

fn client_frame(message: client_message::Message) -> Message {
    let message = ClientMessage {
        message: Some(message),
    };
    Message::Binary(message.encode_to_vec().into())
}

/// Nearest-rank percentile of sorted times.
fn percentile(sorted: &[Duration], percent: usize) -> Option<Duration> {
    let rank = (sorted.len() * percent).div_ceil(100);
    sorted.get(rank.checked_sub(1)?).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_use_nearest_rank() {
        let times: Vec<_> = (1..=200).map(Duration::from_millis).collect();
        assert_eq!(percentile(&times, 50), Some(Duration::from_millis(100)));
        assert_eq!(percentile(&times, 99), Some(Duration::from_millis(198)));
        assert_eq!(percentile(&times[..1], 99), Some(Duration::from_millis(1)));
        assert_eq!(percentile(&[], 50), None);
    }
}
