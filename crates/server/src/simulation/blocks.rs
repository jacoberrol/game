//! What players do with blocks: digging, placing and turning doors.

use std::num::NonZeroU32;

use game_core::building::Target;
use game_core::catalog::{AIR, ItemCounts};
use game_core::position::BlockPos;
use game_proto::{BlockPosition, Place, Refusal, TurnDoor};

use super::player::{Digging, Work};
use super::{Simulation, block_pos};
use crate::world::ColumnPos;

impl Simulation {
    /// Digs for one step. `digging` is what the player's last input dug.
    pub(super) fn dig(&mut self, index: usize, block: BlockPosition, digging: Option<Digging>) {
        let player = &self.players[index];
        let Some(Target { block: pos, .. }) = self.target(player) else {
            return;
        };
        if block_pos(block) != Some(pos) || !self.may_change(index, pos) {
            return;
        }
        let block_there = self.world.block(pos);
        let Some(dig) = block_there.and_then(|block| self.rules.dig(block)) else {
            return;
        };
        let work = Work::Dig(pos);
        let steps = Digging::count(digging, work);
        let player = &mut self.players[index];
        if steps < player.inventory.dig_steps(&self.catalog, dig) {
            player.digging = Some(Digging { work, steps });
        } else if self.storages.contains_key(&pos) {
            // What is in a block would be lost, also if it is no storage any more.
            player.refuse(Refusal::StorageNotEmpty);
        } else if player.inventory.add(&dig.gives).is_err() {
            player.refuse(Refusal::InventoryFull);
        } else {
            player.inventory_changed();
            self.change_block(pos, AIR);
            if let Some(block) = block_there {
                self.cut_tree(pos, block);
            }
        }
    }

    pub(super) fn place(&mut self, index: usize, Place { item, position }: Place) {
        let player = &self.players[index];
        let yaw = player.look.yaw;
        let Some(target) = self.target(player) else {
            return;
        };
        let (Some(place), Some(side)) = (target.in_front(), target.side) else {
            return;
        };
        if position.and_then(block_pos) != Some(place) || !self.may_change(index, place) {
            return;
        }
        let player = &self.players[index];
        let Ok(block) = u16::try_from(item) else {
            return;
        };
        let Some(id) = self.numbers.id(block) else {
            return;
        };
        let players = self.positions();
        let builder = player.body.position;
        let block_at = |pos| self.world.block(pos);
        let can_place = |players: &[_]| {
            (self.rules).can_place(&self.movement, block, place, builder, players, block_at)
        };
        if !can_place(&players) {
            // The player's own body is in the way in ordinary play, when jumping to build below.
            if can_place(&[]) {
                self.players[index].refuse(Refusal::SomeoneThere);
            }
            return;
        }
        let block = self.rules.placed(block, yaw, side, place, block_at);
        let one = ItemCounts::from([(id.to_owned(), NonZeroU32::MIN)]);
        let player = &mut self.players[index];
        if player.inventory.take(&one).is_ok() {
            player.inventory_changed();
            self.change_block(place, block);
        }
    }

    /// Where all players are.
    pub(super) fn positions(&self) -> Vec<[f64; 3]> {
        let positions = self.players.iter().map(|player| player.body.position);
        positions.collect()
    }

    pub(super) fn turn_door(&mut self, index: usize, TurnDoor { position, open }: TurnDoor) {
        let target = self.target(&self.players[index]).map(|target| target.block);
        let Some(pos) = target.filter(|&pos| position.and_then(block_pos) == Some(pos)) else {
            return;
        };
        // All blocks of a door are above each other, so they are in the same plot.
        if !self.may_change(index, pos) {
            return;
        }
        let (players, block_at) = (self.positions(), |pos| self.world.block(pos));
        let parts = (self.rules).turn_door(&self.movement, pos, open, &players, block_at);
        let Some(parts) = parts else {
            let is_door = |block| self.rules.is_open(block).is_some();
            if self.world.block(pos).is_some_and(is_door) {
                self.players[index].refuse(Refusal::DoorwayNotClear);
            }
            return;
        };
        for (part, block) in parts {
            if self.world.block(part) != Some(block) {
                self.change_block(part, block);
            }
        }
    }

    /// Changes a block that is loaded, for everyone who has its column.
    pub(super) fn change_block(&mut self, pos: BlockPos, block: u16) {
        let changed = self.world.set_block(pos, block);
        assert!(changed, "only loaded blocks are changed");
        let column = ColumnPos::of(pos.chunk());
        for player in &mut self.players {
            // Even if the next block there is of the same kind, it is a new one.
            player
                .digging
                .take_if(|digging| digging.work == Work::Dig(pos));
            if player.open_storage == Some(pos) {
                player.lose_storage();
            }
            // Those who get the column later get it with the change.
            if player.columns.contains(&column) {
                player.changed.insert(pos, block);
            }
        }
        self.make_room_for_animals(pos);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use game_core::WORLD_HEIGHT;
    use game_core::block::{BlockState, Facing};
    use game_proto::Input;
    use game_proto::input::Action;
    use rusqlite::Connection;
    use tempfile::TempDir;

    use super::*;
    use crate::Config;
    use crate::simulation::player::MAX_WAITING_INPUTS;
    use crate::simulation::position;
    use crate::simulation::tests::game::*;

    #[test]
    fn everyone_near_sees_what_is_dug_and_placed() {
        let mut game = Game::start();
        let (mut ann, mut ben) = (game.join("Ann"), game.join("Ben"));
        game.load(&mut ann);
        game.load(&mut ben);
        game.player(&ben).body.position[0] += 3.0;
        let ground = ground(&game);
        let (grass, dirt) = (game.number("grass"), game.number("dirt"));
        assert_eq!(game.block(ground), grass);

        // Half a second, and grass gives dirt.
        assert_eq!(game.dig_down(&mut ann, ground), 10);
        assert_eq!(game.carried(&ann), [("dirt".to_owned(), 1)]);

        // The block above the ground beside the hole, seen from inside the hole.
        for _ in 0..20 {
            ann.send(DOWN);
            game.simulation.step();
        }
        let side = beside(ground, 1, 0, 0);
        let input = Input {
            yaw: std::f64::consts::FRAC_PI_2,
            pitch: -0.5,
            ..DOWN
        };
        let input = |action| Input { action, ..input };
        assert_eq!(game.block(side), grass);
        while !game.act(&mut ann, input(dig(side)), side) {}
        assert_eq!(game.carried(&ann), [("dirt".to_owned(), 2)]);
        assert!(game.act(&mut ann, input(place(dirt, side)), side));
        assert_eq!(game.block(side), dirt);
        assert_eq!(game.carried(&ann), [("dirt".to_owned(), 1)]);

        for client in [&mut ann, &mut ben] {
            game.assert_knows_everything(client);
            assert_eq!(client.changed, HashMap::from([(ground, AIR), (side, dirt)]));
        }
        let mut late = game.join("late");
        game.load(&mut late);
        assert!(late.changed.is_empty());
        game.assert_knows_everything(&mut late);
        // Tools make it faster, and what is carried at the end counts.
        game.give(&ben, &[("better_tools", 1)]);
        let ground = beside(ground, 3, 0, 0);
        assert_eq!(game.dig_down(&mut ben, ground), 4);
    }

    #[test]
    fn only_inputs_in_a_row_dig_a_block() {
        let mut game = Game::start();
        let mut client = game.join("Ann");
        game.load(&mut client);
        let ground = ground(&game);
        let digs = Input {
            action: dig(ground),
            ..DOWN
        };
        let away = Input { pitch: 0.0, ..digs };
        let other = Input {
            action: dig(beside(ground, 0, -1, 0)),
            ..DOWN
        };
        let crafts = Input {
            action: game.craft("planks", 1),
            ..DOWN
        };
        for interruption in [DOWN, away, other, crafts] {
            for _ in 0..9 {
                assert!(!game.act(&mut client, digs, ground));
            }
            assert!(!game.act(&mut client, interruption, ground));
        }

        // Someone changes the block, also to the same kind.
        for _ in 0..9 {
            assert!(!game.act(&mut client, digs, ground));
        }
        let grass = game.block(ground);
        game.simulation.change_block(ground, AIR);
        game.simulation.change_block(ground, grass);
        for _ in 0..9 {
            assert!(!game.act(&mut client, digs, ground));
        }

        // Skipped inputs do not count and do not interrupt.
        game.player(&client).allowance = 0;
        for _ in 0..20 {
            client.send(DOWN);
        }
        for _ in 0..MAX_WAITING_INPUTS {
            client.send(digs);
        }
        // One of those that only look runs first, so the row starts after it.
        game.player(&client).allowance = 0;
        game.simulation.step();
        assert_eq!(game.player(&client).waiting.len(), MAX_WAITING_INPUTS);
        assert!(game.player(&client).digging.is_none());
        for _ in 0..4 {
            game.simulation.step();
        }
        for _ in 0..20 {
            client.send(Input { number: 0, ..digs });
        }
        let before = game.player(&client).digging.as_ref().unwrap().steps;
        assert_eq!(before, 4);
        game.simulation.step();
        // Sixteen were skipped, and one ran.
        assert_eq!(game.player(&client).digging.as_ref().unwrap().steps, 5);
        let steps = (0..100).take_while(|_| {
            game.simulation.step();
            game.block(ground) != AIR
        });
        assert_eq!(steps.count(), 4);
    }

    #[test]
    fn two_players_who_dig_one_block_get_its_items_once() {
        let mut game = Game::start();
        let (mut ann, mut ben) = (game.join("Ann"), game.join("Ben"));
        game.load(&mut ann);
        game.load(&mut ben);
        let ground = ground(&game);
        let digs = Input {
            action: dig(ground),
            ..DOWN
        };
        for _ in 0..12 {
            ann.send(digs);
            ben.send(digs);
            game.simulation.step();
        }
        assert_eq!(game.block(ground), AIR);
        assert_eq!(game.carried(&ann), [("dirt".to_owned(), 1)]);
        assert_eq!(game.carried(&ben), []);
    }

    #[test]
    fn a_block_stays_until_its_items_fit() {
        let mut game = Game::start();
        let mut client = game.join("Ann");
        game.load(&mut client);
        let ground = ground(&game);
        let digs = Input {
            action: dig(ground),
            ..DOWN
        };
        let mut step = 0;
        // As after the limit was lowered.
        for count in [1000, 5000] {
            game.give(&client, &[("wood", count)]);
            for _ in 0..25 {
                step += 1;
                assert!(!game.act(&mut client, digs, ground));
                // Told each time that it would be gone.
                let full = (step % 10 == 0).then_some(Refusal::InventoryFull);
                assert_eq!(client.refusal.take(), full, "{step}");
            }
            assert_eq!(game.carried(&client), [("wood".to_owned(), count)]);
        }
        assert!(!game.act(&mut client, DOWN, ground));
        // It is tried again only after another full row.
        for _ in 0..10 {
            assert!(!game.act(&mut client, digs, ground));
        }
        game.give(&client, &[("wood", 999)]);
        assert_eq!(game.dig_down(&mut client, ground), 10);
        let full = [("dirt".to_owned(), 1), ("wood".to_owned(), 999)];
        assert_eq!(game.carried(&client), full);

        // What gives nothing always fits.
        game.give(&client, &[("wood", 5000)]);
        let leaves = game.number("leaves");
        assert!(game.simulation.world.set_block(ground, leaves));
        game.dig_down(&mut client, ground);
        assert_eq!(game.block(ground), AIR);
    }

    #[test]
    fn actions_that_are_not_allowed_change_nothing() {
        let mut game = Game::start();
        let (mut client, other) = (game.join("Ann"), game.join("Ben"));
        game.load(&mut client);
        let ground = ground(&game);
        let [dirt, stone, wood, brick] =
            ["dirt", "stone", "wood", "stone_brick"].map(|id| game.number(id));
        let items = [("dirt", 2), ("wood", 2)];
        game.give(&client, &items);
        // A wall two blocks to the east, and Ben in front of it.
        let feet = beside(ground, 0, 1, 0);
        for y in 0..3 {
            for x in 1..3 {
                let block = if x == 2 { brick } else { AIR };
                assert!(
                    game.simulation
                        .world
                        .set_block(beside(feet, x, y, 0), block)
                );
            }
        }
        game.player(&other).body.position[0] += 1.0;
        let before = game.stock();
        let land = |game: &Game| -> Vec<_> {
            let blocks = (-6..6).flat_map(|x| (-6..6).map(move |y| (x, y)));
            let blocks = blocks.flat_map(|(x, y)| (-6..6).map(move |z| (x, y, z)));
            blocks
                .map(|(x, y, z)| game.block(beside(feet, x, y, z)))
                .collect()
        };
        let land_before = land(&game);

        let east = Input {
            yaw: std::f64::consts::FRAC_PI_2,
            ..DOWN
        };
        let level = Input { pitch: 0.0, ..east };
        let wall = beside(feet, 2, 1, 0);
        let in_front = beside(feet, 1, 1, 0);
        let none = |x| Some(BlockPosition { x, y: 0, z: 0 });
        let odd = |item, position| Some(Action::Place(Place { item, position }));
        let tries = [
            // Behind the wall, somewhere else, and nowhere.
            (level, dig(beside(wall, 1, 0, 0))),
            (level, dig(ground)),
            (level, Some(Action::Dig(none(i32::MIN).unwrap()))),
            (level, Some(Action::Dig(none(5000).unwrap()))),
            // Ben is there, and so is Ann.
            (level, place(dirt, in_front)),
            (DOWN, place(dirt, feet)),
            // Not carried, no block, air and numbers that no item has.
            (level, place(stone, in_front)),
            (level, place(brick, in_front)),
            (level, place(wood, in_front)),
            (level, place(AIR, in_front)),
            // Turned already.
            (level, place(dirt | 1 << 13, in_front)),
            (level, odd(999, none(5))),
            (level, odd(70_000, Some(position(in_front)))),
            (
                level,
                odd(u32::from(dirt) + 65_536, Some(position(in_front))),
            ),
            (level, odd(dirt.into(), None)),
            (level, odd(dirt.into(), none(-1))),
        ];
        for (index, (look, action)) in tries.into_iter().enumerate() {
            for _ in 0..30 {
                client.send(Input { action, ..look });
                game.simulation.step();
                client.read();
            }
            assert!(land(&game) == land_before, "{index}");
            // Only where someone else is in the way of a real block.
            let told = client.refusal.take();
            let blocks = [dirt, brick].map(|block| place(block, in_front));
            let is_ben_in_the_way = look == level && blocks.contains(&action);
            let why = is_ben_in_the_way.then_some(Refusal::SomeoneThere);
            assert_eq!(told, why, "{index}");
            assert_eq!(game.stock(), before, "{index}");
        }
        let odd_looks = [f64::NAN, f64::INFINITY, 1e300];
        for yaw in odd_looks {
            for pitch in odd_looks {
                let action = place(dirt, feet);
                client.send(Input {
                    yaw,
                    pitch,
                    action,
                    ..DOWN
                });
                game.simulation.step();
            }
        }
        assert!(land(&game) == land_before);

        // Ann is still connected, and once Ben is gone, there is room.
        client.read();
        game.player(&other).body.position[0] -= 1.0;
        // But not in another place than the one that the player looks at.
        for elsewhere in [beside(in_front, 0, 1, 0), wall] {
            let action = place(dirt, elsewhere);
            assert!(!game.act(&mut client, Input { action, ..level }, in_front));
        }
        assert!(land(&game) == land_before);
        assert!(game.act(
            &mut client,
            Input {
                action: place(dirt, in_front),
                ..level
            },
            in_front
        ));
        assert_eq!(game.block(in_front), dirt);
    }

    /// Looks at a door that is one block above the feet, 2 blocks to the east.
    const EAST: Input = Input {
        yaw: std::f64::consts::FRAC_PI_2,
        pitch: 0.0,
        ..DOWN
    };

    /// A door of three blocks, 2 blocks to the east of the spawn. Nothing else is around. Returns
    /// where its lowest block is.
    fn build_door(game: &mut Game) -> BlockPos {
        let feet = beside(ground(game), 0, 1, 0);
        let door = BlockState {
            number: game.number("door"),
            facing: Facing::West,
            open: false,
        };
        for (x, z) in (-1..=6).flat_map(|x| (-1..=1).map(move |z| (x, z))) {
            for y in 0..5 {
                let is_door = (x, z) == (2, 0) && y < 3;
                let block = if is_door { door.value() } else { AIR };
                game.simulation.change_block(beside(feet, x, y, z), block);
            }
        }
        beside(feet, 2, 0, 0)
    }

    fn parts(game: &Game, door: BlockPos) -> [bool; 3] {
        [0, 1, 2].map(|up| {
            let state = BlockState::of(game.block(beside(door, 0, up, 0)));
            assert_eq!(state.number, game.number("door"));
            assert_eq!(state.facing, Facing::West);
            state.open
        })
    }

    #[test]
    fn a_door_turns_as_a_whole_and_everyone_near_sees_it() {
        let mut game = Game::start();
        let (mut ann, mut ben) = (game.join("Ann"), game.join("Ben"));
        game.load(&mut ann);
        game.load(&mut ben);
        let door = build_door(&mut game);
        let looked_at = beside(door, 0, 1, 0);
        let stock = game.stock();

        for open in [true, true, false, false, true] {
            ann.send(Input {
                action: turn(looked_at, open),
                ..EAST
            });
            game.simulation.step();
            assert_eq!(parts(&game, door), [open; 3]);
        }
        assert_eq!(game.stock(), stock);
        game.assert_knows_everything(&mut ann);
        game.assert_knows_everything(&mut ben);
        for up in 0..3 {
            let part = beside(door, 0, up, 0);
            assert_eq!(ben.changed[&part], game.block(part));
        }
    }

    #[test]
    fn a_door_stays_if_the_player_cannot_turn_it() {
        let mut game = Game::start();
        let mut ann = game.join("Ann");
        game.load(&mut ann);
        let door = build_door(&mut game);
        let looked_at = beside(door, 0, 1, 0);
        let mut check = |game: &mut Game, input: Input, action, expected| {
            ann.send(Input { action, ..input });
            game.simulation.step();
            ann.read();
            assert_eq!(parts(game, door), [expected; 3], "{action:?}");
            assert_eq!(ann.refusal, None);
        };

        // Another part than the one looked at, behind it, nowhere, and while looking elsewhere.
        check(&mut game, EAST, turn(door, true), false);
        check(
            &mut game,
            EAST,
            turn(beside(looked_at, 1, 0, 0), true),
            false,
        );
        let nowhere = Some(Action::TurnDoor(TurnDoor {
            position: None,
            open: true,
        }));
        check(&mut game, EAST, nowhere, false);
        check(&mut game, DOWN, turn(looked_at, true), false);
        // Something that is no door.
        let below = beside(door, -2, -1, 0);
        let block = game.block(below);
        check(&mut game, DOWN, turn(below, true), false);
        assert_eq!(game.block(below), block);
        // A wall in between, and too far away.
        let between = beside(looked_at, -1, 0, 0);
        game.simulation.change_block(between, block);
        check(&mut game, EAST, turn(looked_at, true), false);
        game.simulation.change_block(between, AIR);
        let id = game.simulation.players[0].id;
        let place = |game: &mut Game, x: f64, y: f64| {
            let player = (game.simulation.players.iter_mut()).find(|player| player.id == id);
            let body = &mut player.unwrap().body;
            let feet = [door.x(), door.y(), door.z()].map(f64::from);
            body.position = [feet[0] + x, feet[1] + y, feet[2] + 0.5];
            body.velocity = [0.0; 3];
        };
        place(&mut game, -9.0, 0.0);
        check(&mut game, EAST, turn(looked_at, true), false);
        place(&mut game, -1.5, 0.0);
        check(&mut game, EAST, turn(looked_at, true), true);
    }

    #[test]
    fn nobody_is_told_that_their_own_body_is_in_the_way() {
        let mut game = Game::start();
        let (mut ann, ben) = (game.join("Ann"), game.join("Ben"));
        game.load(&mut ann);
        let feet = beside(ground(&game), 0, 1, 0);
        let dirt = game.number("dirt");
        game.give(&ann, &[("dirt", 1)]);
        let place = Input {
            action: place(dirt, feet),
            ..DOWN
        };
        let mut refusal = |game: &mut Game| {
            assert!(!game.act(&mut ann, place, feet));
            ann.refusal.take()
        };
        // Both stand there, and then Ann alone.
        assert_eq!(refusal(&mut game), None);
        game.player(&ben).body.position[0] += 3.0;
        assert_eq!(refusal(&mut game), None);
        // Ann is just high enough, but Ben is not.
        game.player(&ben).body.position[0] -= 3.0;
        let id = game.simulation.players[0].id;
        assert_ne!(id, ben.id);
        let body = &mut game.simulation.players[0].body;
        body.position[1] += 1.1;
        assert_eq!(refusal(&mut game), Some(Refusal::SomeoneThere));
    }

    #[test]
    fn a_door_does_not_close_while_a_player_is_in_any_part_of_it() {
        let mut game = Game::start();
        let (mut ann, ben) = (game.join("Ann"), game.join("Ben"));
        game.load(&mut ann);
        let door = build_door(&mut game);
        let looked_at = beside(door, 0, 1, 0);
        let mut close = |game: &mut Game, open| {
            ann.send(Input {
                action: turn(looked_at, open),
                ..EAST
            });
            game.simulation.step();
            ann.read();
            (parts(game, door), ann.refusal.take())
        };
        assert_eq!(close(&mut game, true), ([true; 3], None));
        let feet = [door.x(), door.y(), door.z()].map(f64::from);
        // In the middle, with one shoulder, only with the head from below, and with the feet from
        // above. Ann still looks at the second block.
        for (x, y) in [(0.5, 0.0), (1.2, 0.0), (0.5, 2.5)] {
            let hold = |game: &mut Game| {
                let body = &mut game.player(&ben).body;
                body.position = [feet[0] + x, feet[1] + y, feet[2] + 0.5];
                body.velocity = [0.0; 3];
            };
            hold(&mut game);
            let blocked = ([true; 3], Some(Refusal::DoorwayNotClear));
            assert_eq!(close(&mut game, false), blocked, "{x} {y}");
        }
        // Right beside it is not in it.
        game.player(&ben).body.position = [feet[0] + 1.31, feet[1], feet[2] + 0.5];
        assert_eq!(close(&mut game, false), ([false; 3], None));
        // Nobody is moved, and opening works with someone there.
        game.player(&ben).body.position = [feet[0] + 0.5, feet[1], feet[2] + 0.5];
        assert_eq!(close(&mut game, true), ([true; 3], None));
    }

    #[test]
    fn blocks_are_placed_the_way_the_player_looks() {
        let mut game = Game::start();
        let mut ann = game.join("Ann");
        game.load(&mut ann);
        let [door, ladder, storage, dirt] =
            ["door", "ladder", "storage", "dirt"].map(|id| game.number(id));
        let feet = beside(ground(&game), 0, 1, 0);
        // Four walls around the player, with room for a block in front of each.
        for (x, z) in (-2_i32..=2).flat_map(|x| (-2_i32..=2).map(move |z| (x, z))) {
            for y in 0..4 {
                let is_wall = x.abs().max(z.abs()) == 2;
                let block = if is_wall { dirt } else { AIR };
                game.simulation.change_block(beside(feet, x, y, z), block);
            }
        }
        let quarter = std::f64::consts::FRAC_PI_2;
        for (turns, (x, z), facing) in [
            (0.0, (0, -1), Facing::South),
            (1.0, (1, 0), Facing::West),
            (2.0, (0, 1), Facing::North),
            (3.0, (-1, 0), Facing::East),
        ] {
            let ahead = Input {
                yaw: turns * quarter,
                ..EAST
            };
            let front = beside(feet, x, 1, z);
            for item in [door, ladder, storage, dirt] {
                game.give(
                    &ann,
                    &[("door", 2), ("ladder", 2), ("storage", 1), ("dirt", 2)],
                );
                let stock = game.stock();
                let action = place(item, front);
                assert!(game.act(&mut ann, Input { action, ..ahead }, front));
                let facing = if item == dirt { Facing::South } else { facing };
                let expected = BlockState {
                    number: item,
                    facing,
                    open: false,
                };
                assert_eq!(BlockState::of(game.block(front)), expected);
                assert_eq!(game.stock(), stock);
                assert_eq!(ann.changed[&front], expected.value());
                if item == storage {
                    // It is one, whatever way it faces.
                    let action = open(front);
                    ann.send(Input { action, ..ahead });
                    game.simulation.step();
                    ann.read();
                    assert_eq!(ann.storage, Some((front, HashMap::new())));
                }
                game.simulation.change_block(front, AIR);
                game.simulation.step();
                ann.read();
            }
        }
    }

    #[test]
    fn a_turned_block_gives_back_the_item_it_was_placed_with() {
        let mut game = Game::start();
        let mut ann = game.join("Ann");
        game.load(&mut ann);
        let ground = ground(&game);
        for id in ["door", "ladder", "storage"] {
            for facing in Facing::ALL {
                for open in [false, true] {
                    let number = game.number(id);
                    let block = BlockState {
                        number,
                        facing,
                        open: open && id == "door",
                    };
                    game.give(&ann, &[]);
                    game.simulation.change_block(ground, block.value());
                    let stock = game.stock();
                    game.dig_down(&mut ann, ground);
                    assert_eq!(game.carried(&ann), owned([(id, 1)]), "{block:?}");
                    assert_eq!(game.stock(), stock);
                }
            }
        }
    }

    #[test]
    fn unreadable_land_is_never_changed() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("world.db");
        let game = Game::open(&path);
        let ground = ground(&game);
        game.simulation.stop().unwrap();
        let chunk = ground.chunk();
        let sql = "INSERT INTO chunks (x, y, z, blocks) VALUES (?, ?, ?, x'64')";
        (Connection::open(&path).unwrap())
            .execute(sql, (chunk.x(), chunk.y(), chunk.z()))
            .unwrap();

        let mut game = Game::open(&path);
        let mut client = game.join("Ann");
        game.load(&mut client);
        game.give(&client, &[("dirt", 5)]);
        let dirt = game.number("dirt");
        let top = beside(ground, 0, WORLD_HEIGHT as i32 - 1 - ground.y() as i32, 0);
        for action in [
            dig(top),
            place(dirt, top),
            place(dirt, beside(top, 1, 0, 0)),
        ] {
            for _ in 0..30 {
                client.send(Input { action, ..DOWN });
                game.simulation.step();
            }
        }
        assert_eq!(game.simulation.world.block(top), None);
        assert!(game.simulation.world.unsaved.iter().next().is_none());
        assert_eq!(game.carried(&client), [("dirt".to_owned(), 5)]);
    }

    #[test]
    fn items_that_left_the_catalog_are_kept_and_not_placed() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("world.db");
        let mut game = Game::open(&path);
        game.visit("Ann");
        game.simulation.stop().unwrap();
        let file = Connection::open(&path).unwrap();
        file.execute_batch(
            "INSERT INTO items VALUES (500, 'gone');
             UPDATE items SET number = (SELECT count(*) FROM items) WHERE id = 'gone';
             INSERT INTO inventories SELECT 'Ann', number, 2000 FROM items WHERE id = 'gone';",
        )
        .unwrap();

        let mut game = Game::open(&path);
        let mut client = game.join("Ann");
        game.load(&mut client);
        let gone = game.number("gone");
        assert_eq!(client.inventory, HashMap::from([(gone.into(), 2000)]));
        let ground = ground(&game);
        let side = beside(ground, 1, 1, 0);
        assert!(game.simulation.world.set_block(side, AIR));
        let look = Input {
            yaw: std::f64::consts::FRAC_PI_2,
            pitch: -1.0,
            action: place(gone, side),
            ..DOWN
        };
        assert!(!game.act(&mut client, look, side));
        // There is no room either.
        assert_eq!(game.dig_down(&mut client, ground), 101);
        game.simulation.stop().unwrap();
        let sql = "SELECT count FROM inventories";
        let count: u32 = file.query_row(sql, [], |row| row.get(0)).unwrap();
        assert_eq!(count, 2000);
    }

    /// Puts a player into a hole at the bottom of the world: two blocks high, and two long to the
    /// east. Returns the lowest block below the player.
    fn go_to_the_bottom(game: &mut Game, client: &Client) -> BlockPos {
        let top = ground(game);
        let bottom = BlockPos::new(top.x() as i32, 0, top.z() as i32).unwrap();
        for (x, y) in [(0, 1), (0, 2), (1, 1), (1, 2)] {
            game.simulation.change_block(beside(bottom, x, y, 0), AIR);
        }
        game.player(client).body.position[1] = 1.0;
        bottom
    }

    #[test]
    fn nobody_can_dig_or_place_the_bottom_of_the_world() {
        for (everything, items) in [
            (false, &[][..]),
            (false, &[("better_tools", 1)]),
            (true, &[]),
        ] {
            let mut game = Game::with(Config {
                solo: true,
                everything,
                ..Config::default()
            });
            let mut client = game.join("Ann");
            game.load(&mut client);
            if !everything {
                game.give(&client, items);
            }
            let bottom = go_to_the_bottom(&mut game, &client);
            let bedrock = game.number("bedrock");
            assert_eq!(game.block(bottom), bedrock);
            let input = Input {
                action: dig(bottom),
                ..DOWN
            };
            for _ in 0..100 {
                assert!(!game.act(&mut client, input, bottom));
                assert!(game.player(&client).digging.is_none());
            }
            assert_eq!(game.player(&client).body.position[1], 1.0);

            let side = beside(bottom, 1, 1, 0);
            let input = |block| Input {
                yaw: std::f64::consts::FRAC_PI_2,
                pitch: -0.5,
                action: place(block, side),
                ..DOWN
            };
            assert!(!game.act(&mut client, input(bedrock), side));
            // Other blocks can be placed there.
            let rock = game.number("rock");
            assert_eq!(game.act(&mut client, input(rock), side), everything);
        }
    }

    /// Worlds from before the lowest layer was a block of its own have rock and holes there.
    #[test]
    fn changed_land_at_the_bottom_stays_as_it_was_saved() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("world.db");
        let mut game = Game::open(&path);
        let mut client = game.join("Ann");
        game.load(&mut client);
        let hole = go_to_the_bottom(&mut game, &client);
        let (old, built) = (beside(hole, 1, 0, 0), beside(hole, 1, 1, 0));
        let [rock, planks] = ["rock", "planks"].map(|id| game.number(id));
        for (pos, block) in [(hole, AIR), (old, rock), (built, planks)] {
            game.simulation.change_block(pos, block);
        }
        game.player(&client).body.position[1] = 0.0;
        game.simulation.stop().unwrap();

        let mut game = Game::open(&path);
        let mut client = game.join("Ann");
        game.load(&mut client);
        for (pos, block) in [(hole, AIR), (old, rock), (built, planks)] {
            assert_eq!(game.block(pos), block);
        }
        // The player neither falls out of the world nor is stuck.
        (0..40).for_each(|_| game.run(&mut client, None));
        assert_eq!(game.player(&client).body.position[1], 0.0);
        client.send(Input { jump: true, ..DOWN });
        game.simulation.step();
        assert!(game.player(&client).body.position[1] > 0.0);
    }
}
