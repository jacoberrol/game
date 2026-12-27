//! When the game is saved, and what goes into one transaction. [`crate::saving`] writes it.

use game_core::inventory::Inventory;

use super::{STEPS_PER_SAVE, STEPS_PER_TIME_SAVE, Simulation};
use crate::saving::{self, Changes, PlayerState, Saver};

impl Simulation {
    /// Hands over what changed in the last second, unless the last write is still going on.
    /// Never waits for the disk.
    pub(super) fn save(&mut self) {
        if let Some(written) = self.saver.as_mut().and_then(Saver::finished) {
            self.finish_writing(written);
        }
        if self.saver.as_ref().is_none_or(Saver::is_writing) || self.steps < self.next_save {
            return;
        }
        self.next_save = self.steps + STEPS_PER_SAVE;
        let changes = self.start_writing();
        if let Some(saver) = &mut self.saver
            && !changes.is_empty()
        {
            saver.write(changes);
        }
    }

    /// Everything that changed since the last write that worked.
    fn start_writing(&mut self) -> Changes {
        let playing: Vec<_> = (self.players.iter())
            .map(|player| (player.name.clone(), player.state()))
            .collect();
        for (name, state) in playing {
            self.remember(name, state);
        }
        let mut changes = Changes {
            chunks: self.world.start_writing(),
            players: (self.unsaved_players.start_writing())
                .map(|name| (name.clone(), self.known[name].clone()))
                .collect(),
            storages: (self.unsaved_storages.start_writing())
                .map(|&pos| {
                    let contents = self.storages.get(&pos).cloned();
                    (pos, contents.unwrap_or(Inventory::new(0)))
                })
                .collect(),
            estates: (self.unsaved_estates.start_writing())
                .map(|owner| {
                    let estate = self.plots.estate(owner).cloned();
                    (owner.clone(), estate.unwrap_or_default())
                })
                .collect(),
            cut_trees: (self.unsaved_trees.start_writing())
                .map(|&tree| (tree, self.cut_trees.get(&tree).copied()))
                .collect(),
            shorn_animals: self.herds.start_writing(),
            steps: None,
        };
        // On its own, the time matters only to what waits for it.
        let waits = !self.cut_trees.is_empty() || self.herds.is_any_shorn();
        let is_due = waits && self.steps >= self.next_time_save;
        if is_due || !changes.is_empty() {
            changes.steps = Some(self.steps);
            self.next_time_save = self.steps + STEPS_PER_TIME_SAVE;
        }
        changes
    }

    /// Tells every list in [`start_writing`](Self::start_writing) how the write ended.
    fn finish_writing(&mut self, written: bool) {
        self.world.unsaved.finish_writing(written);
        self.unsaved_players.finish_writing(written);
        self.unsaved_storages.finish_writing(written);
        self.unsaved_estates.finish_writing(written);
        self.unsaved_trees.finish_writing(written);
        self.herds.unsaved.finish_writing(written);
    }

    pub(super) fn remember(&mut self, name: String, state: PlayerState) {
        if self.known.get(&name) != Some(&state) {
            self.known.insert(name.clone(), state);
            self.unsaved_players.add(name);
        }
    }

    /// Saves the game and closes its file.
    pub(super) fn stop(mut self) -> Result<(), saving::Error> {
        let Some(mut saver) = self.saver.take() else {
            return Ok(());
        };
        self.finish_writing(saver.wait().is_ok());
        self.next_time_save = 0;
        // This also tries again what failed.
        let changes = self.start_writing();
        if !changes.is_empty() {
            saver.write(changes);
        }
        let result = saver.wait();
        self.world.close();
        saver.close();
        result
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use game_core::WORLD_HEIGHT;
    use game_core::catalog::AIR;
    use game_core::plots::Estate;
    use game_core::position::{BlockPos, PlotPos};
    use game_proto::ServerMessage;
    use game_proto::server_message::Message;
    use prost::Message as _;
    use rusqlite::Connection;
    use tempfile::TempDir;

    use super::*;
    use crate::simulation::PlayerRequest;
    use crate::simulation::player::look;
    use crate::simulation::tests::game::*;
    use crate::world::ColumnPos;

    /// The block that a client gets sent, which is what a new player sees.
    fn sent_block(game: &mut Game, pos: BlockPos) -> u16 {
        let message = game.simulation.world.message(ColumnPos::at([
            pos.x().into(),
            pos.y().into(),
            pos.z().into(),
        ]));
        let message = ServerMessage::decode(message.unwrap().into_data()).unwrap();
        let Some(Message::ChunkColumn(column)) = message.message else {
            panic!("expected a column, got {message:?}");
        };
        let chunk = &column.chunks[pos.chunk().y() as usize];
        game_core::chunk::Chunk::decode(chunk)
            .unwrap()
            .get(pos.local())
    }

    #[test]
    fn a_changed_chunk_stays_changed_without_a_file() {
        let mut game = Game::start();
        game.visit("Ann");
        let pos = ground(&game);
        let far = BlockPos::new(pos.x() as i32 + 64, pos.y() as i32, pos.z() as i32).unwrap();
        assert!(game.simulation.world.set_block(pos, 7));

        game.wait_until("unloading", |simulation| is_unloaded(simulation, far));

        assert_eq!(game.simulation.world.block(pos), Some(7));
        assert_eq!(sent_block(&mut game, pos), 7);
    }

    #[test]
    fn a_changed_chunk_comes_back_changed_before_and_after_it_is_written() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("world.db");
        let mut game = Game::open(&path);
        let mut client = game.join("Ann");
        game.load(&mut client);
        let pos = ground(&game);
        let far = BlockPos::new(pos.x() as i32 + 64, pos.y() as i32, pos.z() as i32).unwrap();
        // Nothing can be written while another program is writing.
        let mut other = Connection::open(&path).unwrap();
        game.wait_until("the last write", |simulation| {
            !simulation.saver.as_ref().unwrap().is_writing()
        });
        let block = other.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate);
        let block = block.unwrap();
        assert!(game.simulation.world.set_block(pos, 7));
        drop(client);

        game.wait_until("unloading", |simulation| is_unloaded(simulation, far));
        game.visit("Ben");
        assert_eq!(sent_block(&mut game, pos), 7);
        // Changed again during the write, which must not be forgotten when that ends.
        let above = BlockPos::new(pos.x() as i32, pos.y() as i32 + 1, pos.z() as i32).unwrap();
        assert!(game.simulation.saver.as_ref().unwrap().is_writing());
        assert!(game.simulation.world.set_block(above, 8));

        block.rollback().unwrap();
        game.wait_until("unloading after the write", |simulation| {
            is_unloaded(simulation, pos)
        });
        game.visit("Ben");
        assert_eq!(sent_block(&mut game, pos), 7);
        assert_eq!(sent_block(&mut game, above), 8);
    }

    #[test]
    fn a_column_that_cannot_be_read_is_solid_and_stays_in_the_file() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("world.db");
        let game = Game::open(&path);
        let ground = ground(&game);
        game.simulation.stop().unwrap();
        let file = Connection::open(&path).unwrap();
        let chunk = ground.chunk();
        let damaged = (chunk.x(), chunk.y(), chunk.z(), b"damaged".to_vec());
        let sql = "INSERT INTO chunks (x, y, z, blocks) VALUES (?, ?, ?, ?)";
        file.execute(sql, damaged.clone()).unwrap();

        // The player joins inside the damaged column and gets all land, this column included.
        let mut game = Game::open(&path);
        let mut client = game.join("Ann");
        game.load(&mut client);
        let column = ColumnPos::at(client.spawn);
        for y in 0..WORLD_HEIGHT as i32 {
            let pos = BlockPos::new(ground.x() as i32, y, ground.z() as i32).unwrap();
            assert_eq!(game.simulation.world.block(pos), None);
            assert!(!game.simulation.world.set_block(pos, 7));
            let sent = sent_block(&mut game, pos);
            assert!(game.simulation.spaces.is_solid(Some(sent)));
        }
        let beside = BlockPos::new(ground.x() as i32, 0, ground.z() as i32 - 32).unwrap();
        assert_ne!(
            ColumnPos::at([beside.x(), 0, beside.z()].map(f64::from)),
            column
        );
        assert!(game.simulation.world.block(beside).is_some());

        // The player stands on top of it, and can walk off to the land beside it.
        let top = f64::from(WORLD_HEIGHT);
        assert_eq!(game.player(&client).body.position[1], top);
        game.wait_until("the player to land", |_| {
            let _ = client.requests.try_send(PlayerRequest::Input(NORTH_EAST));
            client.read();
            let place = client.positions.position.unwrap_or_default();
            place.y < top - 10.0 && client.positions.on_ground
        });
        assert_ne!(game.player(&client).column(), column);

        game.simulation.stop().unwrap();
        let sql = "SELECT x, y, z, blocks FROM chunks";
        let row = |row: &rusqlite::Row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?));
        let rows: Result<Vec<_>, _> =
            (file.prepare(sql).unwrap().query_map([], row).unwrap()).collect();
        assert_eq!(rows.unwrap(), [damaged]);
    }

    #[test]
    fn a_slow_disk_does_not_delay_the_steps() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("world.db");
        let mut game = Game::open(&path);
        // Stays, so that the land stays loaded.
        let mut client = game.join("Ann");
        game.load(&mut client);
        game.wait_until_saved();
        let mut other = Connection::open(&path).unwrap();
        let block = other.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate);
        let block = block.unwrap();
        let pos = ground(&game);
        assert!(game.simulation.world.set_block(pos, 7));

        // A write now takes 5 seconds and then fails.
        let start = Instant::now();
        for _ in 0..3 * STEPS_PER_SAVE {
            game.simulation.step();
        }
        assert!(start.elapsed() < Duration::from_secs(3));
        assert!(game.simulation.saver.as_ref().unwrap().is_writing());

        block.rollback().unwrap();
        game.wait_until_saved();
    }

    /// Makes every write of a player fail like a full disk, which comes after the chunks.
    const FILL_DISK: &str = "CREATE TRIGGER full BEFORE INSERT ON players
        BEGIN SELECT RAISE(ABORT, 'the disk is full'); END";

    #[test]
    fn a_failed_write_saves_nothing_and_is_tried_again_with_everything() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("world.db");
        let mut game = Game::open(&path);
        let mut client = game.join("Ann");
        game.load(&mut client);
        game.wait_until_saved();
        let other = Connection::open(&path).unwrap();
        other.execute_batch(FILL_DISK).unwrap();
        let chunks = || -> u32 {
            let sql = "SELECT count(*) FROM chunks";
            other.query_row(sql, [], |row| row.get(0)).unwrap()
        };

        let pos = ground(&game);
        assert!(game.simulation.world.set_block(pos, 7));
        game.player(&client).body.position[0] += 1.0;
        game.wait_until("a failed write", |simulation| {
            simulation.saver.as_ref().unwrap().failures() > 0
        });
        assert_eq!(chunks(), 0);
        assert!(game.simulation.world.unsaved.iter().eq([&pos.chunk()]));

        other.execute_batch("DROP TRIGGER full").unwrap();
        game.wait_until_saved();
        assert_eq!(chunks(), 1);
    }

    /// Of each kind that is saved, the first thing changes once, the second again after that, and the
    /// third for the first time while the write runs.
    #[test]
    fn what_a_failed_write_held_is_in_the_next_one_with_later_changes() {
        for stopped in [false, true] {
            let folder = TempDir::new().unwrap();
            let path = folder.path().join("world.db");
            let mut game = Game::open(&path);
            let clients = ["Ann", "Ben", "Cid"].map(|name| {
                let mut client = game.join(name);
                game.load(&mut client);
                client
            });
            game.wait_until_saved();
            let blocks = [0, 32, 64].map(|x| beside(ground(&game), x, 0, 0));
            let plot =
                |index: usize, value: u16| Some(PlotPos::new(index as i32, value.into()).unwrap());
            let change = |game: &mut Game, index: usize, value: u16| {
                let items = [("wood".to_owned(), value.into())];
                let contents = Inventory::with_items(0, items).unwrap();
                let simulation = &mut game.simulation;
                assert!(simulation.world.set_block(blocks[index], value));
                simulation.storages.insert(blocks[index], contents);
                simulation.unsaved_storages.add(blocks[index]);
                let player = game.player(&clients[index]);
                player.look = look(f64::from(value), 0.0);
                let (name, state) = (player.name.clone(), player.state());
                let estate = Estate {
                    plots: plot(index, value).into_iter().collect(),
                    ..Estate::default()
                };
                let simulation = &mut game.simulation;
                simulation.plots.set(name.clone(), estate);
                simulation.unsaved_estates.add(name.clone());
                // Not due while the test runs.
                let due = u64::from(u32::MAX) + u64::from(value);
                simulation.cut_trees.insert(blocks[index], due);
                simulation.unsaved_trees.add(blocks[index]);
                // As when the player leaves.
                simulation.remember(name, state);
            };
            // Only the first write has this, so it fails and the next one works.
            let fail = "CREATE TRIGGER fail BEFORE INSERT ON players
                WHEN NEW.name = 'Ben' AND NEW.yaw = 1
                BEGIN SELECT RAISE(ABORT, 'the disk is full'); END";
            (Connection::open(&path).unwrap())
                .execute_batch(fail)
                .unwrap();

            change(&mut game, 0, 1);
            change(&mut game, 1, 1);
            game.wait_until("the write", |simulation| {
                simulation.saver.as_ref().unwrap().is_writing()
            });
            change(&mut game, 2, 1);
            if stopped {
                change(&mut game, 1, 2);
                game.simulation.stop().unwrap();
            } else {
                game.wait_until("a failed write", |simulation| {
                    simulation.saver.as_ref().unwrap().failures() > 0
                });
                change(&mut game, 1, 2);
                game.wait_until_saved();
                game.kill();
            }

            let mut game = Game::open(&path);
            game.visit("Dan");
            for (index, name, value) in [(0, "Ann", 1), (1, "Ben", 2), (2, "Cid", 1)] {
                assert_eq!(game.simulation.known[name].yaw, f64::from(value));
                assert_eq!(game.stored(blocks[index]), owned([("wood", value.into())]));
                assert_eq!(game.block(blocks[index]), value);
                let estate = game.simulation.plots.estate(name).unwrap();
                assert!(estate.plots.iter().copied().eq(plot(index, value)));
                let due = u64::from(u32::MAX) + u64::from(value);
                assert_eq!(game.simulation.cut_trees[&blocks[index]], due);
            }
        }
    }

    #[test]
    fn a_stop_saves_everything_or_says_that_it_did_not() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("world.db");
        let mut game = Game::open(&path);
        let mut client = game.join("Ann");
        game.load(&mut client);
        let pos = ground(&game);
        assert!(game.simulation.world.set_block(pos, 7));
        game.player(&client).look = look(1.0, 0.5);
        let left = game.player(&client).state();
        game.simulation.stop().unwrap();
        assert!(!folder.path().join("world.db-wal").exists());

        let mut game = Game::open(&path);
        let mut client = game.join("Ann");
        assert_eq!(client.spawn, left.position);
        assert_eq!(game.player(&client).state(), left);
        game.load(&mut client);
        assert_eq!(game.simulation.world.block(pos), Some(7));

        game.wait_until_saved();
        (Connection::open(&path).unwrap())
            .execute_batch(FILL_DISK)
            .unwrap();
        game.player(&client).body.position[0] += 1.0;
        let error = game.simulation.stop().unwrap_err().to_string();
        assert!(error.contains("NOT SAVED"), "{error}");
        assert!(error.contains("the disk is full"), "{error}");
    }

    #[test]
    fn a_kill_loses_the_last_second_at_most_and_never_half_of_an_action() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("world.db");
        let mut game = Game::open(&path);
        let mut client = game.join("Ann");
        game.load(&mut client);
        let ground = ground(&game);
        game.wait_until_saved();
        game.dig_down(&mut client, ground);
        let stock = game.stock();
        // While nothing is being written, the next write starts within a second.
        let mut idle = 0;
        game.wait_until("the save", |simulation| {
            idle += u64::from(!simulation.saver.as_ref().unwrap().is_writing());
            simulation.world.unsaved.iter().next().is_none()
        });
        assert!(idle <= STEPS_PER_SAVE + 1, "{idle}");
        // Too late to be saved.
        game.simulation.next_save = u64::MAX;
        let below = beside(ground, 0, -1, 0);
        game.dig_down(&mut client, below);
        assert_eq!(game.carried(&client), [("dirt".to_owned(), 2)]);
        game.kill();

        let mut game = Game::open(&path);
        assert_eq!(game.stock(), stock);
        let mut client = game.join("Ann");
        game.load(&mut client);
        assert_eq!(game.carried(&client), [("dirt".to_owned(), 1)]);
        assert_eq!(game.simulation.world.block(ground), Some(AIR));
        assert_ne!(game.simulation.world.block(below), Some(AIR));
    }

    #[test]
    fn a_kill_never_separates_what_is_stored_from_what_is_carried() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("world.db");
        let mut game = Game::open(&path);
        let mut client = game.join("Ann");
        game.load(&mut client);
        let chest = game.add_storage();
        let wood = game.number("wood");
        game.give(&client, &[("wood", 9)]);
        let stock = game.stock();
        game.run(&mut client, open(chest));
        for (saved, lost, left) in [
            (put(chest, wood, 6), put(chest, wood, 3), 3),
            (take(chest, wood, 6), put(chest, wood, 9), 9),
        ] {
            game.run(&mut client, open(chest));
            game.run(&mut client, saved);
            game.wait_until_saved();
            // Too late to be saved.
            game.simulation.next_save = u64::MAX;
            game.run(&mut client, lost);
            assert_ne!(game.player(&client).inventory.count("wood"), left);
            game.kill();

            game = Game::open(&path);
            assert_eq!(game.stock(), stock);
            client = game.join("Ann");
            game.load(&mut client);
            assert_eq!(game.player(&client).inventory.count("wood"), left);
        }

        // A failed write is tried again with the contents, also at the end.
        game.run(&mut client, open(chest));
        game.wait_until_saved();
        let other = Connection::open(&path).unwrap();
        other.execute_batch(FILL_DISK).unwrap();
        game.run(&mut client, put(chest, wood, 5));
        game.wait_until("a failed write", |simulation| {
            simulation.saver.as_ref().unwrap().failures() > 0
        });
        other.execute_batch("DROP TRIGGER full").unwrap();
        game.simulation.stop().unwrap();
        let mut game = Game::open(&path);
        assert_eq!(game.stored(chest), owned([("wood", 5)]));
        assert_eq!(game.stock(), stock);
    }
}
