//! Plays on a server in the same process, over real connections.

mod common;

use std::time::Duration;

use common::{Player, frame, hello};
use game_core::catalog::{Catalog, ItemNumbers};
use game_core::chunk::Chunk;
use game_core::movement;
use game_core::position::ChunkPos;
use game_core::worldgen::{Settings, WorldGenerator};
use game_proto::server_message::Message;
use game_proto::{Input, PROTOCOL_VERSION, Vector, client_message};
use game_server::Config;
use tokio::net::TcpSocket;
use tokio::time::timeout;

const WORLDGEN: &str = include_str!("../../../data/worldgen.toml");

/// Starts a server whose connections hold little unsent data.
fn start(config: Config) -> String {
    let socket = TcpSocket::new_v4().unwrap();
    socket.set_send_buffer_size(16 * 1024).unwrap();
    socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let listener = socket.listen(16).unwrap();
    let address = listener.local_addr().unwrap().to_string();
    tokio::spawn(game_server::serve(listener, config));
    address
}

/// Reads until a player list arrives and returns its names.
async fn names(player: &mut Player) -> Vec<String> {
    loop {
        if let Message::PlayerList(list) = player.receive_any().await.unwrap() {
            return list.players.into_iter().map(|player| player.name).collect();
        }
    }
}

#[tokio::test]
async fn a_player_gets_everything_needed_to_play() {
    let seed = 7;
    let address = start(Config {
        seed,
        ..Config::default()
    });
    let mut player = Player::connect(&address).await;
    player.send(hello(PROTOCOL_VERSION, " Ann ")).await;

    let Ok(Message::Welcome(welcome)) = player.receive().await else {
        panic!("not welcomed");
    };
    let catalog = Catalog::parse(&welcome.items, &welcome.recipes).unwrap();
    movement::Settings::parse(&welcome.movement).unwrap();
    let entries =
        (welcome.item_numbers.into_iter()).map(|(number, id)| (u16::try_from(number).unwrap(), id));
    let numbers = ItemNumbers::from_entries(entries).unwrap();
    assert_eq!(numbers.entries().count(), catalog.items().len());
    let settings = Settings::parse(WORLDGEN, &catalog).unwrap();
    let generator = WorldGenerator::new(seed, &settings, &numbers).unwrap();
    let block = generator.spawn();
    let spawn = Vector {
        x: f64::from(block.x()) + 0.5,
        y: f64::from(block.y()),
        z: f64::from(block.z()) + 0.5,
    };
    assert_eq!(welcome.spawn, Some(spawn));

    assert_eq!(names(&mut player).await, ["Ann"]);
    let column = loop {
        if let Message::ChunkColumn(column) = player.receive_any().await.unwrap() {
            break column;
        }
    };
    let chunk = block.chunk();
    assert_eq!(
        (column.x, column.z),
        (chunk.x() as i32, chunk.z() as i32),
        "the player's own column comes first"
    );
    assert_eq!(column.chunks.len(), 4);
    for (y, bytes) in (0..).zip(&column.chunks) {
        let pos = ChunkPos::new(column.x, y, column.z).unwrap();
        assert!(Chunk::decode(bytes).unwrap() == generator.chunk(pos));
    }

    let input = Input {
        number: 1,
        ..Input::default()
    };
    player
        .send(frame(Some(client_message::Message::Input(input))))
        .await;
    let handled = async {
        loop {
            match player.receive_any().await.unwrap() {
                Message::Positions(positions) if positions.last_input == 1 => return positions,
                _ => {}
            }
        }
    };
    let positions = timeout(Duration::from_secs(5), handled).await.unwrap();
    assert_eq!(positions.position, Some(spawn));
}

#[tokio::test]
async fn a_player_who_stops_reading_is_disconnected_and_delays_nobody() {
    let address = start(Config {
        send_limit: Duration::from_secs(1),
        ..Config::default()
    });
    let mut other = Player::join(&address, "other").await;
    assert_eq!(names(&mut other).await, ["other"]);

    let socket = TcpSocket::new_v4().unwrap();
    socket.set_recv_buffer_size(16 * 1024).unwrap();
    let stream = socket.connect(address.parse().unwrap()).await.unwrap();
    // Stays open, but reads nothing after the handshake.
    let mut stopped = Player::start(stream).await;
    stopped.send(hello(PROTOCOL_VERSION, "stopped")).await;
    assert_eq!(names(&mut other).await, ["other", "stopped"]);

    let mut updates = 0;
    let disconnected = async {
        loop {
            match other.receive_any().await.unwrap() {
                Message::Positions(_) => updates += 1,
                Message::PlayerList(list) => return list.players.len(),
                _ => {}
            }
        }
    };
    let left = timeout(Duration::from_secs(10), disconnected).await;
    assert_eq!(left.expect("the server disconnects the player"), 1);
    // Ten a second for the second before that.
    assert!(updates >= 5, "{updates}");
}
