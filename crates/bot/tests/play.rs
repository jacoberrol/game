//! Runs the bot program against servers on localhost.

use std::io::Write;
use std::process::{Command, Output};
use std::sync::Arc;

use game_proto::game_server::{Game, GameServer};
use game_proto::{ClientMessage, ServerMessage, Welcome, server_message};
use rcgen::{CertifiedKey, KeyPair};
use tempfile::NamedTempFile;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::crypto::ring;
use tokio_rustls::rustls::pki_types::PrivateKeyDer;
use tokio_stream::wrappers::ReceiverStream;
use tonic::transport::Server;
use tonic::transport::server::TcpIncoming;
use tonic::{Request, Response, Status, Streaming};

async fn listen() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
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

/// Welcomes the player and never answers a ping.
struct SilentServer {
    /// End the stream after the welcome instead of leaving it open.
    hang_up: bool,
}

#[tonic::async_trait]
impl Game for SilentServer {
    type PlayStream = ReceiverStream<Result<ServerMessage, Status>>;

    async fn play(
        &self,
        request: Request<Streaming<ClientMessage>>,
    ) -> Result<Response<Self::PlayStream>, Status> {
        let hang_up = self.hang_up;
        let (outbound, receiver) = mpsc::channel(1);
        tokio::spawn(async move {
            let welcome = ServerMessage {
                message: Some(server_message::Message::Welcome(Welcome {})),
            };
            outbound.send(Ok(welcome)).await.unwrap();
            let mut inbound = request.into_inner();
            while !hang_up && let Ok(Some(_)) = inbound.message().await {}
        });
        Ok(Response::new(ReceiverStream::new(receiver)))
    }
}

async fn start_silent_server(hang_up: bool) -> String {
    let (listener, url) = listen().await;
    tokio::spawn(
        Server::builder()
            .add_service(GameServer::new(SilentServer { hang_up }))
            .serve_with_incoming(TcpIncoming::from(listener)),
    );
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
    tokio::spawn(game_server::serve(server_listener));

    let key = PrivateKeyDer::try_from(certificate.signing_key.serialize_der()).unwrap();
    // Deprecated for lacking post-quantum key exchange, but it is what `tls-ring` gives the bot.
    #[expect(deprecated)]
    let provider = ring::default_provider();
    let mut config = ServerConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![certificate.cert.der().clone()], key)
        .unwrap();
    config.alpn_protocols = vec![b"h2".to_vec()];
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
    format!("https://localhost:{port}")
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
    tokio::spawn(game_server::serve(listener));

    let output = run_bot(&url, &["--interval", "0.1", "--duration", "0.25"]);

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{output:?}");
    // At 0, 0.1 and 0.2 seconds, and at the end.
    assert!(stdout.contains("4 pongs, round trip median "), "{stdout}");
    assert!(stdout.contains("p99 "), "{stdout}");
}

#[tokio::test(flavor = "multi_thread")]
async fn fails_when_a_pong_is_missing() {
    let url = start_silent_server(false).await;

    let output = run_bot(&url, &["--duration", "0.1", "--pong-timeout", "0.5"]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(stderr.contains("no pong within 500ms"), "{stderr}");
}

#[tokio::test(flavor = "multi_thread")]
async fn fails_with_the_time_when_the_stream_ends() {
    let url = start_silent_server(true).await;

    let output = run_bot(&url, &["--duration", "30"]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(stderr.contains("failed after 0."), "{stderr}");
    assert!(stderr.contains("the server closed the stream"), "{stderr}");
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
        stderr.contains("could not connect: transport error: invalid peer certificate"),
        "{stderr}"
    );
}
