//! Trees of forests that grow back after they were cut.

use game_core::position::BlockPos;
use game_core::worldgen::TREE_ROOM;

use super::{STEPS_PER_MINUTE, Simulation};

/// How long a tree waits before it tries again, if something is in its way.
const STEPS_PER_TRY: u64 = STEPS_PER_MINUTE;
/// Trying takes some time, and a whole forest can be due at once.
const TRIES_PER_STEP: usize = 5;

impl Simulation {
    /// Remembers the tree if a player just dug the last `block` of its trunk at `pos`.
    pub(super) fn cut_tree(&mut self, pos: BlockPos, block: u16) {
        let generator = &self.world.generator;
        if block != generator.trunk() {
            return;
        }
        let Some(tree) = generator.forest_tree(pos) else {
            return;
        };
        let mut trunk = tree.trunk().iter();
        if trunk.all(|&pos| self.world.block(pos) != Some(block)) {
            let lowest = tree.trunk()[0];
            let wait = u64::from(generator.regrow_minutes(&tree)) * STEPS_PER_MINUTE;
            self.cut_trees.insert(lowest, self.steps + wait);
            self.unsaved_trees.add(lowest);
        }
    }

    /// Whether all land is loaded that a tree needs, apart from what is outside the world.
    fn has_land_for(&self, tree: BlockPos) -> bool {
        let room = TREE_ROOM as i32;
        let corners = [(-room, -room), (-room, room), (room, -room), (room, room)];
        let [x, y, z] = [tree.x(), tree.y(), tree.z()].map(|at| at as i32);
        let mut corners = (corners.iter()).filter_map(|(by_x, by_z)| {
            let corner = BlockPos::new(x + by_x, y, z + by_z)?;
            Some(self.world.block(corner))
        });
        corners.all(|block| block.is_some())
    }

    /// Lets trees grow whose time has come and whose land is loaded.
    pub(super) fn grow_trees(&mut self) {
        let due: Vec<_> = (self.cut_trees.iter())
            .filter(|&(&tree, &due)| due <= self.steps && self.has_land_for(tree))
            .map(|(&tree, _)| tree)
            .take(TRIES_PER_STEP)
            .collect();
        for tree in due {
            self.grow_tree(tree);
        }
    }

    fn grow_tree(&mut self, tree: BlockPos) {
        // Without one, the rules for generating land have changed since it was cut.
        if let Some(whole) = self.world.generator.forest_tree(tree) {
            let block_at = |pos| self.world.block(pos);
            let blocks = self.world.generator.regrow(&whole, block_at);
            let players = self.positions();
            let is_free = |pos| {
                let mut players = players.iter();
                !players.any(|&player| self.movement.is_in_block(player, pos))
            };
            let Some(blocks) = blocks.filter(|blocks| blocks.iter().all(|&(pos, _)| is_free(pos)))
            else {
                // Not saved, because trying earlier after a start does no harm.
                self.cut_trees.insert(tree, self.steps + STEPS_PER_TRY);
                return;
            };
            for (pos, block) in blocks {
                if self.world.block(pos) != Some(block) {
                    self.change_block(pos, block);
                }
            }
        }
        self.cut_trees.remove(&tree);
        self.unsaved_trees.add(tree);
    }
}

#[cfg(test)]
mod tests {
    use std::ops::RangeInclusive;
    use std::path::Path;

    use game_core::block::BlockState;
    use game_core::catalog::AIR;
    use game_core::worldgen::Tree;
    use game_core::{CHUNK_SIZE, WORLD_HEIGHT, WORLD_SIZE};
    use rusqlite::Connection;
    use tempfile::TempDir;

    use super::*;
    use crate::simulation::STEPS_PER_TIME_SAVE;
    use crate::simulation::tests::game::*;

    const WAIT: u64 = 20 * STEPS_PER_MINUTE;

    /// How many blocks the trunk of a tree of each size has. That of an old one is four times as thick.
    const SMALL: RangeInclusive<usize> = 1..=6;
    const MIDDLE: RangeInclusive<usize> = 7..=11;
    const OLD: RangeInclusive<usize> = 48..=80;

    /// The trunk of a tree in a forest. All of the tree is in one column, so it is loaded at once.
    fn trunk(game: &Game, size: RangeInclusive<usize>) -> Vec<BlockPos> {
        let generator = &game.simulation.world.generator;
        // So far from the edge that all land in view is in the world.
        let forests = generator.forests().iter().filter(|forest| {
            let mut middle = forest.middle().into_iter();
            middle.all(|at| (450..WORLD_SIZE - 450).contains(&at))
        });
        let places = forests.flat_map(|forest| {
            let [x, z] = forest.middle();
            (z - 40..z + 40).flat_map(move |z| (x - 40..x + 40).map(move |x| (x, z)))
        });
        let inner = TREE_ROOM..CHUNK_SIZE - TREE_ROOM;
        let places =
            places.filter(|(x, z)| [x, z].iter().all(|at| inner.contains(&(*at % CHUNK_SIZE))));
        // The height is not known here.
        let places = places.flat_map(|(x, z)| {
            (0..WORLD_HEIGHT).filter_map(move |y| BlockPos::new(x as i32, y as i32, z as i32))
        });
        let mut trees = places.filter_map(|pos| generator.forest_tree(pos));
        let is_right = |tree: &Tree| size.contains(&tree.trunk().len());
        trees.find(is_right).unwrap().trunk().to_vec()
    }

    fn stand_on(game: &mut Game, client: &Client, pos: BlockPos) {
        let middle = [pos.x(), pos.z()].map(|at| f64::from(at) + 0.5);
        let player = game.player(client);
        player.body.position = [middle[0], f64::from(pos.y()) + 1.0, middle[1]];
        player.body.velocity = [0.0; 3];
    }

    fn join_at_tree(game: &mut Game) -> (Client, Vec<BlockPos>, Vec<(BlockPos, u16)>) {
        join_at(game, SMALL)
    }

    /// Joins and goes to a tree. Returns its trunk and the blocks around it.
    fn join_at(
        game: &mut Game,
        size: RangeInclusive<usize>,
    ) -> (Client, Vec<BlockPos>, Vec<(BlockPos, u16)>) {
        let mut client = game.join("Ann");
        let trunk = trunk(game, size);
        stand_on(game, &client, beside(trunk[0], 0, 20, 0));
        game.load(&mut client);
        let around = blocks_around(game, trunk[0]);
        (client, trunk, around)
    }

    fn blocks_around(game: &Game, first: BlockPos) -> Vec<(BlockPos, u16)> {
        let room = TREE_ROOM as i32;
        let sides = (-room..=room).flat_map(|z| (-room..=room).map(move |x| (x, z)));
        let places = sides.flat_map(|(x, z)| (-1..24).map(move |y| beside(first, x, y, z)));
        places.map(|pos| (pos, game.block(pos))).collect()
    }

    /// Digs the trunk, the lowest block last, and goes away a little.
    fn cut(game: &mut Game, client: &mut Client, trunk: &[BlockPos]) {
        for &pos in &trunk[2..] {
            game.simulation.change_block(pos, AIR);
        }
        for pos in [trunk[1], trunk[0]] {
            assert!(game.simulation.cut_trees.is_empty());
            stand_on(game, client, pos);
            game.dig_down(client, pos);
            assert_eq!(game.block(pos), AIR);
        }
        assert_eq!(game.carried(client), [("wood".to_owned(), 2)]);
        stand_on(game, client, beside(trunk[0], 12, 30, 0));
    }

    /// Goes on to just before the tree is due, and through the step when it is.
    fn wait_for(game: &mut Game, tree: BlockPos) {
        game.simulation.steps = game.simulation.cut_trees[&tree] - 2;
        game.simulation.step();
        assert_eq!(game.block(tree), AIR);
        game.simulation.step();
    }

    #[test]
    fn a_cut_tree_grows_back_whole_after_its_time() {
        let mut game = Game::start();
        let (mut client, trunk, around) = join_at_tree(&mut game);
        // Two leaves are gone too, where every tree has some.
        let top = trunk[trunk.len() - 1];
        for leaf in [beside(top, 1, 0, 0), beside(top, 0, 0, -1)] {
            assert_eq!(
                BlockState::of(game.block(leaf)).number,
                game.number("leaves")
            );
            game.simulation.change_block(leaf, AIR);
        }
        cut(&mut game, &mut client, &trunk);
        assert_eq!(game.simulation.cut_trees.len(), 1);
        assert_eq!(
            game.simulation.cut_trees[&trunk[0]],
            game.simulation.steps + WAIT
        );

        wait_for(&mut game, trunk[0]);

        assert!(blocks_around(&game, trunk[0]) == around);
        assert!(game.simulation.cut_trees.is_empty());
        client.read();
        game.assert_knows_everything(&mut client);
    }

    #[test]
    fn an_old_tree_grows_back_with_its_branches() {
        let mut game = Game::start();
        let (mut client, trunk, around) = join_at(&mut game, OLD);
        let log = game.number("log");
        let generator = &game.simulation.world.generator;
        let tree = generator.forest_tree(trunk[0]).unwrap();
        let without_trunk = |pos| {
            Some(if trunk.contains(&pos) {
                AIR
            } else {
                game.block(pos)
            })
        };
        let blocks = generator.regrow(&tree, without_trunk).unwrap();
        let branches = blocks.iter().filter(|(_, block)| {
            let state = BlockState::of(*block);
            state.open && state.number == log
        });
        let branches: Vec<_> = branches.map(|(pos, _)| *pos).collect();
        assert!(branches.len() > 8, "{}", branches.len());
        // Only the trunk has to be gone, so players can leave what is high up.
        for &pos in branches.iter().step_by(2) {
            game.simulation.change_block(pos, AIR);
        }
        cut(&mut game, &mut client, &trunk);

        wait_for(&mut game, trunk[0]);

        assert!(blocks_around(&game, trunk[0]) == around);
        client.read();
        game.assert_knows_everything(&mut client);
    }

    #[test]
    fn a_larger_tree_takes_longer() {
        for (size, minutes) in [(SMALL, 20), (MIDDLE, 45), (OLD, 120)] {
            let mut game = Game::start();
            let (mut client, trunk, _) = join_at(&mut game, size);
            cut(&mut game, &mut client, &trunk);
            let wait = game.simulation.cut_trees[&trunk[0]] - game.simulation.steps;
            assert_eq!(wait, minutes * STEPS_PER_MINUTE);
        }
    }

    #[test]
    fn a_tree_that_was_cut_before_keeps_the_time_it_has() {
        let mut game = Game::start();
        let (mut client, trunk, around) = join_at(&mut game, OLD);
        cut(&mut game, &mut client, &trunk);
        // As it was saved when all trees took 20 minutes.
        let due = game.simulation.steps + WAIT;
        game.simulation.cut_trees.insert(trunk[0], due);
        wait_for(&mut game, trunk[0]);
        assert_eq!(game.simulation.steps, due);
        assert!(blocks_around(&game, trunk[0]) == around);
    }

    #[test]
    fn only_trees_of_forests_grow_back() {
        let mut game = Game::start();
        let mut client = game.join("Ann");
        game.load(&mut client);
        // As a single tree, which can be anywhere else.
        let ground = ground(&game);
        let log = game.number("log");
        game.simulation.change_block(ground, log);
        game.dig_down(&mut client, ground);
        assert_eq!(game.carried(&client), [("wood".to_owned(), 1)]);
        assert!(game.simulation.cut_trees.is_empty());

        // Other blocks where the trunk of a tree was, and above and below it.
        let trunk = trunk(&game, SMALL);
        stand_on(&mut game, &client, beside(trunk[0], 0, 20, 0));
        game.load(&mut client);
        for &pos in &trunk {
            game.simulation.change_block(pos, AIR);
        }
        for (pos, block) in [(trunk[0], "planks"), (beside(trunk[0], 0, -1, 0), "log")] {
            let block = game.number(block);
            game.simulation.change_block(pos, block);
            stand_on(&mut game, &client, pos);
            game.dig_down(&mut client, pos);
            assert_eq!(game.block(pos), AIR);
        }
        assert!(game.simulation.cut_trees.is_empty());
    }

    #[test]
    fn a_tree_waits_for_players_and_buildings_to_go() {
        let mut game = Game::start();
        let (mut client, trunk, around) = join_at_tree(&mut game);
        cut(&mut game, &mut client, &trunk);
        let stands_below = beside(trunk[0], 0, -1, 0);
        stand_on(&mut game, &client, stands_below);

        wait_for(&mut game, trunk[0]);
        assert_eq!(game.block(trunk[0]), AIR);

        // The player goes away, and something is built beside the trunk.
        stand_on(&mut game, &client, beside(trunk[0], 12, 30, 0));
        let wall = beside(trunk[1], 1, 0, 0);
        let planks = game.number("planks");
        game.simulation.change_block(wall, planks);
        let before = blocks_around(&game, trunk[0]);
        wait_for(&mut game, trunk[0]);
        assert!(blocks_around(&game, trunk[0]) == before);

        // It tries again after a minute.
        let next = game.simulation.cut_trees[&trunk[0]];
        assert_eq!(next, game.simulation.steps + STEPS_PER_MINUTE);
        game.simulation.change_block(wall, AIR);
        wait_for(&mut game, trunk[0]);
        assert!(blocks_around(&game, trunk[0]) == around);
    }

    #[test]
    fn a_tree_grows_after_a_restart_before_anyone_sees_its_land() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("world.db");
        let mut game = Game::open(&path);
        let (mut client, trunk, around) = join_at_tree(&mut game);
        cut(&mut game, &mut client, &trunk);
        let (due, steps) = (game.simulation.cut_trees[&trunk[0]], game.simulation.steps);
        game.simulation.stop().unwrap();

        // Time stood still in between, and the tree is due while nobody is there.
        let mut game = Game::open(&path);
        assert_eq!(game.simulation.steps, steps);
        assert_eq!(game.simulation.cut_trees[&trunk[0]], due);
        game.simulation.steps = due + 1000;
        game.simulation.step();
        assert_eq!(game.simulation.cut_trees.len(), 1);

        let mut client = game.join("Ann");
        game.load(&mut client);
        assert!(blocks_around(&game, trunk[0]) == around);
        assert!(client.columns.contains(&column_of(trunk[0])));
        assert!(!client.changed.contains_key(&trunk[0]));

        // The tree and the end of its waiting are saved together.
        game.wait_until_saved();
        game.kill();
        let mut game = Game::open(&path);
        assert!(game.simulation.cut_trees.is_empty());
        game.visit("Ann");
        assert!(blocks_around(&game, trunk[0]) == around);
    }

    #[test]
    fn a_whole_forest_grows_back_while_its_land_arrives() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("world.db");
        let mut game = Game::open(&path);
        let (client, trunk, _) = join_at_tree(&mut game);
        let generator = game.simulation.world.generator.clone();
        let mut forests = generator.forests().iter();
        let forest = forests.find(|forest| forest.covers(trunk[0].x(), trunk[0].z()));
        let ([x, z], reach) = (forest.unwrap().middle(), forest.unwrap().reach());
        // Many of the trees reach into two or four columns.
        let mut trees = Vec::new();
        for z in z - reach..=z + reach {
            for x in x - reach..=x + reach {
                let mut column =
                    (0..WORLD_HEIGHT).filter_map(|y| BlockPos::new(x as i32, y as i32, z as i32));
                let log = game.number("log");
                let lowest = column.find(|&pos| game.block(pos) == log);
                // Single trees stand around it.
                trees.extend(lowest.and_then(|lowest| generator.forest_tree(lowest)));
            }
        }
        assert!(trees.len() > 80);
        for tree in &trees {
            for &log in tree.trunk() {
                game.simulation.change_block(log, AIR);
            }
            let lowest = tree.trunk()[0];
            game.simulation.cut_trees.insert(lowest, 0);
            game.simulation.unsaved_trees.add(lowest);
        }
        drop(client);
        game.simulation.stop().unwrap();

        let mut game = Game::open(&path);
        let mut client = game.join("Ann");
        game.load(&mut client);
        // Far less than the time until another try.
        for _ in 0..trees.len() {
            game.simulation.step();
        }
        assert!(game.simulation.cut_trees.is_empty());
        let log = game.number("log");
        assert!(
            trees
                .iter()
                .flat_map(|tree| tree.trunk())
                .all(|&pos| game.block(pos) == log)
        );
    }

    fn saved_steps(path: &Path) -> u64 {
        let file = Connection::open(path).unwrap();
        let steps = file.query_row("SELECT steps FROM world", [], |row| row.get::<_, i64>(0));
        steps.unwrap() as u64
    }

    #[test]
    fn the_time_is_saved_now_and_then_while_a_tree_waits() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("world.db");
        let mut game = Game::open(&path);
        game.wait_until_saved();
        let run = |game: &mut Game| {
            game.simulation.steps += STEPS_PER_TIME_SAVE;
            let steps = game.simulation.steps;
            game.simulation.step();
            game.wait_until("the write", |simulation| {
                !simulation.saver.as_ref().unwrap().is_writing()
            });
            saved_steps(&path) >= steps
        };
        assert!(!run(&mut game));

        let tree = trunk(&game, SMALL)[0];
        game.simulation.cut_trees.insert(tree, u64::MAX);
        assert!(run(&mut game));
        assert!(run(&mut game));
    }
}
