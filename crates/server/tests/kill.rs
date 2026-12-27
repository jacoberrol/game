//! Kills a program while it saves. A test of the bots also kills a whole server.
//!
//! This is a test program of its own, because a new process shares the open files of the one that
//! starts it for a moment. Tests beside it that open worlds would find them still locked.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use game_core::chunk::Chunk;
use game_core::inventory::Inventory;
use game_core::plots::Estate;
use game_core::position::{BlockPos, ChunkPos, LocalPos, PlotPos};
use game_server::WorldFile;
use game_server::saving::{Changes, PlayerState, Saver};
use rusqlite::Connection;
use tempfile::TempDir;

/// The world file, and the first count to save.
const WORLD: &str = "KILL_TEST_WORLD";
const FIRST: &str = "KILL_TEST_FIRST";

fn corner() -> LocalPos {
    LocalPos::new(0, 0, 0).unwrap()
}

/// Does nothing in a normal run. The test below runs it in another process and kills that. It
/// saves chunks, players, storages and plots that all hold the same count, and tells which counts are saved.
#[test]
fn save_until_killed() {
    let Some(path) = std::env::var_os(WORLD) else {
        return;
    };
    let first: u16 = std::env::var(FIRST).unwrap().parse().unwrap();
    let file = WorldFile::open(Path::new(&path), None).unwrap();
    let mut saver = Saver::start(file.writer);
    for count in first..=u16::MAX {
        let mut chunk = Chunk::default();
        chunk.set(corner(), count);
        // The number of kinds changes too.
        let items = ["wood", "stone", "ore"][..1 + usize::from(count % 3)]
            .iter()
            .map(|id| ((*id).to_owned(), count.into()));
        let items = Inventory::with_items(u32::MAX, items).unwrap();
        let player = PlayerState {
            position: [count.into(); 3],
            yaw: 0.0,
            pitch: 0.0,
            inventory: items.clone(),
        };
        saver.write(Changes {
            chunks: (0..4)
                .map(|y| (ChunkPos::new(3, y, 3).unwrap(), chunk.clone()))
                .collect(),
            players: ["Ann", "Ben"]
                .map(|name| (name.to_owned(), player.clone()))
                .into(),
            storages: vec![(BlockPos::new(96, 0, 96).unwrap(), items)],
            // One plot, and as many allowed people as there are kinds.
            estates: vec![(
                "Ann".to_owned(),
                Estate {
                    plots: vec![PlotPos::new(i32::from(count % 64), 0).unwrap()],
                    allowed: (0..=count % 3).map(|n| n.to_string()).collect(),
                },
            )],
            cut_trees: vec![(BlockPos::new(96, 0, 96).unwrap(), Some(count.into()))],
            shorn_animals: vec![((PlotPos::new(1, 1).unwrap(), 0), Some(count.into()))],
            steps: Some(count.into()),
        });
        saver.wait().unwrap();
        println!("\n{count}");
    }
}

/// The one count that everything in the file holds, or 0 if nothing was saved.
fn saved_count(path: &Path) -> u16 {
    // Also checks that the server can use the file again.
    drop(WorldFile::open(path, None).unwrap());
    let file = Connection::open(path).unwrap();
    let mut chunks = file.prepare("SELECT blocks FROM chunks").unwrap();
    let chunks = chunks
        .query_map([], |row| row.get::<_, Vec<u8>>(0))
        .unwrap();
    let mut counts: Vec<_> = chunks
        .map(|blocks| Chunk::decode(&blocks.unwrap()).unwrap().get(corner()))
        .collect();
    let mut players = file.prepare("SELECT x FROM players").unwrap();
    let players = players.query_map([], |row| row.get::<_, f64>(0)).unwrap();
    counts.extend(players.map(|x| x.unwrap() as u16));
    if counts.is_empty() {
        return 0;
    }
    assert_eq!(counts.len(), 6);
    let all = "SELECT count FROM inventories UNION ALL SELECT count FROM storages";
    let mut carried = file.prepare(all).unwrap();
    let carried = carried.query_map([], |row| row.get::<_, u16>(0)).unwrap();
    counts.extend(carried.map(|count| count.unwrap()));
    let kinds = 1 + usize::from(counts[0] % 3);
    assert_eq!(counts, vec![counts[0]; 6 + 3 * kinds]);
    let estate = "SELECT x, (SELECT count(*) FROM allowed) FROM plots";
    let estate = file.query_row(estate, [], |row| Ok((row.get(0)?, row.get(1)?)));
    assert_eq!(estate.unwrap(), (counts[0] % 64, 1 + counts[0] % 3));
    let trees = "SELECT due, (SELECT steps FROM world) FROM cut_trees";
    let trees = file.query_row(trees, [], |row| Ok((row.get(0)?, row.get(1)?)));
    assert_eq!(trees.unwrap(), (counts[0], counts[0]));
    let shorn = file.query_row("SELECT due FROM shorn_animals", [], |row| row.get(0));
    assert_eq!(shorn, Ok(counts[0]));
    counts[0]
}

#[test]
fn after_a_kill_the_file_holds_one_moment_and_everything_reported_as_saved() {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("world.db");
    let mut last = 0;
    for round in 0..12 {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "save_until_killed", "--nocapture"])
            .env(WORLD, &path)
            .env(FIRST, (last + 1).to_string())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        // The first rounds also end while the program starts and makes the file.
        thread::sleep(Duration::from_millis(round * 17));
        child.kill().unwrap();
        child.wait().unwrap();
        let mut output = String::new();
        (child.stdout.take().unwrap())
            .read_to_string(&mut output)
            .unwrap();
        let mut reported = output.lines().filter_map(|line| line.parse::<u16>().ok());
        let reported = reported.next_back().unwrap_or(last);

        // The kill can come between the save and the report.
        let saved = saved_count(&path);
        assert!(
            (reported..=reported + 1).contains(&saved),
            "{reported} {saved}"
        );
        last = saved;
    }
    assert!(last > 0, "nothing was ever saved");
}
