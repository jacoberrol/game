//! Blocks that hold items: opening them and moving items.

use std::num::NonZeroU32;

use game_core::inventory::Inventory;
use game_core::position::BlockPos;
use game_proto::{BlockPosition, MoveItems};

use super::player::Player;
use super::{Simulation, block_pos};

impl Simulation {
    pub(super) fn open_storage(&mut self, index: usize, block: BlockPosition) {
        let player = &self.players[index];
        let target = self.target(player).map(|target| target.block);
        let Some(pos) = target.filter(|&pos| block_pos(block) == Some(pos)) else {
            return;
        };
        if self.contents(pos).is_some() && self.may_change(index, pos) {
            let player = &mut self.players[index];
            player.open_storage = Some(pos);
            player.needs_storage = true;
        }
    }

    /// Everything in a storage with room up to its limit, or `None` if there is no storage.
    pub(super) fn contents(&self, pos: BlockPos) -> Option<Inventory> {
        let limit = self.rules.storage_limit(self.world.block(pos)?)?;
        let contents = self.storages.get(&pos).cloned();
        Some(contents.unwrap_or(Inventory::new(limit)).with_limit(limit))
    }

    /// The storage that a player has open, if it is still there and in reach, and the player may
    /// still use it.
    fn usable_storage(&self, player: &Player) -> Option<(BlockPos, Inventory)> {
        let eye = self.movement.eye(player.body.position);
        let pos = (player.open_storage)
            .filter(|&pos| self.rules.reaches(eye, pos))
            .filter(|&pos| self.plots.may_change(&player.name, pos))?;
        Some((pos, self.contents(pos)?))
    }

    pub(super) fn move_items(&mut self, index: usize, items: MoveItems) {
        let MoveItems {
            storage,
            item,
            count,
            put_in,
        } = items;
        let Some((pos, mut contents)) = self.usable_storage(&self.players[index]) else {
            return;
        };
        if storage.and_then(block_pos) != Some(pos) {
            return;
        }
        let id = u16::try_from(item).ok().and_then(|n| self.numbers.id(n));
        let (Some(id), Some(count)) = (id, NonZeroU32::new(count)) else {
            return;
        };
        let player = &mut self.players[index];
        let moved = if put_in {
            player.inventory.move_to(&mut contents, id, count)
        } else {
            contents.move_to(&mut player.inventory, id, count)
        };
        if moved.is_err() {
            return;
        }
        player.inventory_changed();
        if contents.total() == 0 {
            self.storages.remove(&pos);
        } else {
            self.storages.insert(pos, contents);
        }
        self.unsaved_storages.add(pos);
        for player in &mut self.players {
            player.needs_storage |= player.open_storage == Some(pos);
        }
    }

    /// Closes the storages that players can no longer use.
    pub(super) fn close_storages(&mut self) {
        for index in 0..self.players.len() {
            let player = &self.players[index];
            if let Some(pos) = player.open_storage
                && self.usable_storage(player).is_none()
            {
                // Says why, if it is about the land.
                self.may_change(index, pos);
                self.players[index].lose_storage();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use game_core::catalog::AIR;
    use game_proto::input::Action;
    use game_proto::{CloseStorage, Input, Refusal};
    use tempfile::TempDir;

    use super::*;
    use crate::simulation::position;
    use crate::simulation::tests::game::*;
    use crate::{Config, OUTBOUND_QUEUE, WorldFile, built_in_items};

    #[test]
    fn items_move_both_ways_and_everyone_who_looks_sees_it() {
        let mut game = Game::start();
        let (mut ann, mut ben) = (game.join("Ann"), game.join("Ben"));
        game.load(&mut ann);
        game.load(&mut ben);
        let chest = game.add_storage();
        game.give(&ann, &[("wood", 30), ("stone", 5)]);
        game.give(&ben, &[("wood", 1)]);
        let [wood, stone] = ["wood", "stone"].map(|id| game.number(id));

        game.run(&mut ann, open(chest));
        assert_eq!(ann.storage, Some((chest, HashMap::new())));
        game.run(&mut ann, put(chest, wood, 10));
        game.run(&mut ann, put(chest, stone, 5));
        assert_eq!(game.carried(&ann), owned([("wood", 20)]));
        assert_eq!(game.stored(chest), owned([("stone", 5), ("wood", 10)]));
        ben.read();
        assert_eq!(ben.storage, None);

        // Everything that is there already, and what the other one does.
        game.run(&mut ben, open(chest));
        game.assert_knows_everything(&mut ben);
        game.run(&mut ben, take(chest, wood, 4));
        game.assert_knows_everything(&mut ben);
        game.assert_knows_everything(&mut ann);
        assert_eq!(game.stored(chest), owned([("stone", 5), ("wood", 6)]));
        assert_eq!(game.carried(&ben), owned([("wood", 5)]));

        // No longer after closing it, and nothing can be moved.
        let closed = ann.storage.clone();
        game.run(&mut ann, Some(Action::CloseStorage(CloseStorage {})));
        game.run(&mut ann, put(chest, wood, 1));
        game.run(&mut ben, take(chest, stone, 5));
        ann.read();
        assert_eq!(ann.storage, closed);
        assert_eq!(game.carried(&ann), owned([("wood", 20)]));
        // Empty again.
        game.run(&mut ben, take(chest, wood, 6));
        assert_eq!(ben.storage, Some((chest, HashMap::new())));
        assert_eq!(game.carried(&ben), owned([("stone", 5), ("wood", 11)]));
        assert!(game.simulation.storages.is_empty());
    }

    #[test]
    fn two_players_who_take_the_same_items_get_them_once() {
        let mut game = Game::start();
        let mut clients = [game.join("Ann"), game.join("Ben")];
        let chest = {
            clients.iter_mut().for_each(|client| game.load(client));
            game.add_storage()
        };
        game.give(&clients[0], &[("wood", 10)]);
        let wood = game.number("wood");
        for client in &mut clients {
            game.run(client, open(chest));
        }
        game.run(&mut clients[0], put(chest, wood, 10));
        let before = game.stock();

        for client in &mut clients {
            let action = take(chest, wood, 6);
            client.send(Input { action, ..DOWN });
        }
        game.simulation.step();

        assert_eq!(game.stock(), before);
        assert_eq!(game.carried(&clients[0]), owned([("wood", 6)]));
        assert_eq!(game.carried(&clients[1]), []);
        for client in &mut clients {
            game.assert_knows_everything(client);
        }

        // The same with the last free places.
        for client in &clients {
            game.give(client, &[("wood", 4000)]);
        }
        game.run(&mut clients[0], put(chest, wood, 996));
        for client in &mut clients {
            let action = put(chest, wood, 2500);
            client.send(Input { action, ..DOWN });
        }
        game.simulation.step();
        assert_eq!(game.stored(chest), owned([("wood", 3500)]));
        assert_eq!(game.carried(&clients[0]), owned([("wood", 504)]));
        assert_eq!(game.carried(&clients[1]), owned([("wood", 4000)]));
    }

    #[test]
    fn moves_that_are_not_allowed_change_nothing() {
        let mut game = Game::start();
        let mut client = game.join("Ann");
        game.load(&mut client);
        let chest = game.add_storage();
        let other = beside(chest, 1, 0, 0);
        let block = game.number("storage");
        game.simulation.change_block(other, block);
        let [wood, stone, dirt] = ["wood", "stone", "dirt"].map(|id| game.number(id));
        let contents = [("stone".to_owned(), 4500), ("wood".to_owned(), 498)];
        let contents = Inventory::with_items(0, contents).unwrap();
        game.simulation.storages.insert(chest, contents);
        game.give(&client, &[("dirt", 3), ("wood", 990)]);
        let before = game.stock();
        let carried = game.carried(&client);

        // Not open yet, not looked at, no storage, and nowhere.
        let beyond = Action::OpenStorage(BlockPosition { x: -1, y: 0, z: 0 });
        for action in [
            take(chest, wood, 1),
            open(other),
            take(other, wood, 1),
            open(beside(chest, 0, -1, 0)),
            Some(beyond),
        ] {
            game.run(&mut client, action);
            assert_eq!(client.storage, None);
            assert_eq!(game.carried(&client), carried);
        }
        let up = Input {
            action: open(chest),
            pitch: 1.0,
            ..DOWN
        };
        client.send(up);
        game.simulation.step();
        assert!(game.player(&client).open_storage.is_none());

        game.run(&mut client, open(chest));
        assert!(client.storage.is_some());
        let odd = |item, storage| {
            Some(Action::MoveItems(MoveItems {
                storage,
                item,
                count: 1,
                put_in: true,
            }))
        };
        let tries = [
            // More than fits.
            put(chest, dirt, 3),
            take(chest, wood, 8),
            // More than there is.
            put(chest, dirt, 4),
            take(chest, wood, 499),
            put(chest, stone, 1),
            take(chest, dirt, 1),
            put(chest, wood, u32::MAX),
            take(chest, wood, u32::MAX),
            // Nothing.
            put(chest, wood, 0),
            take(chest, wood, 0),
            // Not the open one.
            put(other, wood, 1),
            take(other, wood, 1),
            odd(wood.into(), None),
            odd(wood.into(), Some(BlockPosition { x: 0, y: -1, z: 0 })),
            // Numbers that no item has.
            put(chest, AIR, 1),
            put(chest, 999, 1),
            odd(u32::from(wood) + 65_536, Some(position(chest))),
        ];
        for (index, action) in tries.into_iter().enumerate() {
            game.run(&mut client, action);
            assert_eq!(game.carried(&client), carried, "{index}");
            assert_eq!(game.stock(), before, "{index}");
        }
        game.assert_knows_everything(&mut client);

        // Exactly what fits.
        game.run(&mut client, put(chest, dirt, 2));
        assert_eq!(game.simulation.storages[&chest].total(), 5000);
        game.run(&mut client, take(chest, wood, 9));
        assert_eq!(game.player(&client).inventory.total(), 1000);
        assert_eq!(game.stock(), before);
    }

    #[test]
    fn a_storage_out_of_reach_is_closed() {
        let mut game = Game::start();
        let mut client = game.join("Ann");
        game.load(&mut client);
        let chest = game.add_storage();
        game.give(&client, &[("wood", 9)]);
        let wood = game.number("wood");
        game.run(&mut client, open(chest));
        // Without looking at it.
        let away = |action| Input {
            action,
            pitch: 1.0,
            ..DOWN
        };
        client.send(away(put(chest, wood, 2)));
        game.simulation.step();
        client.read();
        assert_eq!(game.stored(chest), owned([("wood", 2)]));

        // The move comes in the step in which it is found out.
        game.player(&client).body.position[1] += 8.0;
        client.send(away(put(chest, wood, 2)));
        game.simulation.step();
        client.read();
        assert_eq!(game.stored(chest), owned([("wood", 2)]));
        assert_eq!((client.storage.take(), client.lost_storages), (None, 1));
        // It stays closed for whoever comes back.
        game.player(&client).body = game.simulation.spawn;
        game.run(&mut client, put(chest, wood, 2));
        assert_eq!(game.stored(chest), owned([("wood", 2)]));
        assert_eq!((client.storage.take(), client.lost_storages), (None, 1));
        game.run(&mut client, open(chest));
        game.assert_knows_everything(&mut client);

        // Another connection starts without one.
        let mut new = game.join("Ann");
        game.load(&mut new);
        game.run(&mut new, take(chest, wood, 2));
        assert_eq!(game.stored(chest), owned([("wood", 2)]));
        assert_eq!(new.storage, None);
    }

    #[test]
    fn a_storage_is_dug_only_when_it_is_empty() {
        let mut game = Game::start();
        let (mut ann, mut ben) = (game.join("Ann"), game.join("Ben"));
        game.load(&mut ann);
        game.load(&mut ben);
        let chest = game.add_storage();
        game.give(&ann, &[("wood", 1)]);
        let wood = game.number("wood");
        let block = game.number("storage");
        for client in [&mut ann, &mut ben] {
            game.run(client, open(chest));
        }
        game.run(&mut ann, put(chest, wood, 1));
        let before = game.stock();
        let digs = Input {
            action: dig(chest),
            ..DOWN
        };
        for _ in 0..70 {
            assert!(!game.act(&mut ann, digs, chest));
        }
        assert_eq!(game.stock(), before);
        assert_eq!(ann.refusal, Some(Refusal::StorageNotEmpty));

        // Ben puts something in just before it would be gone.
        game.run(&mut ben, take(chest, wood, 1));
        assert!(!game.act(&mut ann, DOWN, chest));
        for _ in 0..19 {
            assert!(!game.act(&mut ann, digs, chest));
        }
        game.run(&mut ben, put(chest, wood, 1));
        assert!(!game.act(&mut ann, digs, chest));

        // The other way round, there is nothing to put it into any more.
        game.run(&mut ben, take(chest, wood, 1));
        assert!(!game.act(&mut ann, DOWN, chest));
        for _ in 0..19 {
            assert!(!game.act(&mut ann, digs, chest));
        }
        // Makes room, so that he is told at once.
        ben.read();
        ann.send(digs);
        ben.send(Input {
            action: put(chest, wood, 1),
            ..DOWN
        });
        game.simulation.step();
        assert_eq!(game.block(chest), AIR);
        assert_eq!(game.stock(), before);
        assert_eq!(game.carried(&ben), owned([("wood", 1)]));
        for client in [&mut ann, &mut ben] {
            client.read();
            assert_eq!((&client.storage, client.lost_storages), (&None, 1));
        }

        // Another one there is not the same.
        assert!(game.simulation.world.set_block(chest, block));
        game.run(&mut ben, put(chest, wood, 1));
        assert_eq!(game.stock().0["wood"], before.0["wood"]);
        assert_eq!(game.carried(&ben), owned([("wood", 1)]));
        // Also if it comes in the same step.
        game.run(&mut ben, open(chest));
        assert!(ben.storage.is_some());
        game.simulation.change_block(chest, AIR);
        game.simulation.change_block(chest, block);
        game.run(&mut ben, put(chest, wood, 1));
        assert_eq!((&ben.storage, ben.lost_storages), (&None, 2));
        assert_eq!(game.carried(&ben), owned([("wood", 1)]));
    }

    #[test]
    fn contents_are_kept_while_the_item_is_no_storage() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("world.db");
        let start = |behavior: &str| {
            let mut items = built_in_items();
            let now = "storage = { limit = 5000 }";
            let (_, text) = (items.iter_mut().find(|(_, text)| text.contains(now))).unwrap();
            *text = text.replace(now, behavior);
            Game::with(Config {
                world: Some(WorldFile::open_with_items(&path, None, items).unwrap()),
                ..Config::default()
            })
        };
        let mut game = start("storage = { limit = 5000 }");
        let mut client = game.join("Ann");
        game.load(&mut client);
        let chest = game.add_storage();
        let wood = game.number("wood");
        game.give(&client, &[("wood", 600)]);
        game.run(&mut client, open(chest));
        game.run(&mut client, put(chest, wood, 500));
        let stock = game.stock();
        game.simulation.stop().unwrap();

        let mut game = start("");
        let mut client = game.join("Ann");
        game.load(&mut client);
        game.run(&mut client, open(chest));
        assert_eq!(client.storage, None);
        game.run(&mut client, take(chest, wood, 1));
        let digs = Input {
            action: dig(chest),
            ..DOWN
        };
        for _ in 0..50 {
            assert!(!game.act(&mut client, digs, chest));
        }
        assert_eq!(game.stock(), stock);
        game.simulation.stop().unwrap();

        // It comes back with less room, so items can only be taken out at first.
        let mut game = start("storage = { limit = 400 }");
        let mut client = game.join("Ann");
        game.load(&mut client);
        assert_eq!(game.stock(), stock);
        game.run(&mut client, open(chest));
        game.run(&mut client, put(chest, wood, 1));
        assert_eq!(game.stored(chest), owned([("wood", 500)]));
        game.run(&mut client, take(chest, wood, 101));
        game.run(&mut client, put(chest, wood, 2));
        assert_eq!(game.stored(chest), owned([("wood", 399)]));
        game.run(&mut client, put(chest, wood, 1));
        assert_eq!(game.stored(chest), owned([("wood", 400)]));
        assert_eq!(game.stock(), stock);
    }

    #[test]
    fn contents_wait_while_the_queue_is_full() {
        let mut game = Game::start();
        let (mut slow, mut fast) = (game.join("slow"), game.join("fast"));
        game.load(&mut slow);
        game.load(&mut fast);
        let chest = game.add_storage();
        let wood = game.number("wood");
        game.give(&fast, &[("wood", 9)]);
        for client in [&mut slow, &mut fast] {
            game.run(client, open(chest));
        }
        while slow.messages.len() < OUTBOUND_QUEUE {
            game.simulation.step();
            fast.read();
        }

        game.run(&mut fast, put(chest, wood, 1));
        game.run(&mut fast, put(chest, wood, 2));
        // The network can make room at any moment, and then this keeps positions back.
        assert!(game.player(&slow).lacks_changes());
        slow.read();
        assert_eq!(slow.storage, Some((chest, HashMap::new())));
        game.simulation.step();
        slow.read();
        assert_eq!(slow.storage.as_ref().unwrap().1[&wood.into()], 3);
        assert!(!game.player(&slow).lacks_changes());

        // The same when it is closed.
        while slow.messages.len() < OUTBOUND_QUEUE {
            game.simulation.step();
            fast.read();
        }
        game.simulation.change_block(chest, AIR);
        game.simulation.step();
        game.player(&slow).changed.clear();
        assert!(game.player(&slow).lacks_changes());
        slow.read();
        assert!(slow.storage.is_some());
        game.simulation.step();
        slow.read();
        assert_eq!((&slow.storage, slow.lost_storages), (&None, 1));
        assert!(!game.player(&slow).lacks_changes());
    }
}
