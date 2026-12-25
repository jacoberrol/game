//! Plays on a server in the same process, over real connections.

mod common;

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use common::{Player, frame, hello};
use game_core::catalog::{Catalog, ItemNumbers};
use game_core::chunk::Chunk;
use game_core::clock;
use game_core::movement;
use game_core::position::ChunkPos;
use game_core::worldgen::{Settings, WorldGenerator};
use game_proto::server_message::Message;
use game_proto::{Input, PROTOCOL_VERSION, Vector, client_message};
use game_server::{ClockOptions, Config};
use tokio::net::TcpSocket;
use tokio::time::timeout;

const WORLDGEN: &str = include_str!("../../../data/worldgen.toml");
const CLOCK: &str = include_str!("../../../data/clock.toml");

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

/// The clock that a player gets when joining.
async fn clock_at(address: &str) -> game_proto::Clock {
    let mut player = Player::connect(address).await;
    player.send(hello(PROTOCOL_VERSION, "Ann")).await;
    let Ok(Message::Welcome(welcome)) = player.receive().await else {
        panic!("not welcomed");
    };
    welcome.clock.unwrap()
}

#[tokio::test]
async fn every_server_shows_the_same_real_time() {
    let settings = clock::Settings::parse(CLOCK).unwrap();
    // The second is like the first after a restart.
    for _ in 0..2 {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let expected = settings.real_clock(now.as_secs_f64());
        let clock = clock_at(&start(Config::default())).await;

        // The time can pass midnight, but takes no more than a few seconds.
        let late = (clock.time - expected.time).rem_euclid(1.0) * expected.day_length;
        assert!(late < 5.0, "{late}");
        assert!((clock.season - expected.season).rem_euclid(1.0) < 1e-6);
        assert_eq!(clock.day_length, expected.day_length);
        assert_eq!(clock.year_length, clock::REAL_YEAR);
        assert_eq!(clock.latitude, expected.latitude);
    }
}

#[tokio::test]
async fn a_test_clock_goes_on_between_two_players() {
    let address = start(Config {
        clock: ClockOptions {
            day_length: Some(20.0),
            year_length: Some(600.0),
            start_date: Some("06-21".parse().unwrap()),
        },
        ..Config::default()
    });
    let first = clock_at(&address).await;
    let before = Instant::now();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let second = clock_at(&address).await;
    let waited = before.elapsed().as_secs_f64();

    assert_eq!((first.day_length, first.year_length), (20.0, 600.0));
    let days = (second.time - first.time).rem_euclid(1.0);
    assert!((days * 20.0 - waited).abs() < 0.3, "{days}");
    let years = (second.season - first.season).rem_euclid(1.0);
    assert!((years * 600.0 - waited).abs() < 0.3, "{years}");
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
