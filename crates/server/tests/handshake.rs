//! Runs the server program and talks to it with the generated client.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};

use game_proto::game_client::GameClient;
use game_proto::{
    ClientMessage, Hello, PROTOCOL_VERSION, Ping, ServerMessage, client_message, server_message,
};
use tonic::{Code, Status};

struct ServerProcess {
    child: Child,
    url: String,
}

impl ServerProcess {
    fn start() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_game-server"))
            .args(["--listen", "127.0.0.1:0"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let address = line.trim().strip_prefix("listening on ").unwrap();
        let url = format!("http://{address}");
        Self { child, url }
    }

    /// Sends the messages, closes the sending side, and returns the first reply.
    async fn first_reply(
        &self,
        messages: Vec<client_message::Message>,
    ) -> Result<Option<ServerMessage>, Status> {
        let messages = messages.into_iter().map(|message| ClientMessage {
            message: Some(message),
        });
        let mut client = GameClient::connect(self.url.clone()).await.unwrap();
        let response = client.play(tokio_stream::iter(Vec::from_iter(messages)));
        response.await?.into_inner().message().await
    }
}

impl Drop for ServerProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn hello(protocol_version: u32) -> client_message::Message {
    client_message::Message::Hello(Hello { protocol_version })
}

#[tokio::test]
async fn only_a_matching_hello_is_welcomed() {
    let server = ServerProcess::start();

    let reply = server.first_reply(vec![hello(PROTOCOL_VERSION)]).await;
    assert!(matches!(
        reply.unwrap().unwrap().message,
        Some(server_message::Message::Welcome(_))
    ));

    let refused = server.first_reply(vec![hello(PROTOCOL_VERSION + 1)]).await;
    assert_eq!(refused.unwrap_err().code(), Code::FailedPrecondition);

    let ping = client_message::Message::Ping(Ping { id: 1 });
    let refused = server.first_reply(vec![ping]).await;
    assert_eq!(refused.unwrap_err().code(), Code::InvalidArgument);
}
