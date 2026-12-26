//! How players join, and the list of those who are here.

use game_proto::{ListedPlayer, PlayerList, Welcome, server_message};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message as Frame;

use super::player::{Player, PlayerRequest, REQUEST_QUEUE};
use super::{Simulation, vector};
use crate::saving::PlayerState;
use crate::{encode, log};

/// A player who said hello.
pub struct Join {
    pub name: String,
    /// The permanent number of the player's account, on a server with logins.
    pub account: Option<i64>,
    /// What the player joins with from now on, or empty if nothing changes.
    pub token: String,
    /// Encoded messages to the player. The player is gone when it closes.
    pub outbound: mpsc::Sender<Frame>,
    /// Gets its value once the welcome is sent.
    pub accepted: oneshot::Sender<Accepted>,
}

/// What connects the network task of a joined player to the simulation.
pub struct Accepted {
    /// For what the player sends. Dropping it means the player left.
    pub requests: mpsc::Sender<PlayerRequest>,
    /// Gets a value when someone else joins with the same name. Closes when the simulation
    /// drops the player for another reason.
    pub replaced: oneshot::Receiver<()>,
}

impl Simulation {
    /// Welcomes new players and returns whether there were any.
    pub(super) fn accept_joins(&mut self) -> bool {
        let mut any = false;
        while let Ok(join) = self.joins.try_recv() {
            let id = self.last_id + 1;
            // Also if the new connection has already ended. It may have come to throw out someone
            // with a stolen token.
            if let Some(index) = (self.players.iter()).position(|player| player.name == join.name) {
                let old = self.players.remove(index);
                self.remember(old.name.clone(), old.state());
                // Fails if that connection has just ended.
                let _ = old.replace.send(());
                any = true;
            }
            let state = self.known.get(&join.name).cloned();
            let state = state.unwrap_or(PlayerState {
                position: self.spawn.position,
                yaw: 0.0,
                pitch: 0.0,
                inventory: self.no_items.clone(),
            });
            let welcome = server_message::Message::Welcome(Welcome {
                player_id: id,
                spawn: Some(vector(state.position)),
                clock: Some(self.clock.message()),
                inventory: Some(self.inventory_message(&state.inventory)),
                yaw: state.yaw,
                pitch: state.pitch,
                token: join.token,
                ..self.welcome.clone()
            });
            let (sender, requests) = mpsc::channel(REQUEST_QUEUE);
            let (replace, replaced) = oneshot::channel();
            let accepted = Accepted {
                requests: sender,
                replaced,
            };
            if join.outbound.try_send(encode(welcome)).is_err()
                || join.accepted.send(accepted).is_err()
            {
                // Already gone.
                continue;
            }
            self.last_id = id;
            if let Some(account) = join.account {
                log(format!("{} joined with account {account}", join.name));
            }
            let mut player = Player::new(
                id,
                join.name,
                state,
                requests,
                join.outbound,
                replace,
                self.everything.clone(),
            );
            player.new_estates = self.plots.owners().map(str::to_owned).collect();
            self.players.push(player);
            any = true;
        }
        any
    }

    pub(super) fn update_player_list(&mut self) {
        let players = (self.players.iter())
            .map(|player| ListedPlayer {
                id: player.id,
                name: player.name.clone(),
            })
            .collect();
        self.player_list = encode(server_message::Message::PlayerList(PlayerList { players }));
        for player in &mut self.players {
            player.needs_player_list = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use game_core::catalog::AIR;
    use game_core::position::BlockPos;
    use game_proto::Input;
    use tempfile::TempDir;

    use super::*;
    use crate::simulation::tests::game::*;

    #[test]
    fn a_returning_player_continues_in_the_same_place_or_above_it() {
        let folder = TempDir::new().unwrap();
        let mut game = Game::open(&folder.path().join("world.db"));
        let mut client = game.join("Ann");
        game.load(&mut client);
        for _ in 0..40 {
            client.send(Input {
                yaw: 1.0,
                pitch: 0.5,
                ..NORTH_EAST
            });
            game.simulation.step();
        }
        for _ in 0..40 {
            client.send(Input {
                yaw: 1.0,
                pitch: 0.5,
                ..Input::default()
            });
            game.simulation.step();
        }
        let left = game.player(&client).state();
        assert_ne!(left.position, client.spawn);
        assert_eq!((left.yaw, left.pitch), (1.0, 0.5));
        // Stays near, so that the land stays loaded.
        let stranger = game.join("ann");
        assert_eq!(stranger.spawn, game.simulation.spawn.position);
        drop(client);
        game.simulation.step();
        assert_eq!(game.simulation.players.len(), 1);

        let client = game.join("Ann");
        assert_eq!(client.spawn, left.position);
        assert_eq!(game.player(&client).state(), left);

        // Someone builds there, and then nobody is near until it is unloaded.
        let [x, y, z] = left.position.map(|value| value.floor() as i32);
        let feet = BlockPos::new(x, y, z).unwrap();
        let solid = game.simulation.world.block(ground(&game)).unwrap();
        assert!(game.simulation.world.set_block(feet, solid));
        drop((client, stranger));
        game.wait_until("unloading", |simulation| is_unloaded(simulation, feet));
        let mut client = game.join("Ann");
        assert_eq!(client.spawn, left.position);
        game.load(&mut client);
        let [_, height, _] = game.player(&client).body.position;
        assert_eq!(height, f64::from(y) + 1.0);
    }

    #[test]
    fn a_second_connection_takes_over_the_player() {
        let mut game = Game::start();
        let mut old = game.join("Ann");
        let mut other = game.join("Ben");
        game.load(&mut old);
        old.send(NORTH_EAST);
        game.simulation.step();
        let place = game.player(&old).body.position;
        assert_ne!(place, old.spawn);

        let mut new = game.join("Ann");

        assert_eq!(new.spawn, place);
        assert_ne!(new.id, old.id);
        assert_eq!(old.replaced.try_recv(), Ok(()));
        assert!(new.replaced.try_recv().is_err());
        assert_eq!(game.simulation.players.len(), 2);
        other.read();
        game.simulation.step();
        other.read();
        assert_eq!(other.names, ["Ben", "Ann"]);
        // What the old connection still sends has no effect.
        assert!((old.requests.try_send(PlayerRequest::Input(NORTH_EAST))).is_err());

        // It also ends if the new connection is gone already, and nothing is lost.
        let (accepted, _) = oneshot::channel();
        let gone = Join {
            name: "Ann".to_owned(),
            account: None,
            token: String::new(),
            outbound: mpsc::channel(1).0,
            accepted,
        };
        game.joins.send(gone).unwrap();
        game.simulation.step();
        assert_eq!(new.replaced.try_recv(), Ok(()));
        assert_eq!(game.simulation.players.len(), 1);
        assert_eq!(game.join("Ann").spawn, place);
    }

    #[test]
    fn a_player_who_is_taken_over_while_digging_starts_again() {
        let mut game = Game::start();
        let mut old = game.join("Ann");
        game.load(&mut old);
        let first = ground(&game);
        game.dig_down(&mut old, first);
        for _ in 0..10 {
            old.send(DOWN);
            game.simulation.step();
        }
        let second = beside(first, 0, -1, 0);
        let digs = Input {
            action: dig(second),
            ..DOWN
        };
        for _ in 0..9 {
            assert!(!game.act(&mut old, digs, second));
        }
        // The input that would finish it is on the way when the other connection takes over.
        old.send(digs);
        let mut new = game.join("Ann");
        assert_ne!(game.block(second), AIR);
        assert_eq!(
            new.inventory,
            HashMap::from([(game.number("dirt").into(), 1)])
        );

        game.load(&mut new);
        assert_eq!(game.dig_down(&mut new, second), 10);
        assert_eq!(game.carried(&new), [("dirt".to_owned(), 2)]);
        assert_eq!(game.simulation.players.len(), 1);
        game.assert_knows_everything(&mut new);
    }
}
