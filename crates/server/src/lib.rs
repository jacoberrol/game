//! The game server's network side.

use std::io;
use std::pin::pin;
use std::time::Duration;

use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use game_proto::{
    ClientMessage, MAX_CLIENT_MESSAGE_SIZE, MAX_SERVER_MESSAGE_SIZE, PROTOCOL_VERSION, Pong,
    ServerMessage, Welcome, client_message, server_message,
};
use prost::Message as _;
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tokio_tungstenite::tungstenite::{Error, Message};
use tokio_tungstenite::{WebSocketStream, accept_hdr_async_with_config};

/// Messages waiting for one player before the server stops reading from them.
const OUTBOUND_QUEUE: usize = 64;

/// How long a refused player has to receive the reason.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);

type Socket = WebSocketStream<TcpStream>;

/// Serves players on `listener` until it fails.
pub async fn serve(listener: TcpListener) -> io::Result<()> {
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                tokio::spawn(handle_connection(stream));
            }
            // The connection failed before it was accepted; the listener still works.
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::ConnectionAborted
                        | io::ErrorKind::ConnectionReset
                        | io::ErrorKind::BrokenPipe
                        | io::ErrorKind::Interrupted
                        | io::ErrorKind::TimedOut
                ) => {}
            Err(error) => return Err(error),
        }
    }
}

async fn handle_connection(stream: TcpStream) {
    // Only costs delay if it fails.
    let _ = stream.set_nodelay(true);
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_CLIENT_MESSAGE_SIZE))
        .max_frame_size(Some(MAX_CLIENT_MESSAGE_SIZE))
        // Bounds the automatic replies to a player who sends pings and never reads.
        .max_write_buffer_size(2 * MAX_SERVER_MESSAGE_SIZE);
    // No keepalive: we are still measuring whether hosts cut idle connections.
    let Ok(socket) = accept_hdr_async_with_config(stream, check_path, Some(config)).await else {
        return;
    };

    let (sink, mut inbound) = socket.split();
    let (outbound, queue) = mpsc::channel(OUTBOUND_QUEUE);
    let mut writing = pin!(write_messages(sink, queue));
    let result = tokio::select! {
        biased;
        result = run_player(&mut inbound, outbound) => result,
        // The connection failed.
        _ = &mut writing => return,
    };
    if let Err(refusal) = result {
        // Nothing to do if this fails or takes too long: the connection is dropped anyway.
        let _ = timeout(CLOSE_TIMEOUT, async {
            // Finish sending the replies from before the refusal.
            let sink = writing.await;
            refuse(sink, inbound, refusal).await
        })
        .await;
    }
}

fn check_path(request: &Request, response: Response) -> Result<Response, ErrorResponse> {
    if request.uri().path() == "/play" {
        return Ok(response);
    }
    let mut not_found = ErrorResponse::new(None);
    *not_found.status_mut() = StatusCode::NOT_FOUND;
    Err(not_found)
}

/// Sends queued messages until the queue closes or the connection fails.
async fn write_messages(
    mut sink: SplitSink<Socket, Message>,
    mut queue: mpsc::Receiver<ServerMessage>,
) -> SplitSink<Socket, Message> {
    while let Some(message) = queue.recv().await {
        let frame = Message::Binary(message.encode_to_vec().into());
        if sink.send(frame).await.is_err() {
            break;
        }
    }
    sink
}

/// Tells the player why the server is closing the connection.
async fn refuse(
    mut sink: SplitSink<Socket, Message>,
    inbound: SplitStream<Socket>,
    reason: CloseFrame,
) -> Result<(), Error> {
    sink.send(Message::Close(Some(reason))).await?;
    let Ok(mut socket) = sink.reunite(inbound) else {
        unreachable!("both halves come from the same socket");
    };
    // Closing with unread data resets the connection, and the player could lose the reason.
    let stream = socket.get_mut();
    stream.shutdown().await?;
    tokio::io::copy(stream, &mut tokio::io::sink()).await?;
    Ok(())
}

/// Handles one player's messages until the player leaves, or returns why to refuse them.
async fn run_player(
    inbound: &mut SplitStream<Socket>,
    outbound: mpsc::Sender<ServerMessage>,
) -> Result<(), CloseFrame> {
    use client_message::Message;

    let Some(first) = next_message(inbound).await? else {
        return Ok(());
    };
    let Some(Message::Hello(hello)) = first.message else {
        return Err(broken_rule("the first message must be hello"));
    };
    if hello.protocol_version != PROTOCOL_VERSION {
        return Err(broken_rule(format!(
            "server uses protocol version {PROTOCOL_VERSION}, client uses {}",
            hello.protocol_version
        )));
    }

    let mut reply = server_message::Message::Welcome(Welcome {});
    loop {
        let message = ServerMessage {
            message: Some(reply),
        };
        if outbound.send(message).await.is_err() {
            return Ok(());
        }
        let Some(next) = next_message(inbound).await? else {
            return Ok(());
        };
        reply = match next.message {
            Some(Message::Ping(ping)) => server_message::Message::Pong(Pong { id: ping.id }),
            Some(Message::Hello(_)) => return Err(broken_rule("hello sent twice")),
            None => return Err(broken_rule("empty or unknown message")),
        };
    }
}

/// The player's next message, or `None` once the connection has ended.
async fn next_message(
    inbound: &mut SplitStream<Socket>,
) -> Result<Option<ClientMessage>, CloseFrame> {
    while let Some(frame) = inbound.next().await {
        match frame {
            Ok(Message::Binary(bytes)) => {
                return match ClientMessage::decode(bytes) {
                    Ok(message) => Ok(Some(message)),
                    Err(_) => Err(refusal(CloseCode::Invalid, "undecodable message")),
                };
            }
            // Only text has to be UTF-8.
            Ok(Message::Text(_)) | Err(Error::Utf8(_)) => {
                return Err(refusal(
                    CloseCode::Unsupported,
                    "messages must be binary, not text",
                ));
            }
            Err(Error::Capacity(_)) => {
                return Err(refusal(
                    CloseCode::Size,
                    format!("message larger than {MAX_CLIENT_MESSAGE_SIZE} bytes"),
                ));
            }
            // The library answers these while reading on.
            Ok(Message::Ping(_) | Message::Pong(_) | Message::Close(_) | Message::Frame(_)) => {}
            Err(_) => return Ok(None),
        }
    }
    Ok(None)
}

fn broken_rule(reason: impl Into<String>) -> CloseFrame {
    refusal(CloseCode::Policy, reason)
}

fn refusal(code: CloseCode, reason: impl Into<String>) -> CloseFrame {
    CloseFrame {
        code,
        reason: reason.into().into(),
    }
}
