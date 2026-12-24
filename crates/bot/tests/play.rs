//! Runs the bot program against servers on localhost.

use std::process::{Command, Output};

use game_proto::game_server::{Game, GameServer};
use game_proto::{ClientMessage, ServerMessage, Welcome, server_message};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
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
