//! Lets bots dig and place, also on a server that gets killed, and counts everything at the end.

#[path = "../../server/tests/common/mod.rs"]
mod common;

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use common::Player;
use common::stock::Stock;
use game_core::catalog::{Catalog, ItemNumbers};
use game_core::chunk::Chunk;
use game_core::position::BlockPos;
use game_proto::server_message::Message;
use game_server::{Config, WorldFile};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::time::timeout;

const BOTS: u32 = 6;
/// Longest time until a change is in the file. A second, and more for a busy computer and disk.
const SAVED_WITHIN: Duration = Duration::from_secs(3);

fn start_bots(address: &str, seconds: &str) -> Child {
    Command::new(env!("CARGO_BIN_EXE_game-bot"))
        .args(["--url", &format!("ws://{address}/play"), "--build"])
        .args(["--bots", &BOTS.to_string(), "--duration", seconds])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

/// The chunks above each other, by where they are along x and z.
type Land = HashMap<(i32, i32), Vec<Chunk>>;

fn block(land: &Land, pos: BlockPos) -> u16 {
    let chunk = pos.chunk();
    land[&(chunk.x() as i32, chunk.z() as i32)][chunk.y() as usize].get(pos.local())
}

/// Joins to see all land that the bots can reach, and as each bot to see what it carries.
async fn count_everything(address: &str) -> (Stock, Land) {
    let (mut player, welcome) = Player::welcomed(address, "counter").await;
    let catalog = Catalog::parse(&welcome.items, &welcome.recipes).unwrap();
    let numbers = (welcome.item_numbers.into_iter()).map(|(number, id)| (number as u16, id));
    let numbers = ItemNumbers::from_entries(numbers).unwrap();
    let spawn = welcome.spawn.unwrap();
    let [x, z] = [spawn.x, spawn.z].map(|value| value as i32 / 32);
    let mut land = Land::new();
    let columns = async {
        while !(-1..=1).all(|a| (-1..=1).all(|b| land.contains_key(&(x + a, z + b)))) {
            if let Message::ChunkColumn(column) = player.receive_any().await.unwrap()
                && (column.x - x).abs() <= 1
                && (column.z - z).abs() <= 1
            {
                let chunks = column.chunks.iter().map(|chunk| Chunk::decode(chunk));
                land.insert((column.x, column.z), chunks.map(Result::unwrap).collect());
            }
        }
    };
    (timeout(Duration::from_secs(20), columns).await).expect("the land arrives");

    let mut stock = Stock::default();
    for chunk in land.values().flatten() {
        stock.add_blocks(&catalog, &numbers, chunk);
    }
    for bot in 1..=BOTS {
        let (_, welcome) = Player::welcomed(address, &format!("bot-{bot}")).await;
        let items = welcome.inventory.unwrap().items;
        let items = items.iter().map(|(&number, &count)| {
            let id = numbers.id(number as u16);
            (id.expect("the item has a number"), count)
        });
        stock.add_carried(items);
    }
    (stock, land)
}

#[tokio::test(flavor = "multi_thread")]
async fn bots_that_build_neither_create_nor_lose_anything() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    tokio::spawn(game_server::serve(listener, Config::default()));
    let (start, land) = count_everything(&address).await;

    let bots = start_bots(&address, "10");
    let output = tokio::task::spawn_blocking(|| bots.wait_with_output().unwrap());
    let output = output.await.unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{output:?}");
    let number_after = |label: &str| -> u32 {
        let (_, rest) = stdout.split_once(label).unwrap();
        rest.split_whitespace().next().unwrap().parse().unwrap()
    };
    assert!(number_after("players: got ") > BOTS, "{stdout}");
    assert!(number_after("placed ") > 0, "{stdout}");
    let (end, changed) = count_everything(&address).await;
    assert!(changed != land);
    assert_eq!(end, start);
}

const WORLD: &str = "KILL_TEST_WORLD";

/// Does nothing in a normal run. The test below runs it in another process and kills that.
#[tokio::test]
async fn serve_until_killed() {
    let Some(path) = std::env::var_os(WORLD) else {
        return;
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    println!("\nlistening on {}", listener.local_addr().unwrap());
    let config = Config {
        world: Some(WorldFile::open(Path::new(&path), None).unwrap()),
        ..Config::default()
    };
    game_server::serve(listener, config).await.unwrap();
}

/// Is killed at the latest when this is dropped.
struct Server(Child, String);

impl Server {
    fn start(path: &Path) -> Self {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "serve_until_killed", "--nocapture"])
            .env(WORLD, path)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut server = Self(child, String::new());
        let mut lines = output.lines().map(Result::unwrap);
        let address = lines.find_map(|line| Some(line.strip_prefix("listening on ")?.to_owned()));
        server.1 = address.expect("the server starts");
        server
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_killed_server_has_everything_once_and_loses_only_the_end() {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("world.db");
    let mut server = Server::start(&path);
    let (start, _) = count_everything(&server.1).await;

    for round in 0..2 {
        let mut watcher = Player::join(&server.1, "watcher").await;
        let mut bots = start_bots(&server.1, "60");
        let mut seen: Vec<(Instant, BlockPos, u16)> = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(40);
        // Ends at another point of a save each time.
        let end = SAVED_WITHIN + Duration::from_millis(1500 + 370 * round);
        while seen.first().is_none_or(|(at, ..)| at.elapsed() < end) {
            assert!(Instant::now() < deadline, "the bots built nothing");
            if let Message::ChangedBlocks(changed) = watcher.receive_any().await.unwrap() {
                seen.extend(changed.blocks.into_iter().map(|changed| {
                    let at = changed.position.unwrap();
                    let pos = BlockPos::new(at.x, at.y, at.z).unwrap();
                    (Instant::now(), pos, changed.block as u16)
                }));
            }
        }
        let killed = Instant::now();
        drop(server);
        bots.wait().unwrap();

        server = Server::start(&path);
        let (stock, land) = count_everything(&server.1).await;
        assert_eq!(stock, start);
        let old = |at: Instant| killed - at > SAVED_WITHIN;
        assert!(seen.iter().any(|&(at, ..)| old(at)));
        for &(at, pos, _) in seen.iter().filter(|&&(at, ..)| old(at)) {
            // The last change that has to be there, or a later one.
            let mut possible = (seen.iter())
                .filter(|&&(other, other_pos, _)| other_pos == pos && other >= at)
                .map(|&(.., block)| block);
            let block = block(&land, pos);
            assert!(possible.any(|possible| possible == block), "{pos:?}");
        }
    }
}
