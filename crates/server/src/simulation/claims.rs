//! Who owns land, and whom they allow on it.

use game_core::plots::PlotError;
use game_core::position::{BlockPos, PlotPos};
use game_proto::{AllowPlayer, PlotPosition, Refusal};

use super::Simulation;
use crate::world::ColumnPos;

impl Simulation {
    /// Whether a player may change a block here. Tells the player if not.
    pub(super) fn may_change(&mut self, index: usize, pos: BlockPos) -> bool {
        let player = &mut self.players[index];
        let may_change = self.plots.may_change(&player.name, pos);
        if !may_change {
            player.refuse(Refusal::NotYourLand);
        }
        may_change
    }

    pub(super) fn claim_plot(&mut self, index: usize, PlotPosition { x, z }: PlotPosition) {
        let Some(plot) = PlotPos::new(x, z) else {
            return;
        };
        let player = &self.players[index];
        // Plots and columns are the same squares. Without this, a changed client could take land
        // that the player has never been near to.
        if !player.columns.contains(&ColumnPos { x, z }) {
            self.players[index].refuse(Refusal::PlotTooFar);
            return;
        }
        let others = self.players.iter().filter(|other| other.id != player.id);
        let others: Vec<_> = others.map(|other| other.body.position).collect();
        let settings = &self.plot_settings;
        let spawn = self.spawn_plot;
        let claimed = (self.plots).claim(settings, spawn, &player.name, plot, &others);
        self.finish_plot_action(index, claimed.map(|()| true));
    }

    pub(super) fn give_up_plot(&mut self, index: usize, PlotPosition { x, z }: PlotPosition) {
        if let Some(plot) = PlotPos::new(x, z) {
            let given_up = self.plots.give_up(&self.players[index].name, plot);
            self.finish_plot_action(index, given_up.map(|()| true));
        }
    }

    /// Allows and removes the people that a player asked for.
    pub(super) fn allow_players(&mut self, index: usize) {
        for AllowPlayer { name, allowed } in std::mem::take(&mut self.players[index].allowing) {
            // Those who are playing for the first time can still be missing in `known`.
            let is_known = self.known.contains_key(&name)
                || (self.players.iter()).any(|player| player.name == name);
            if allowed && !is_known {
                self.players[index].refuse(Refusal::UnknownPlayer);
                continue;
            }
            let player = &self.players[index].name;
            let result = (self.plots).allow(&self.plot_settings, player, &name, allowed);
            self.finish_plot_action(index, result);
        }
    }

    /// Saves and tells everyone what belongs to a player, if it is new, or tells the player why
    /// nothing changed.
    fn finish_plot_action(&mut self, index: usize, result: Result<bool, PlotError>) {
        let reason = match result {
            Ok(false) => return,
            Ok(true) => {
                let owner = self.players[index].name.clone();
                for player in &mut self.players {
                    player.new_estates.insert(owner.clone());
                }
                self.unsaved_estates.add(owner);
                return;
            }
            Err(PlotError::Taken) => Refusal::PlotTaken,
            Err(PlotError::NearSpawn) => Refusal::PlotNearSpawn,
            Err(PlotError::Occupied) => Refusal::PlotOccupied,
            Err(PlotError::TooManyPlots) => Refusal::TooManyPlots,
            Err(PlotError::Apart) => Refusal::PlotApart,
            Err(PlotError::NotOwned) => Refusal::NotYourLand,
            Err(PlotError::Home) => Refusal::HomePlot,
            Err(PlotError::TooManyPeople) => Refusal::TooManyPeople,
        };
        self.players[index].refuse(reason);
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::FRAC_PI_2;

    use game_core::block::BlockState;
    use game_core::catalog::AIR;
    use game_core::plots::{Estate, Plots};
    use game_proto::Input;
    use game_proto::input::Action;
    use tempfile::TempDir;

    use super::*;
    use crate::OUTBOUND_QUEUE;
    use crate::simulation::STEPS_PER_POSITIONS;
    use crate::simulation::player::PlayerRequest;
    use crate::simulation::tests::game::*;

    const NOT_YOURS: Option<Refusal> = Some(Refusal::NotYourLand);
    const EAST: Input = Input {
        yaw: FRAC_PI_2,
        pitch: 0.0,
        ..DOWN
    };
    const WEST: Input = Input {
        yaw: -FRAC_PI_2,
        ..EAST
    };

    fn claim(x: i32, z: i32) -> Option<Action> {
        Some(Action::ClaimPlot(PlotPosition { x, z }))
    }

    fn give_up(x: i32, z: i32) -> Option<Action> {
        Some(Action::GiveUpPlot(PlotPosition { x, z }))
    }

    fn allow(client: &Client, name: &str, allowed: bool) {
        let name = name.to_owned();
        let request = PlayerRequest::Allow(AllowPlayer { name, allowed });
        client.requests.try_send(request).unwrap();
    }

    /// Runs one input and returns why it was refused.
    fn refused(game: &mut Game, client: &mut Client, input: Input) -> Option<Refusal> {
        client.read();
        client.refusal = None;
        client.send(input);
        game.simulation.step();
        client.read();
        client.refusal.take()
    }

    fn spawn(game: &Game) -> (i32, i32) {
        let plot = game.simulation.spawn_plot;
        (plot.x() as i32, plot.z() as i32)
    }

    /// Gives land to a player, wherever it is.
    fn give_land(game: &mut Game, owner: &str, plots: &[(i32, i32)]) {
        let plots = plots.iter().map(|&(x, z)| PlotPos::new(x, z).unwrap());
        let estate = Estate {
            plots: plots.collect(),
            ..Estate::default()
        };
        game.simulation.plots.set(owner.to_owned(), estate);
        for player in &mut game.simulation.players {
            player.new_estates.insert(owner.to_owned());
        }
    }

    #[test]
    fn only_the_owner_and_the_allowed_dig_build_open_doors_and_use_storages() {
        let mut game = Game::start();
        let (mut ann, mut ben) = (game.join("Ann"), game.join("Ben"));
        game.load(&mut ann);
        game.load(&mut ben);
        let chest = game.add_storage();
        let [wood, dirt, door] = ["wood", "dirt", "door"].map(|id| game.number(id));
        // A door on the west, a wall on the east, and room for a block before it.
        let feet = beside(chest, 0, 1, 0);
        let (left, wall) = (beside(feet, -2, 1, 0), beside(feet, 2, 1, 0));
        let front = beside(wall, -1, 0, 0);
        for x in -2..=2 {
            for y in 0..3 {
                game.simulation.change_block(beside(feet, x, y, 0), AIR);
            }
        }
        game.simulation.change_block(left, door);
        game.simulation.change_block(wall, dirt);
        game.give(&ann, &[("wood", 9)]);
        game.give(&ben, &[("dirt", 5), ("wood", 5)]);
        // Spawn can be at the edge of its plot.
        let (x, z) = spawn(&game);
        let around = (-1..=1).flat_map(|a| (-1..=1).map(move |b| (x + a, z + b)));
        give_land(&mut game, "Ann", &Vec::from_iter(around));
        game.run(&mut ann, open(chest));
        game.run(&mut ann, put(chest, wood, 5));
        let stock = game.stock();

        let tries = [
            (EAST, dig(wall)),
            (EAST, place(dirt, front)),
            (WEST, turn(left, true)),
            (DOWN, open(chest)),
            (DOWN, dig(chest)),
        ];
        let is_open = |game: &Game| BlockState::of(game.block(left)).open;
        for (look, action) in tries {
            // Longer than any of it takes.
            for _ in 0..30 {
                assert_eq!(
                    refused(&mut game, &mut ben, Input { action, ..look }),
                    NOT_YOURS
                );
            }
            assert!(game.player(&ben).digging.is_none());
        }
        // He never had it open.
        game.run(&mut ben, take(chest, wood, 1));
        assert_eq!((game.block(wall), game.block(front)), (dirt, AIR));
        assert!(!is_open(&game) && ben.storage.is_none());
        assert_eq!(game.stock(), stock);
        // What is no land, he still does, and he walks there.
        let action = game.craft("planks", 1);
        assert_eq!(refused(&mut game, &mut ben, Input { action, ..DOWN }), None);
        assert_eq!(game.player(&ben).inventory.count("wood"), 4);

        // Everything works for the owner, and for Ben from the step on in which he is allowed.
        allow(&ann, "Ben", true);
        for client in [&mut ann, &mut ben] {
            for opens in [true, false] {
                let action = turn(left, opens);
                assert_eq!(refused(&mut game, client, Input { action, ..WEST }), None);
                assert_eq!(is_open(&game), opens);
            }
            game.run(client, open(chest));
            game.run(client, take(chest, wood, 1));
        }
        let place = Input {
            action: place(dirt, front),
            ..EAST
        };
        let dig = Input {
            action: dig(front),
            ..EAST
        };
        assert!(game.act(&mut ben, place, front));
        while !game.act(&mut ben, dig, front) {}
        assert_eq!(game.stored(chest), owned([("wood", 3)]));

        // Removed in the step in which the next one arrives, while the storage is open.
        allow(&ann, "Ben", false);
        let carried = game.carried(&ben);
        assert_eq!((ben.storage.is_some(), ben.lost_storages), (true, 0));
        let action = take(chest, wood, 1);
        assert_eq!(
            refused(&mut game, &mut ben, Input { action, ..DOWN }),
            NOT_YOURS
        );
        assert_eq!((ben.storage.is_none(), ben.lost_storages), (true, 1));
        assert_eq!(refused(&mut game, &mut ben, place), NOT_YOURS);
        assert_eq!(game.carried(&ben), carried);
        assert_eq!(game.stored(chest), owned([("wood", 3)]));
        assert!(game.player(&ann).open_storage.is_some());
        game.assert_knows_everything(&mut ann);
        game.assert_knows_everything(&mut ben);
    }

    fn stand(game: &mut Game, client: &Client, position: [f64; 3]) {
        let body = &mut game.player(client).body;
        body.position = position;
        body.velocity = [0.0; 3];
    }

    #[test]
    fn at_a_border_the_place_that_changes_counts() {
        let mut game = Game::start();
        let mut ben = game.join("Ben");
        game.load(&mut ben);
        let (x, z) = spawn(&game);
        let dirt = game.number("dirt");
        // A tunnel across the border, which is between the blocks -1 and 0.
        let floor = beside(ground(&game), 0, -5, 0);
        let (start, y, middle) = (32 * (x + 1), floor.y() as i32 + 1, floor.z() as i32);
        let at = |x: i32, up: i32| BlockPos::new(start + x, y + up, middle).unwrap();
        for x in -4..4 {
            game.simulation.change_block(at(x, -1), dirt);
            for up in 0..3 {
                game.simulation.change_block(at(x, up), AIR);
            }
        }
        game.give(&ben, &[("dirt", 5)]);
        give_land(&mut game, "Ann", &[(x + 1, z)]);
        let feet = |x: f64| [f64::from(start) + x, y.into(), f64::from(middle) + 0.5];

        // Her first block, seen from open land. A block may go in front of it, and not be dug.
        game.simulation.change_block(at(0, 1), dirt);
        stand(&mut game, &ben, feet(-2.5));
        let action = dig(at(0, 1));
        assert_eq!(
            refused(&mut game, &mut ben, Input { action, ..EAST }),
            NOT_YOURS
        );
        let action = place(dirt, at(-1, 1));
        assert_eq!(refused(&mut game, &mut ben, Input { action, ..EAST }), None);
        assert_eq!(game.block(at(-1, 1)), dirt);

        // The other way round, from her land, where everyone can stand.
        game.simulation.change_block(at(0, 1), AIR);
        stand(&mut game, &ben, feet(2.5));
        let action = place(dirt, at(0, 1));
        assert_eq!(
            refused(&mut game, &mut ben, Input { action, ..WEST }),
            NOT_YOURS
        );
        assert_eq!(game.block(at(0, 1)), AIR);
        let digs = Input {
            action: dig(at(-1, 1)),
            ..WEST
        };
        for _ in 0..30 {
            assert_eq!(refused(&mut game, &mut ben, digs), None);
        }
        assert_eq!(game.block(at(-1, 1)), AIR);
    }

    #[test]
    fn claims_that_are_not_allowed_change_nothing_and_say_why() {
        let mut game = Game::start();
        let (mut ann, mut ben) = (game.join("Ann"), game.join("Ben"));
        game.load(&mut ann);
        game.load(&mut ben);
        let (x, z) = spawn(&game);
        // Ben stands in the land beside that of spawn.
        let on_plot = |x: i32| {
            [
                f64::from(x) * 32.0 + 16.0,
                200.0,
                f64::from(z) * 32.0 + 16.0,
            ]
        };
        stand(&mut game, &ben, on_plot(x + 3));
        let run = |game: &mut Game, client: &mut Client, action| {
            refused(game, client, Input { action, ..DOWN })
        };
        for (action, why) in [
            (claim(x, z), Some(Refusal::PlotNearSpawn)),
            (claim(x + 1, z - 1), Some(Refusal::PlotNearSpawn)),
            (claim(x + 3, z), Some(Refusal::PlotOccupied)),
            // Not seen yet. Outside the world, there is nothing.
            (claim(x + 12, z), Some(Refusal::PlotTooFar)),
            (claim(0, 63), Some(Refusal::PlotTooFar)),
            (claim(-1, z), None),
            (claim(x, 64), None),
            (claim(i32::MIN, i32::MAX), None),
            (give_up(x + 2, z), NOT_YOURS),
            (give_up(-1, 64), None),
        ] {
            assert_eq!(run(&mut game, &mut ann, action), why, "{action:?}");
        }
        assert_eq!(game.simulation.plots, Plots::default());
        assert_eq!(ann.plots, Plots::default());

        // Players may stand on the land that they claim.
        stand(&mut game, &ann, on_plot(x + 2));
        assert_eq!(run(&mut game, &mut ann, claim(x + 2, z)), None);
        for (action, why) in [
            (claim(x + 2, z), Refusal::PlotTaken),
            (claim(x + 3, z + 1), Refusal::PlotApart),
        ] {
            assert_eq!(run(&mut game, &mut ann, action), Some(why));
        }
        let action = claim(x + 2, z);
        assert_eq!(run(&mut game, &mut ben, action), Some(Refusal::PlotTaken));
        // Far away counts for each player, also next to the own land.
        let far = (x + 11..64)
            .find(|&far| !ann.columns.contains(&(far, z)))
            .unwrap();
        let row: Vec<_> = (x + 2..far).collect();
        let own: Vec<_> = row.iter().rev().take(3).map(|&x| (x, z)).collect();
        give_land(&mut game, "Ann", &own);
        let action = claim(far, z);
        assert_eq!(run(&mut game, &mut ann, action), Some(Refusal::PlotTooFar));

        // Up to the limit.
        let own: Vec<_> = (-4..4).map(|z_off| (x + 4, z + z_off)).collect();
        give_land(&mut game, "Ann", &own);
        assert_eq!(run(&mut game, &mut ann, claim(x + 4, z + 4)), None);
        let action = claim(x + 4, z + 5);
        assert_eq!(
            run(&mut game, &mut ann, action),
            Some(Refusal::TooManyPlots)
        );
        let action = give_up(x + 4, z - 4);
        assert_eq!(run(&mut game, &mut ann, action), Some(Refusal::HomePlot));
        assert_eq!(run(&mut game, &mut ben, action), NOT_YOURS);
        assert_eq!(run(&mut game, &mut ann, give_up(x + 4, z)), None);
        assert_eq!(run(&mut game, &mut ben, claim(x + 4, z)), None);
        let estate = game.simulation.plots.estate("Ben").unwrap();
        assert_eq!(estate.plots, [PlotPos::new(x + 4, z).unwrap()]);
        game.assert_knows_everything(&mut ann);
        game.assert_knows_everything(&mut ben);
    }

    #[test]
    fn the_first_of_two_who_claim_a_plot_in_one_step_gets_it() {
        let mut game = Game::start();
        let mut clients = [game.join("Ben"), game.join("Ann")];
        for client in &mut clients {
            game.load(client);
        }
        let (x, z) = spawn(&game);
        let action = claim(x + 2, z);
        let both = |game: &mut Game, clients: &mut [Client; 2]| {
            for client in &mut *clients {
                client.read();
                client.send(Input { action, ..DOWN });
            }
            game.simulation.step();
            clients.each_mut().map(|client| {
                client.read();
                client.refusal.take()
            })
        };
        // While both stand there, nobody can have it.
        let middle = [
            f64::from(x + 2) * 32.0 + 16.0,
            200.0,
            f64::from(z) * 32.0 + 16.0,
        ];
        let before = clients.each_ref().map(|client| game.player(client).body);
        for client in &clients {
            stand(&mut game, client, middle);
        }
        let occupied = Some(Refusal::PlotOccupied);
        assert_eq!(both(&mut game, &mut clients), [occupied; 2]);

        for (client, body) in clients.iter().zip(before) {
            game.player(client).body = body;
        }
        let taken = Some(Refusal::PlotTaken);
        assert_eq!(both(&mut game, &mut clients), [None, taken]);
        let (owner, _) = game
            .simulation
            .plots
            .owner(PlotPos::new(x + 2, z).unwrap())
            .unwrap();
        assert_eq!(owner, "Ben");
        for client in &mut clients {
            game.assert_knows_everything(client);
        }
    }

    #[test]
    fn people_are_allowed_by_the_name_of_someone_who_was_here() {
        let mut game = Game::start();
        let mut ann = game.join("Ann");
        drop(game.join("Ben"));
        let _cid = game.join("Cid");
        let run = |game: &mut Game, ann: &mut Client, name: &str, allowed| {
            allow(ann, name, allowed);
            refused(game, ann, DOWN)
        };
        let long = "x".repeat(60_000);
        for unknown in ["Dan", "ben", " Ben", "", "\u{0}", &long] {
            let why = run(&mut game, &mut ann, unknown, true);
            assert_eq!(why, Some(Refusal::UnknownPlayer));
            // There is nothing to remove.
            assert_eq!(run(&mut game, &mut ann, unknown, false), None);
        }
        assert_eq!(run(&mut game, &mut ann, "Ann", true), None);
        assert_eq!(game.simulation.plots, Plots::default());
        assert_eq!(game.simulation.unsaved_estates.iter().count(), 0);
        // One who has left, and one who plays for the first time.
        for name in ["Ben", "Cid"] {
            assert_eq!(run(&mut game, &mut ann, name, true), None);
        }
        let allowed = |game: &Game| {
            let estate = game.simulation.plots.estate("Ann").cloned();
            Vec::from_iter(estate.unwrap_or_default().allowed)
        };
        assert_eq!(allowed(&game), ["Ben", "Cid"]);
        assert_eq!(ann.plots, game.simulation.plots);
        // Others are not touched by what someone asks for.
        assert!(game.simulation.plots.owners().eq(["Ann"]));

        // Up to the limit, and then someone else fits once one is gone.
        let state = game.player(&ann).state();
        for number in 0..60 {
            game.simulation.remember(number.to_string(), state.clone());
            allow(&ann, &number.to_string(), true);
        }
        assert_eq!(
            refused(&mut game, &mut ann, DOWN),
            Some(Refusal::TooManyPeople)
        );
        assert_eq!(allowed(&game).len(), 50);
        assert_eq!(run(&mut game, &mut ann, "Ben", false), None);
        assert_eq!(run(&mut game, &mut ann, "59", true), None);
        assert_eq!(allowed(&game).len(), 50);
    }

    #[test]
    fn land_that_is_given_up_is_open_to_all_with_what_is_in_it() {
        let mut game = Game::start();
        let (mut ann, mut ben) = (game.join("Ann"), game.join("Ben"));
        game.load(&mut ann);
        game.load(&mut ben);
        let chest = game.add_storage();
        let wood = game.number("wood");
        game.give(&ann, &[("wood", 9)]);
        let (x, z) = spawn(&game);
        give_land(&mut game, "Ann", &[(x, z)]);
        game.run(&mut ann, open(chest));
        game.run(&mut ann, put(chest, wood, 9));
        game.run(&mut ben, open(chest));
        assert!(ben.storage.is_none());

        game.run(&mut ann, give_up(x, z));

        game.run(&mut ben, open(chest));
        game.run(&mut ben, take(chest, wood, 9));
        assert_eq!(game.carried(&ben), owned([("wood", 9)]));
        assert!(ann.storage.is_some());

        // The storage of someone else closes when its land is claimed.
        give_land(&mut game, "Ben", &[(x, z)]);
        assert_eq!(refused(&mut game, &mut ann, DOWN), NOT_YOURS);
        assert_eq!((ann.storage.is_none(), ann.lost_storages), (true, 1));
        // Only once.
        assert_eq!(refused(&mut game, &mut ann, DOWN), None);
    }

    #[test]
    fn whoever_joins_knows_all_plots_before_the_first_positions() {
        let mut game = Game::start();
        let slow = game.join("slow");
        while slow.messages.len() < OUTBOUND_QUEUE {
            game.simulation.step();
        }
        for number in 0..100 {
            give_land(
                &mut game,
                &format!("player {number}"),
                &[(number % 64, number / 64)],
            );
        }
        // The network can make room at any moment, and then this keeps positions back.
        game.simulation.step();
        assert_eq!(game.player(&slow).messages_waiting(), 4);
        let new = game.join("new");
        for mut client in [new, slow] {
            let is_new = client.plots == Plots::default() && client.last_number == 0;
            assert!(is_new);
            client.send(DOWN);
            let mut steps = 0;
            while client.positions.last_input == 0 {
                game.simulation.step();
                while client.read_one() && client.positions.last_input == 0 {}
                steps += 1;
                assert!(steps < 10 * STEPS_PER_POSITIONS, "no positions");
            }
            assert_eq!(client.plots, game.simulation.plots);
        }
    }

    #[test]
    fn claims_are_saved_also_after_a_write_that_failed() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("world.db");
        let mut game = Game::open(&path);
        let (mut ann, mut ben) = (game.join("Ann"), game.join("Ben"));
        game.load(&mut ann);
        game.load(&mut ben);
        game.wait_until_saved();
        let file = rusqlite::Connection::open(&path).unwrap();
        let fail = "CREATE TRIGGER full BEFORE INSERT ON plots
            BEGIN SELECT RAISE(ABORT, 'the disk is full'); END";
        file.execute_batch(fail).unwrap();
        let (x, z) = spawn(&game);
        game.run(&mut ann, claim(x + 2, z));
        game.run(&mut ben, claim(x - 2, z));
        allow(&ann, "Ben", true);
        game.wait_until("a failed write", |simulation| {
            simulation.saver.as_ref().unwrap().failures() > 0
        });
        file.execute_batch("DROP TRIGGER full").unwrap();
        // One plot goes from Ann to Ben.
        game.run(&mut ann, claim(x + 2, z + 1));
        game.run(&mut ben, give_up(x - 2, z));
        game.run(&mut ann, give_up(x + 2, z + 1));
        game.run(&mut ben, claim(x + 2, z + 1));
        let plots = game.simulation.plots.clone();
        assert_eq!(plots.owners().count(), 2);
        game.wait_until_saved();
        game.kill();

        let mut game = Game::open(&path);
        assert_eq!(game.simulation.plots, plots);
        let mut ben = game.join("Ben");
        game.load(&mut ben);
        assert_eq!(ben.plots, plots);
        // Without the last plot and without anyone allowed, nothing is left.
        game.run(&mut ben, give_up(x + 2, z + 1));
        game.simulation.stop().unwrap();
        let game = Game::open(&path);
        assert!(game.simulation.plots.owners().eq(["Ann"]));
    }
}
