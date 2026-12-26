//! Runs the bot program against servers on localhost.

use std::io::Write;
use std::process::{Command, Output};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use game_proto::{ServerMessage, Welcome, server_message};
use game_server::{Config, WorldFile};
use prost::Message as _;
use rcgen::{CertifiedKey, KeyPair};
use tempfile::NamedTempFile;
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::crypto::ring;
use tokio_rustls::rustls::pki_types::PrivateKeyDer;
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

async fn listen() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/play", listener.local_addr().unwrap());
    (listener, url)
}

/// Blocks the calling thread, so tests need a multi-threaded runtime for their server.
fn run_bot(url: &str, options: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_game-bot"))
        .args(["--url", url])
        .args(options)
        .output()
        .unwrap()
}

/// Starts a server that welcomes one player and never answers a ping. It closes the
/// connection with `hang_up` after the welcome, or leaves it open.
async fn start_silent_server(hang_up: Option<CloseFrame>) -> String {
    let (listener, url) = listen().await;
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut player = accept_async(stream).await.unwrap();
        let welcome = ServerMessage {
            message: Some(server_message::Message::Welcome(Welcome::default())),
        };
        let welcome = Message::Binary(welcome.encode_to_vec().into());
        player.send(welcome).await.unwrap();
        if hang_up.is_some() {
            player.close(hang_up).await.unwrap();
        }
        while let Some(Ok(_)) = player.next().await {}
    });
    url
}

/// A new self-signed certificate for localhost, with its key.
fn new_certificate() -> CertifiedKey<KeyPair> {
    rcgen::generate_simple_self_signed(["localhost".to_string()]).unwrap()
}

/// Runs the real server behind a TLS endpoint that presents `certificate`.
async fn start_tls_server(certificate: &CertifiedKey<KeyPair>) -> String {
    let (server_listener, _) = listen().await;
    let server = server_listener.local_addr().unwrap();
    tokio::spawn(game_server::serve(server_listener, Config::default()));

    let key = PrivateKeyDer::try_from(certificate.signing_key.serialize_der()).unwrap();
    // Deprecated for lacking post-quantum key exchange, but it is what the `ring` feature gives the bot.
    #[expect(deprecated)]
    let provider = ring::default_provider();
    let config = ServerConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![certificate.cert.der().clone()], key)
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));

    let (listener, _) = listen().await;
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            // Fails when the bot rejects the certificate.
            let Ok(mut player) = acceptor.accept(stream).await else {
                continue;
            };
            let mut upstream = TcpStream::connect(server).await.unwrap();
            // Fails if the bot leaves without a TLS goodbye.
            let _ = tokio::io::copy_bidirectional(&mut player, &mut upstream).await;
        }
    });
    format!("wss://localhost:{port}/play")
}

/// Runs the bot with `trusted` as the only certificate it trusts.
fn run_bot_trusting(trusted: &CertifiedKey<KeyPair>, url: &str) -> Output {
    let mut file = NamedTempFile::new().unwrap();
    file.write_all(trusted.cert.pem().as_bytes()).unwrap();
    Command::new(env!("CARGO_BIN_EXE_game-bot"))
        .args(["--url", url, "--duration", "0.1"])
        .env("SSL_CERT_FILE", file.path())
        .env_remove("SSL_CERT_DIR")
        .output()
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn reports_round_trips_with_the_real_server() {
    let (listener, url) = listen().await;
    tokio::spawn(game_server::serve(listener, Config::default()));

    let output = run_bot(&url, &["--interval", "0.1", "--duration", "0.25"]);

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{output:?}");
    // At 0, 0.1 and 0.2 seconds, and at the end.
    assert!(stdout.contains("4 pongs, round trip median "), "{stdout}");
    assert!(stdout.contains("p99 "), "{stdout}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bot_claims_land_and_prints_the_answers() {
    let (listener, url) = listen().await;
    tokio::spawn(game_server::serve(listener, Config::default()));

    // It gets no further than the land around the start in this time, and nobody else was here.
    let output = run_bot(&url, &["--duration", "6", "--claim", "--allow", "nobody"]);

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{output:?}");
    for answer in ["REFUSAL_UNKNOWN_PLAYER", "REFUSAL_PLOT_NEAR_SPAWN"] {
        assert!(stdout.contains(answer), "{stdout}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn fails_when_a_pong_is_missing() {
    let url = start_silent_server(None).await;

    let output = run_bot(&url, &["--duration", "0.1", "--pong-timeout", "0.5"]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(stderr.contains("no pong within 500ms"), "{stderr}");
}

#[tokio::test(flavor = "multi_thread")]
async fn fails_with_the_time_when_the_stream_ends() {
    let url = start_silent_server(Some(CloseFrame {
        code: CloseCode::Restart,
        reason: "restarting".into(),
    }))
    .await;

    let output = run_bot(&url, &["--duration", "30"]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(stderr.contains("failed after 0."), "{stderr}");
    assert!(
        stderr.contains("the server closed the stream: 1012 restarting"),
        "{stderr}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn plays_over_tls() {
    let certificate = new_certificate();
    let url = start_tls_server(&certificate).await;

    let output = run_bot_trusting(&certificate, &url);

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{output:?}");
    assert!(stdout.contains("2 pongs, round trip median "), "{stdout}");
}

#[tokio::test(flavor = "multi_thread")]
async fn rejects_an_untrusted_certificate() {
    let url = start_tls_server(&new_certificate()).await;

    let output = run_bot_trusting(&new_certificate(), &url);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        stderr.contains("could not connect: IO error: invalid peer certificate"),
        "{stderr}"
    );
}

/// The number right after `label` in the bot's output.
fn number_after(stdout: &str, label: &str) -> f64 {
    let (_, rest) = (stdout.split_once(label)).unwrap_or_else(|| panic!("{label}: {stdout}"));
    rest.split_whitespace().next().unwrap().parse().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn twenty_bots_get_the_land_and_walk() {
    let (listener, url) = listen().await;
    tokio::spawn(game_server::serve(listener, Config::default()));

    let output = run_bot(&url, &["--bots", "20", "--duration", "6"]);

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(stdout.matches("no disconnect").count(), 20, "{stdout}");
    assert!(stdout.contains("140 pongs"), "{stdout}");
    // Much more than the welcome and positions alone.
    let joining = number_after(&stdout, "joining, per player: received ");
    assert!(joining > 500.0, "{stdout}");
    assert!(number_after(&stdout, " went ") > 1.0, "{stdout}");
}

/// Checks the time limit of a step, so it needs a release build and a quiet computer:
/// `cargo test --release -p game-bot --test play -- --ignored --nocapture --test-threads 1`
#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes 30 seconds and measures time"]
async fn twenty_walking_bots_keep_every_step_short() {
    measure_steps(&[]).await;
}

/// Like the test above.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes 30 seconds and measures time"]
async fn twenty_building_bots_keep_every_step_short() {
    measure_steps(&["--build"]).await;
}

/// Runs 20 bots on a world that is saved.
async fn measure_steps(options: &[&str]) {
    let folder = tempfile::TempDir::new().unwrap();
    let world = WorldFile::open(&folder.path().join("world.db"), None).unwrap();
    let (listener, url) = listen().await;
    let (sender, step_times) = mpsc::channel();
    let config = Config {
        world: Some(world),
        step_times: Some(sender),
        ..Config::default()
    };
    tokio::spawn(game_server::serve(listener, config));

    // Joining takes a few seconds, and then they are busy for at least 30.
    let output = run_bot(
        &url,
        &[&["--bots", "20", "--duration", "36"], options].concat(),
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut times: Vec<_> = step_times.try_iter().collect();
    times.sort_unstable();
    let slowest = times[times.len() - 1];
    let p99 = times[times.len() * 99 / 100];
    println!("{stdout}");
    println!(
        "{} steps, slowest {slowest:.2?}, p99 {p99:.2?}",
        times.len()
    );
    assert!(output.status.success(), "{output:?}");
    let (_, walked) = stdout.split_once(" m in ").unwrap();
    assert!(number_after(walked, "") >= 30.0, "{stdout}");
    assert!(times.len() >= 36 * 19, "the simulation fell behind");
    assert!(slowest < Duration::from_millis(50), "{slowest:?}");
}
