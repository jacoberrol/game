//! One player on the server: what they do and have, and what they were already told.

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};

use game_core::inventory::Inventory;
use game_core::movement;
use game_core::plots::Plots;
use game_core::position::{BlockPos, PlotPos};
use game_proto::input::Action;
use game_proto::{
    AllowPlayer, ChangedBlock, ChangedBlocks, ColumnPosition, DropColumns, Estate, Estates, Flight,
    Input, MAX_CHANGED_BLOCKS, MAX_ESTATES, PlotPosition, Refusal, Refused, StorageClosed,
    server_message,
};
use prost::bytes::Bytes;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message as Frame;

use super::herds::Herds;
use super::{KEEP_REACH, position};
use crate::encode;
use crate::pace::Pace;
use crate::saving::PlayerState;
use crate::world::{ColumnPos, World};

/// Most columns sent to one player in a step, so that positions do not wait behind many.
const COLUMNS_PER_STEP: usize = 8;
/// How many of a player's next columns are generated ahead.
const COLUMNS_AHEAD: usize = 16;

/// Inputs kept for later steps. Few, because they delay everything the player does after.
pub(super) const MAX_WAITING_INPUTS: usize = 5;
/// Requests taken from a player's network task in one step. More wait there.
pub(super) const REQUEST_QUEUE: usize = 64;

/// What a joined player asks the simulation for.
pub enum PlayerRequest {
    Input(Input),
    Allow(AllowPlayer),
    /// The content of a pong of the WebSocket.
    Pong(Bytes),
}

pub(super) struct Player {
    pub(super) id: u32,
    pub(super) name: String,
    pub(super) body: movement::Player,
    /// The land here was not loaded yet, so it is not known whether the place is free.
    pub(super) arriving: bool,
    /// An input that only looks where the player looks, and stays in the air while they fly.
    pub(super) look: movement::Input,
    /// What the player digs, builds and crafts with.
    pub(super) inventory: Inventory,
    /// What the player really carries, while `inventory` is endless.
    set_aside: Option<Inventory>,
    /// What the last input dug or sheared, unless it is done.
    pub(super) digging: Option<Digging>,
    /// From the player's network task.
    requests: mpsc::Receiver<PlayerRequest>,
    /// Inputs that have not run yet, oldest first.
    pub(super) waiting: VecDeque<Input>,
    /// Whom the player allowed or removed since the last step.
    pub(super) allowing: Vec<AllowPlayer>,
    /// How many inputs may run now. It grows by one each step, so that nobody moves faster
    /// than real time.
    pub(super) allowance: u32,
    /// How many steps in the air the player has waited for inputs. Only a step that the player
    /// makes takes one off again, so a new gap gives no new time.
    pub(super) behind: u32,
    /// Number of the last input that ran or was skipped.
    pub(super) last_input: u64,
    pub(super) outbound: mpsc::Sender<Frame>,
    /// How much land the connection can take.
    pub(super) pace: Pace,
    /// Tells the network task that someone else has joined with this name.
    pub(super) replace: oneshot::Sender<()>,
    pub(super) needs_player_list: bool,
    /// The next positions tell the time.
    pub(super) needs_clock: bool,
    /// The columns the player has.
    pub(super) columns: HashSet<ColumnPos>,
    /// Blocks in those columns that changed since they were sent.
    pub(super) changed: BTreeMap<BlockPos, u16>,
    /// The animals of which the player does not know the newest state, by ID. Some can be in columns
    /// that the player no longer has.
    pub(super) animals: BTreeSet<u32>,
    /// The player does not know the newest inventory.
    pub(super) needs_inventory: bool,
    /// The player gets its contents after each change.
    pub(super) open_storage: Option<BlockPos>,
    /// The player does not know the newest contents of the open storage.
    pub(super) needs_storage: bool,
    /// The storage that was closed for the player, who was not told yet.
    lost_storage: Option<BlockPos>,
    /// Why the last action was refused, if the player was not told yet. Only one waits, so that
    /// nobody can fill their queue with these.
    refused: Option<Refused>,
    /// The owners of estates of which the player does not know the newest state.
    pub(super) new_estates: BTreeSet<String>,
}

/// What takes a player several inputs.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Work {
    Dig(BlockPos),
    /// The ID of the animal.
    Shear(u32),
}

pub(super) struct Digging {
    pub(super) work: Work,
    /// How many inputs in a row have done this.
    pub(super) steps: u32,
}

impl Digging {
    /// How many inputs in a row have done this, with the one that runs now. `last` is what the input
    /// before did.
    pub(super) fn count(last: Option<Self>, work: Work) -> u32 {
        last.filter(|last| last.work == work)
            .map_or(1, |last| last.steps + 1)
    }
}

impl Player {
    pub(super) fn new(
        id: u32,
        name: String,
        state: PlayerState,
        requests: mpsc::Receiver<PlayerRequest>,
        outbound: mpsc::Sender<Frame>,
        replace: oneshot::Sender<()>,
        everything: Option<Inventory>,
    ) -> Self {
        let (inventory, set_aside) = match everything {
            Some(everything) => (everything, Some(state.inventory)),
            None => (state.inventory, None),
        };
        Self {
            id,
            name,
            body: movement::Player {
                position: state.position,
                velocity: [0.0; 3],
                on_ground: true,
            },
            arriving: true,
            look: look(state.yaw, state.pitch),
            inventory,
            set_aside,
            digging: None,
            requests,
            waiting: VecDeque::new(),
            allowing: Vec::new(),
            allowance: 0,
            behind: 0,
            last_input: 0,
            outbound,
            pace: Pace::new(),
            replace,
            needs_player_list: true,
            // The welcome has it.
            needs_clock: false,
            columns: HashSet::new(),
            changed: BTreeMap::new(),
            animals: BTreeSet::new(),
            needs_inventory: false,
            open_storage: None,
            needs_storage: false,
            lost_storage: None,
            refused: None,
            new_estates: BTreeSet::new(),
        }
    }

    /// Tells the player soon. An endless inventory never changes.
    pub(super) fn inventory_changed(&mut self) {
        self.needs_inventory = !self.inventory.is_endless();
    }

    pub(super) fn column(&self) -> ColumnPos {
        ColumnPos::at(self.body.position)
    }

    pub(super) fn state(&self) -> PlayerState {
        PlayerState {
            position: self.body.position,
            yaw: self.look.yaw,
            pitch: self.look.pitch,
            inventory: self.set_aside.as_ref().unwrap_or(&self.inventory).clone(),
        }
    }

    /// Takes in new requests. Returns false if the player left.
    pub(super) fn receive(&mut self, step: u64) -> bool {
        // Limited, because a player could send faster than this loop reads.
        for _ in 0..REQUEST_QUEUE {
            match self.requests.try_recv() {
                Ok(PlayerRequest::Input(input)) => self.waiting.push_back(input),
                Ok(PlayerRequest::Allow(player)) => self.allowing.push(player),
                Ok(PlayerRequest::Pong(content)) => self.pace.pong(&content, step),
                Err(mpsc::error::TryRecvError::Empty) => break,
                Err(mpsc::error::TryRecvError::Disconnected) => return false,
            }
        }
        true
    }

    /// Takes the next input that may run now, and looks where it looks.
    pub(super) fn next_input(
        &mut self,
        may_fly: bool,
    ) -> Option<(movement::Input, Option<Action>)> {
        if self.allowance == 0 {
            return None;
        }
        let input = self.waiting.pop_front()?;
        self.allowance -= 1;
        self.behind = self.behind.saturating_sub(1);
        self.last_input = input.number;
        let action = input.action;
        let input = movement::Input {
            right: input.right,
            forward: input.forward,
            jump: input.jump,
            yaw: input.yaw,
            pitch: input.pitch,
            fly: (input.fly.filter(|_| may_fly))
                .map(|Flight { up, fast }| movement::Flight { up, fast }),
        }
        .limited();
        self.look = movement::Input {
            fly: input.fly.map(|_| movement::Flight::default()),
            ..look(input.yaw, input.pitch)
        };
        Some((input, action))
    }

    /// Skips the oldest inputs if too many are waiting.
    pub(super) fn skip_inputs(&mut self) {
        while self.waiting.len() > MAX_WAITING_INPUTS {
            if let Some(skipped) = self.waiting.pop_front() {
                self.last_input = skipped.number;
            }
        }
    }

    /// Whether something changed that the player was not told yet.
    pub(super) fn lacks_changes(&self) -> bool {
        self.messages_waiting() > 0
    }

    /// How many messages it takes to tell the player everything that changed.
    pub(super) fn messages_waiting(&self) -> usize {
        self.changed.len().div_ceil(MAX_CHANGED_BLOCKS)
            + usize::from(!self.animals.is_empty())
            + usize::from(self.needs_inventory)
            + usize::from(self.needs_storage && self.open_storage.is_some())
            + usize::from(self.lost_storage.is_some())
            + usize::from(self.refused.is_some())
            + self.new_estates.len().div_ceil(MAX_ESTATES)
    }

    /// Sends the blocks that changed, as far as the queue has room.
    pub(super) fn send_changed_blocks(&mut self) {
        while !self.changed.is_empty() {
            let blocks: Vec<_> = (self.changed.iter().take(MAX_CHANGED_BLOCKS))
                .map(|(&pos, &block)| ChangedBlock {
                    position: Some(position(pos)),
                    block: block.into(),
                })
                .collect();
            let sent = blocks.len();
            let message = server_message::Message::ChangedBlocks(ChangedBlocks { blocks });
            if self.outbound.try_send(encode(message)).is_err() {
                return;
            }
            for _ in 0..sent {
                self.changed.pop_first();
            }
        }
    }

    /// Closes the open storage, which the player did not ask for.
    pub(super) fn lose_storage(&mut self) {
        self.lost_storage = self.open_storage.take();
    }

    pub(super) fn send_lost_storage(&mut self) {
        if let Some(pos) = self.lost_storage {
            let message = server_message::Message::StorageClosed(StorageClosed {
                position: Some(position(pos)),
            });
            if self.outbound.try_send(encode(message)).is_ok() {
                self.lost_storage = None;
            }
        }
    }

    /// Tells the player soon why nothing came of the input that runs now.
    pub(super) fn refuse(&mut self, reason: Refusal) {
        self.refused = Some(Refused {
            input: self.last_input,
            reason: reason.into(),
        });
    }

    pub(super) fn send_refused(&mut self) {
        if let Some(refused) = self.refused {
            let message = server_message::Message::Refused(refused);
            if self.outbound.try_send(encode(message)).is_ok() {
                self.refused = None;
            }
        }
    }

    /// Sends the estates that changed, as far as the queue has room.
    pub(super) fn send_estates(&mut self, plots: &Plots) {
        while !self.new_estates.is_empty() {
            let owners = self.new_estates.iter().take(MAX_ESTATES);
            let estates = owners.map(|owner| {
                let estate = plots.estate(owner).cloned().unwrap_or_default();
                let plot = |plot: PlotPos| PlotPosition {
                    x: plot.x() as i32,
                    z: plot.z() as i32,
                };
                Estate {
                    owner: owner.clone(),
                    plots: estate.plots.into_iter().map(plot).collect(),
                    allowed: estate.allowed.into_iter().collect(),
                }
            });
            let estates: Vec<_> = estates.collect();
            let sent = estates.len();
            let message = server_message::Message::Estates(Estates { estates });
            if self.outbound.try_send(encode(message)).is_err() {
                return;
            }
            for _ in 0..sent {
                self.new_estates.pop_first();
            }
        }
    }

    pub(super) fn send_player_list(&mut self, list: &Frame) {
        if self.needs_player_list && self.outbound.try_send(list.clone()).is_ok() {
            self.needs_player_list = false;
        }
    }

    /// Tells the player to forget columns that are now far away.
    pub(super) fn drop_columns(&mut self) {
        let center = self.column();
        let far = |column: &ColumnPos| !column.is_within(KEEP_REACH, center);
        let columns: Vec<_> = (self.columns.iter().copied().filter(far))
            .map(|ColumnPos { x, z }| ColumnPosition { x, z })
            .collect();
        if columns.is_empty() {
            return;
        }
        let message = encode(server_message::Message::DropColumns(DropColumns {
            columns,
        }));
        if self.outbound.try_send(message).is_ok() {
            self.columns.retain(|column| !far(column));
            // If they come back, they have these changes and maybe newer ones.
            (self.changed).retain(|pos, _| self.columns.contains(&ColumnPos::of(pos.chunk())));
        }
    }

    /// Sends the closest columns the player lacks, in order.
    pub(super) fn send_columns(&mut self, view: &[(i32, i32)], world: &mut World, herds: &Herds) {
        let center = self.column();
        let missing: Vec<_> = (view.iter())
            .map(|(x, z)| ColumnPos {
                x: center.x + x,
                z: center.z + z,
            })
            .filter(|column| column.is_in_world() && !self.columns.contains(column))
            .take(COLUMNS_AHEAD)
            .collect();
        let mut sending = true;
        for (sent, column) in missing.into_iter().enumerate() {
            // Asks for every column, so that those not sent now are generated.
            let message = world.message(column);
            // The other half of the queue is for everything that should not wait.
            sending &= sent < COLUMNS_PER_STEP
                && self.pace.has_room()
                && self.outbound.capacity() > self.outbound.max_capacity() / 2;
            let size = message.as_ref().map_or(0, Frame::len);
            sending =
                sending && message.is_some_and(|message| self.outbound.try_send(message).is_ok());
            if sending {
                self.columns.insert(column);
                self.animals.extend(herds.in_column(column));
                self.pace.land_sent(size);
            }
        }
    }

    /// Asks when the land sent so far has arrived. If the queue is full, the next step does.
    pub(super) fn send_ping(&mut self, step: u64) {
        if let Some(content) = self.pace.next_ping()
            && self.outbound.try_send(Frame::Ping(content)).is_ok()
        {
            self.pace.ping_sent(step);
        }
    }
}

/// An input that only looks somewhere.
pub(super) fn look(yaw: f64, pitch: f64) -> movement::Input {
    movement::Input {
        yaw,
        pitch,
        ..movement::Input::default()
    }
}

#[cfg(test)]
mod tests {
    use std::thread;
    use std::time::{Duration, Instant};

    use tempfile::TempDir;

    use super::*;
    use crate::simulation::STEPS_PER_POSITIONS;
    use crate::simulation::tests::game::*;
    use crate::{Config, WorldFile};

    #[test]
    fn land_arrives_closest_first_and_is_dropped_after_walking_away() {
        let mut game = Game::start();
        let mut client = game.join("walker");
        let start = game.player(&client).column();

        game.load(&mut client);

        assert!((client.columns).is_sorted_by_key(|column| distance(*column, start)));
        assert_eq!(client.columns.len(), in_view(start).len());

        let mut steps = 0;
        while client.dropped.is_empty() {
            client.send(NORTH_EAST);
            game.simulation.step();
            client.read();
            steps += 1;
            assert!(steps < 5000, "stuck at {:?}", client.positions.position);
        }
        game.load(&mut client);

        let center = game.player(&client).column();
        let near = |&(x, z): &(i32, i32)| ColumnPos { x, z }.is_within(KEEP_REACH, center);
        assert!(client.columns.iter().all(near));
        assert!(!client.dropped.iter().any(near));
    }

    #[test]
    fn a_player_who_never_answers_pings_gets_no_more_land_but_everything_else() {
        let mut game = Game::start();
        let (mut silent, mut other) = (game.join("silent"), game.join("other"));
        // Nobody receives the pongs.
        let (requests, _pongs) = mpsc::channel(1);
        let inputs = std::mem::replace(&mut silent.requests, requests);
        let deadline = Instant::now() + Duration::from_secs(20);
        while silent.columns.is_empty() {
            assert!(Instant::now() < deadline, "no land");
            game.simulation.step();
            silent.read();
            thread::sleep(Duration::from_millis(1));
        }

        game.load(&mut other);
        silent.read();
        silent.requests = inputs;
        silent.send(DOWN);
        (0..2 * STEPS_PER_POSITIONS).for_each(|_| game.simulation.step());
        silent.read();

        assert_eq!(silent.columns.len(), 1);
        assert_eq!(silent.positions.last_input, 1);
        assert_eq!(silent.names, ["silent", "other"]);

        // In the end, the connection counts as dead.
        game.simulation.send_limit = Duration::ZERO;
        game.simulation.step();
        assert!(silent.messages.try_recv().is_err() && silent.messages.is_closed());
        game.simulation.step();
        other.read();
        assert_eq!(other.names, ["other"]);
    }

    #[test]
    fn only_the_last_refusal_waits_and_comes_before_the_positions_with_its_input() {
        let mut game = Game::start();
        let mut client = game.join("Ann");
        game.load(&mut client);
        game.keep_animals_still(&mut [&mut client]);
        let capacity = client.messages.max_capacity();
        // Reads nothing.
        while client.messages.len() < capacity {
            let list = Frame::Text("full".into());
            game.player(&client).outbound.try_send(list).unwrap();
        }
        for number in 1..=100 {
            let player = game.player(&client);
            player.last_input = number;
            player.refuse(Refusal::InventoryFull);
            assert_eq!(player.messages_waiting(), 1);
            game.simulation.step();
        }
        game.player(&client).refuse(Refusal::DoorwayNotClear);
        while client.messages.try_recv().is_ok() {}
        client.last_number = 100;
        for _ in 0..STEPS_PER_POSITIONS {
            game.simulation.step();
        }
        while client.refusal.is_none() {
            assert!(client.read_one());
            assert!(client.positions.last_input < 100);
        }
        assert_eq!(client.refusal.take(), Some(Refusal::DoorwayNotClear));
        client.read();
        assert_eq!((client.refusal, client.positions.last_input), (None, 100));
    }

    /// Lets a player fall to where `hole` was. Returns a block beside it, and how to look at it.
    fn fall_into_hole(game: &mut Game, client: &mut Client, hole: BlockPos) -> (BlockPos, Input) {
        (0..20).for_each(|_| game.run(client, None));
        let look = Input {
            yaw: std::f64::consts::FRAC_PI_2,
            pitch: -0.5,
            ..DOWN
        };
        (beside(hole, 1, 0, 0), look)
    }

    #[test]
    fn building_with_everything_uses_up_nothing_and_keeps_what_is_really_carried() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("world.db");
        let real = owned([("planks", 3), ("wood", 1000 - 3)]);
        let mut game = Game::open(&path);
        let client = game.join("Ann");
        game.give(&client, &[("planks", 3), ("wood", 1000 - 3)]);
        game.simulation.stop().unwrap();

        let everything = || Config {
            world: Some(WorldFile::open(&path, None).unwrap()),
            solo: true,
            everything: true,
            ..Config::default()
        };
        let mut game = Game::with(everything());
        let mut client = game.join("Ann");
        game.load(&mut client);
        let endless = game.player(&client).inventory.clone();
        assert!(endless.is_endless());
        let pos = ground(&game);
        // With the best tool, and although there is really no room.
        let grass = game.dig_down(&mut client, pos);
        assert_eq!(grass, 4);
        let (side, look) = fall_into_hole(&mut game, &mut client, pos);
        let input = |action| Input { action, ..look };
        for block in ["lantern", "ladder", "rock", "storage"] {
            while !game.act(&mut client, input(dig(side)), side) {}
            let number = game.number(block);
            assert!(
                game.act(&mut client, input(place(number, side)), side),
                "{block}"
            );
        }
        let pos = side;
        let craft = game.craft("metal_block", 1);
        game.run(&mut client, craft);
        // What is put in is really there, up to the limit of the storage.
        let coal = game.number("coal");
        let mut run = |game: &mut Game, action| {
            game.act(&mut client, input(action), pos);
        };
        run(&mut game, open(pos));
        run(&mut game, put(pos, coal, 5001));
        assert_eq!(game.stored(pos), []);
        run(&mut game, put(pos, coal, 5000));
        assert_eq!(game.stored(pos), owned([("coal", 5000)]));
        run(&mut game, take(pos, coal, 4000));

        assert_eq!(game.player(&client).inventory, endless);
        // Joining again, leaving, and a killed server do not change it either.
        let client = game.join("Ann");
        assert_eq!(game.named(&client.inventory), real);
        drop(client);
        game.wait_until("Ann leaving", |simulation| simulation.players.is_empty());
        game.wait_until_saved();
        game.kill();

        let mut game = Game::open(&path);
        let client = game.join("Ann");
        assert_eq!(game.carried(&client), real);
        assert_eq!(game.stored(pos), owned([("coal", 1000)]));
    }

    #[test]
    fn only_a_solo_game_has_everything() {
        for (solo, everything) in [(false, true), (true, false), (false, false)] {
            let mut game = Game::with(Config {
                solo,
                everything,
                ..Config::default()
            });
            let mut client = game.join("Ann");
            game.load(&mut client);
            let pos = ground(&game);
            game.dig_down(&mut client, pos);
            let (side, look) = fall_into_hole(&mut game, &mut client, pos);
            let input = |action| Input { action, ..look };
            while !game.act(&mut client, input(dig(side)), side) {}
            let [lantern, dirt] = ["lantern", "dirt"].map(|id| game.number(id));
            let craft = game.craft("planks", 1);
            game.run(&mut client, craft);
            assert!(!game.act(&mut client, input(place(lantern, side)), side));
            assert_eq!(game.carried(&client), owned([("dirt", 2)]));
            // The same with something that is there.
            assert!(game.act(&mut client, input(place(dirt, side)), side));
            assert_eq!(game.carried(&client), owned([("dirt", 1)]));
            game.assert_knows_everything(&mut client);
        }
    }
}
