//! A client for tests, also those of other crates.
#![allow(dead_code, reason = "not every test program uses all of it")]

pub mod stock;

use futures_util::{SinkExt, StreamExt};
use game_proto::server_message::Message as Received;
use game_proto::{
    ClientMessage, Hello, PROTOCOL_VERSION, ServerMessage, Vector, Welcome, client_message,
};
use prost::Message as _;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{WebSocketStream, client_async};

pub struct Player(WebSocketStream<TcpStream>);

impl Player {
    pub async fn connect(address: &str) -> Self {
        Self::start(TcpStream::connect(address).await.unwrap()).await
    }

    /// Opens the WebSocket on a connection.
    pub async fn start(stream: TcpStream) -> Self {
        let url = format!("ws://{}/play", stream.peer_addr().unwrap());
        Self(client_async(url, stream).await.unwrap().0)
    }

    /// Connects and gets welcomed.
    pub async fn join(address: &str, name: &str) -> Self {
        Self::join_at(address, name).await.0
    }

    /// Like [`join`](Self::join), and returns where the player starts.
    pub async fn join_at(address: &str, name: &str) -> (Self, Vector) {
        let (player, welcome) = Self::welcomed(address, name).await;
        (player, welcome.spawn.unwrap())
    }

    /// Like [`join`](Self::join), and returns the welcome.
    pub async fn welcomed(address: &str, name: &str) -> (Self, Welcome) {
        let mut player = Self::connect(address).await;
        player.send(hello(PROTOCOL_VERSION, name)).await;
        match player.receive_any().await {
            Ok(Received::Welcome(welcome)) => (player, welcome),
            answer => panic!("expected the welcome, got {answer:?}"),
        }
    }

    pub async fn send(&mut self, frame: Message) {
        self.0.send(frame).await.unwrap();
    }

    /// The next message, or the code and reason the server closed the connection with.
    pub async fn receive_any(&mut self) -> Result<Received, (u16, String)> {
        loop {
            match self.0.next().await.unwrap().unwrap() {
                Message::Binary(bytes) => {
                    return Ok(ServerMessage::decode(bytes).unwrap().message.unwrap());
                }
                Message::Close(Some(close)) => {
                    return Err((close.code.into(), close.reason.to_string()));
                }
                // The library answers it while reading on.
                Message::Ping(_) => {}
                other => panic!("unexpected frame {other:?}"),
            }
        }
    }

    /// Waits for what comes next, and returns whether the connection ended without a reason.
    pub async fn is_cut_off(&mut self) -> bool {
        matches!(self.0.next().await, None | Some(Err(_)))
    }

    /// Like [`receive_any`](Self::receive_any), but skips what the server sends on its own.
    pub async fn receive(&mut self) -> Result<Received, (u16, String)> {
        loop {
            match self.receive_any().await {
                Ok(
                    Received::PlayerList(_)
                    | Received::Positions(_)
                    | Received::ChunkColumn(_)
                    | Received::DropColumns(_)
                    | Received::ChangedBlocks(_)
                    | Received::Inventory(_),
                ) => {}
                other => return other,
            }
        }
    }
}

pub fn frame(message: Option<client_message::Message>) -> Message {
    Message::Binary(ClientMessage { message }.encode_to_vec().into())
}

pub fn hello(protocol_version: u32, name: &str) -> Message {
    frame(Some(client_message::Message::Hello(Hello {
        protocol_version,
        name: name.to_owned(),
        ..Hello::default()
    })))
}
