//! The game server's network side.

use game_proto::game_server::{Game, GameServer};
use game_proto::{
    ClientMessage, PROTOCOL_VERSION, Pong, ServerMessage, Welcome, client_message, server_message,
};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tonic::transport::Server;
use tonic::transport::server::TcpIncoming;
use tonic::{Request, Response, Status, Streaming};

/// Messages waiting for one player before the server stops reading from them.
const OUTBOUND_QUEUE: usize = 64;

/// Serves players on `listener` until it fails.
pub async fn serve(listener: TcpListener) -> Result<(), tonic::transport::Error> {
    // No keepalive: we are still measuring whether hosts cut idle connections.
    Server::builder()
        .add_service(GameServer::new(GameService))
        .serve_with_incoming(TcpIncoming::from(listener).with_nodelay(Some(true)))
        .await
}

struct GameService;

#[tonic::async_trait]
impl Game for GameService {
    type PlayStream = ReceiverStream<Result<ServerMessage, Status>>;

    async fn play(
        &self,
        request: Request<Streaming<ClientMessage>>,
    ) -> Result<Response<Self::PlayStream>, Status> {
        let (outbound, receiver) = mpsc::channel(OUTBOUND_QUEUE);
        tokio::spawn(async move {
            if let Err(status) = run_player(request.into_inner(), &outbound).await {
                // Fails only if the player is already gone.
                let _ = outbound.send(Err(status)).await;
            }
        });
        Ok(Response::new(ReceiverStream::new(receiver)))
    }
}

/// Handles one player's stream until the player leaves or breaks the protocol.
async fn run_player(
    mut inbound: Streaming<ClientMessage>,
    outbound: &mpsc::Sender<Result<ServerMessage, Status>>,
) -> Result<(), Status> {
    use client_message::Message;

    let Some(first) = inbound.message().await? else {
        return Ok(());
    };
    let Some(Message::Hello(hello)) = first.message else {
        return Err(Status::invalid_argument("the first message must be hello"));
    };
    if hello.protocol_version != PROTOCOL_VERSION {
        return Err(Status::failed_precondition(format!(
            "server uses protocol version {PROTOCOL_VERSION}, client uses {}",
            hello.protocol_version
        )));
    }

    let mut reply = server_message::Message::Welcome(Welcome {});
    loop {
        let message = ServerMessage {
            message: Some(reply),
        };
        if outbound.send(Ok(message)).await.is_err() {
            return Ok(());
        }
        let Some(next) = inbound.message().await? else {
            return Ok(());
        };
        reply = match next.message {
            Some(Message::Ping(ping)) => server_message::Message::Pong(Pong { id: ping.id }),
            Some(Message::Hello(_)) => return Err(Status::invalid_argument("hello sent twice")),
            None => return Err(Status::invalid_argument("empty or unknown message")),
        };
    }
}
