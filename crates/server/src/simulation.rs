//! The simulation: one thread that owns the world and the players.
//!
//! Network tasks reach it only through queues, and it never waits for them.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::num::NonZeroU32;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use game_core::TICKS_PER_SECOND;
use game_core::building::{self, BlockRules, Target};
use game_core::catalog::{AIR, Catalog, ItemCounts, ItemNumbers};
use game_core::inventory::Inventory;
use game_core::movement::{self, Spaces};
use game_core::position::BlockPos;
use game_core::slope;
use game_core::worldgen::{self, WorldGenerator};
use game_proto::input::Action;
use game_proto::{
    BlockPosition, ChangedBlock, ChangedBlocks, ColumnPosition, Craft, DropColumns, Input,
    ListedPlayer, MAX_CHANGED_BLOCKS, MoveAnswer, MoveItems, MoveRefusal, MoveTo, OtherPlayer,
    Place, PlayerList, Positions, StorageClosed, StorageContents, TurnDoor, Vector, Welcome,
    move_answer, server_message,
};
use prost::bytes::Bytes;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message as Frame;

use crate::clock::WorldClock;
use crate::pace::Pace;
use crate::saving::{self, Changes, PlayerState, Saver, Unsaved};
use crate::world::{ColumnPos, World};
use crate::{CatalogText, Config, encode, log};

const WORLDGEN: &str = include_str!("../../../data/worldgen.toml");
const MOVEMENT: &str = include_str!("../../../data/movement.toml");
const BUILDING: &str = include_str!("../../../data/building.toml");

const STEP: Duration = Duration::from_millis(1000 / TICKS_PER_SECOND as u64);
/// Positions go out 10 times a second.
const STEPS_PER_POSITIONS: u64 = TICKS_PER_SECOND as u64 / 10;
/// Players get the time again every 2 seconds.
const STEPS_PER_CLOCK: u64 = 2 * TICKS_PER_SECOND as u64;
const STEPS_PER_UNLOAD: u64 = TICKS_PER_SECOND as u64;
const STEPS_PER_SAVE: u64 = TICKS_PER_SECOND as u64;

/// How many columns away players get chunks and see each other. The client draws one less.
const VIEW_REACH: i32 = 9;
/// How many columns away chunks are kept. Farther than the view, so that walking back and
/// forth does not send them again.
const KEEP_REACH: i32 = 11;
/// Most columns sent to one player in a step, so that positions do not wait behind many.
const COLUMNS_PER_STEP: usize = 8;
/// How many of a player's next columns are generated ahead.
const COLUMNS_AHEAD: usize = 16;

/// Steps a player can catch up after a pause in their inputs.
const MAX_ALLOWANCE: u32 = 10;
/// Inputs kept for later steps. Few, because they delay everything the player does after.
const MAX_WAITING_INPUTS: usize = 5;
/// Requests taken from a player's network task in one step. More wait there.
const REQUEST_QUEUE: usize = 64;

/// A player who said hello.
pub struct Join {
    pub name: String,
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

/// What a joined player asks the simulation for.
pub enum PlayerRequest {
    Input(Input),
    MoveTo(MoveTo),
    /// The content of a pong of the WebSocket.
    Pong(Bytes),
}

/// The built-in rules for building.
///
/// # Panics
///
/// If `data/building.toml`, which is built in, is invalid.
pub fn building() -> building::Settings {
    building::Settings::parse(BUILDING).expect("the building settings are valid")
}

/// Runs the game until the sender of `stopping` is gone, and then saves it.
pub fn run(
    mut config: Config,
    joins: Receiver<Join>,
    stopping: &Receiver<()>,
) -> Result<(), saving::Error> {
    let step_times = config.step_times.take();
    let mut simulation = Simulation::new(config, joins);
    let mut last_log: Option<Instant> = None;
    let mut next = Instant::now();
    while !matches!(stopping.try_recv(), Err(TryRecvError::Disconnected)) {
        let start = Instant::now();
        simulation.step();
        let took = start.elapsed();
        if let Some(step_times) = &step_times {
            // The receiver may have seen enough.
            let _ = step_times.send(took);
        }

        next += STEP;
        let now = Instant::now();
        if let Some(late) = now.checked_duration_since(next) {
            if last_log.is_none_or(|at| at.elapsed() >= Duration::from_secs(1)) {
                log(format!(
                    "the simulation is {late:.1?} late; the last step took {took:.1?}"
                ));
                last_log = Some(now);
            }
            // Skip the lost time instead of catching up with a burst of steps.
            next = now;
        } else {
            thread::sleep(next - now);
        }
    }
    simulation.stop()
}

struct Simulation {
    joins: Receiver<Join>,
    catalog: Catalog,
    /// Every item that anyone carries has a number.
    numbers: ItemNumbers,
    rules: BlockRules,
    movement: movement::Settings,
    spaces: Spaces,
    world: World,
    clock: WorldClock,
    /// Whether players may move to any free place at once.
    solo: bool,
    /// What everyone uses instead of what they carry, in a solo game with every item.
    everything: Option<Inventory>,
    /// How long land may take to arrive before the player is disconnected.
    send_limit: Duration,
    /// What every new player gets, except for their ID and the time.
    welcome: Welcome,
    /// Where new players start.
    spawn: movement::Player,
    /// What new players carry.
    no_items: Inventory,
    /// From a player's own column to those in view, closest first.
    view: Vec<(i32, i32)>,
    /// In the order they joined.
    players: Vec<Player>,
    /// Everyone who ever joined, by name. Those who are playing are brought up to date before
    /// each write and when they leave.
    known: HashMap<String, PlayerState>,
    /// Names in `known` that differ from the file.
    unsaved_players: Unsaved<String>,
    /// What is in storage blocks, without the empty ones. Only `contents` knows the limits.
    storages: HashMap<BlockPos, Inventory>,
    /// The storage blocks whose contents differ from the file.
    unsaved_storages: Unsaved<BlockPos>,
    /// `None` if the world has no file.
    saver: Option<Saver>,
    /// The first step that may write again.
    next_save: u64,
    /// The encoded list of all players.
    player_list: Frame,
    last_id: u32,
    steps: u64,
}

impl Simulation {
    /// # Panics
    ///
    /// If the catalog or another file in `data/`, which is built in, is invalid.
    fn new(config: Config, joins: Receiver<Join>) -> Self {
        let (text, seed, numbers, known, storages, readers, saver) = match config.world {
            Some(file) => {
                let saver = Saver::start(file.writer);
                (
                    file.catalog,
                    file.seed,
                    Some(file.numbers),
                    file.players,
                    file.storages,
                    file.readers,
                    Some(saver),
                )
            }
            None => {
                let text = config.catalog;
                let (known, storages) = (HashMap::new(), HashMap::new());
                (text, config.seed, None, known, storages, Vec::new(), None)
            }
        };
        let catalog = text.parse().expect("the catalog is valid");
        let numbers = numbers.unwrap_or_else(|| {
            let mut numbers = ItemNumbers::default();
            (numbers.extend(&catalog)).expect("the catalog fits the numbers");
            numbers
        });
        let worldgen =
            worldgen::Settings::parse(WORLDGEN, &catalog).expect("the world settings are valid");
        let generator = WorldGenerator::new(seed, &worldgen, &numbers)
            .expect("every block in the world settings has a number");
        let movement =
            movement::Settings::parse(MOVEMENT).expect("the movement settings are valid");

        let block = generator.spawn();
        let spawn = movement::Player {
            position: [
                f64::from(block.x()) + 0.5,
                f64::from(block.y()),
                f64::from(block.z()) + 0.5,
            ],
            velocity: [0.0; 3],
            on_ground: true,
        };
        let CatalogText { items, recipes } = text;
        let welcome = Welcome {
            player_id: 0,
            spawn: Some(vector(spawn.position)),
            items,
            recipes,
            movement: MOVEMENT.to_owned(),
            item_numbers: (numbers.entries())
                .map(|(number, id)| (number.into(), id.to_owned()))
                .collect(),
            building: BUILDING.to_owned(),
            // Each player has their own.
            clock: None,
            inventory: None,
            yaw: 0.0,
            pitch: 0.0,
        };
        let building = building();
        let everything = (config.solo && config.everything).then(|| Inventory::endless(&catalog));
        Self {
            joins,
            no_items: Inventory::new(building.carry_limit()),
            rules: BlockRules::new(building, &catalog, &numbers),
            movement,
            spaces: Spaces::new(&catalog, &numbers),
            catalog,
            numbers,
            world: World::new(generator, readers),
            clock: WorldClock::new(config.clock),
            solo: config.solo,
            send_limit: config.send_limit,
            everything,
            welcome,
            spawn,
            view: columns_in_view(),
            players: Vec::new(),
            known,
            unsaved_players: Unsaved::default(),
            storages,
            unsaved_storages: Unsaved::default(),
            saver,
            next_save: 0,
            player_list: Frame::Binary(Bytes::new()),
            last_id: 0,
            steps: 0,
        }
    }

    /// Advances the game by one step.
    fn step(&mut self) {
        self.steps += 1;
        self.world.receive();

        let left: Vec<_> = (self.players)
            .extract_if(.., |player| {
                !player.receive(self.solo, self.steps) || player.pace.is_stuck(self.send_limit)
            })
            .collect();
        for player in &left {
            self.remember(player.name.clone(), player.state());
        }
        let joined = self.accept_joins();
        if !left.is_empty() || joined {
            self.update_player_list();
        }

        for index in 0..self.players.len() {
            self.move_player(index);
            self.run_inputs(index);
        }
        self.close_storages();
        for index in 0..self.players.len() {
            self.send_changes(index);
        }

        if self.steps.is_multiple_of(STEPS_PER_CLOCK) {
            for player in &mut self.players {
                player.needs_clock = true;
            }
        }
        if self.steps.is_multiple_of(STEPS_PER_POSITIONS) {
            for index in 0..self.players.len() {
                // The network can make room at any moment. Without this, positions could overtake
                // the changes, and clients take it that what their last input did came before.
                if self.players[index].lacks_changes() {
                    continue;
                }
                let positions = self.positions_for(&self.players[index]);
                let player = &mut self.players[index];
                // If the queue is full, a newer update follows soon.
                if player.outbound.try_send(positions).is_ok() {
                    player.needs_clock = false;
                }
            }
        }
        for player in &mut self.players {
            player.send_player_list(&self.player_list);
            player.drop_columns();
            player.send_columns(&self.view, &mut self.world);
            player.send_ping(self.steps);
        }

        if self.steps.is_multiple_of(STEPS_PER_UNLOAD) {
            let centers: Vec<_> = self.players.iter().map(Player::column).collect();
            self.world
                .retain(|column| (centers.iter()).any(|&at| column.is_within(KEEP_REACH, at)));
        }
        self.save();
    }

    /// Does the move that a player asked for, if there is one and it is allowed.
    fn move_player(&mut self, index: usize) {
        let Some(MoveTo { id, position }) = self.players[index].move_to.take() else {
            return;
        };
        let place = self.free_place(position);
        let player = &mut self.players[index];
        let result = match place {
            Ok(place) => {
                player.move_to_place(place);
                move_answer::Result::Position(vector(place))
            }
            Err(refusal) => move_answer::Result::Refusal(refusal.into()),
        };
        player.move_answer = Some(MoveAnswer {
            id,
            result: Some(result),
        });
    }

    /// Where a player can stand or fall who asks to be at `position`, or why that is not possible.
    fn free_place(&self, position: Option<Vector>) -> Result<[f64; 3], MoveRefusal> {
        let Vector { x, y, z } = position.ok_or(MoveRefusal::Outside)?;
        let place = [x, y, z];
        if !movement::is_in_reach(&self.movement, place) {
            return Err(MoveRefusal::Outside);
        }
        if !has_land(&self.movement, &self.world, place) {
            return Err(MoveRefusal::NotLoaded);
        }
        let space = |pos| self.spaces.space(pos, |pos| self.world.block(pos));
        movement::fit(&self.movement, place, space).ok_or(MoveRefusal::InBlock)
    }

    /// Runs as many of a player's inputs as real time allows.
    fn run_inputs(&mut self, index: usize) {
        let space = |pos| self.spaces.space(pos, |pos| self.world.block(pos));
        let player = &mut self.players[index];
        if player.arriving && has_land(&self.movement, &self.world, player.body.position) {
            player.body = movement::raise(&self.movement, player.body, space);
            player.arriving = false;
        }
        if player.allowance < MAX_ALLOWANCE {
            player.allowance += 1;
        } else if player.waiting.is_empty() && !player.arriving {
            // Without inputs for this long, the player still falls. This uses up the step
            // that did not fit in the allowance.
            player.body = movement::step(&self.movement, player.body, player.look, space);
        }
        while let Some((input, action)) = self.players[index].next_input() {
            // First, because the player chose it before moving.
            self.act(index, action);
            let space = |pos| self.spaces.space(pos, |pos| self.world.block(pos));
            let player = &mut self.players[index];
            // Until the land is here, slopes can have another shape and lift the player.
            if !player.arriving {
                player.body = movement::step(&self.movement, player.body, input, space);
            }
        }
        self.players[index].skip_inputs();
    }

    /// Does what a player does besides moving, if that is allowed. Otherwise nothing changes.
    fn act(&mut self, index: usize, action: Option<Action>) {
        // Only an input that goes on with it brings this back.
        let digging = self.players[index].digging.take();
        match action {
            Some(Action::Dig(block)) => self.dig(index, block, digging),
            Some(Action::Place(place)) => self.place(index, place),
            Some(Action::Craft(craft)) => self.craft(index, craft),
            Some(Action::OpenStorage(block)) => self.open_storage(index, block),
            Some(Action::MoveItems(items)) => self.move_items(index, items),
            Some(Action::CloseStorage(_)) => self.players[index].open_storage = None,
            Some(Action::TurnDoor(door)) => self.turn_door(index, door),
            None => {}
        }
    }

    /// The block that a player really looks at.
    fn target(&self, player: &Player) -> Option<Target> {
        let eye = self.movement.eye(player.body.position);
        let block_at = |pos| self.world.block(pos);
        (self.rules).find_target(eye, player.look.yaw, player.look.pitch, block_at)
    }

    /// Digs for one step. `digging` is what the player's last input dug.
    fn dig(&mut self, index: usize, block: BlockPosition, digging: Option<Digging>) {
        let player = &self.players[index];
        let Some(Target { block: pos, .. }) = self.target(player) else {
            return;
        };
        let block_there = self.world.block(pos);
        let Some(dig) = block_there.and_then(|block| self.rules.dig(block)) else {
            return;
        };
        if block_pos(block) != Some(pos) {
            return;
        }
        let steps = match digging {
            Some(digging) if digging.block == pos => digging.steps + 1,
            _ => 1,
        };
        let player = &mut self.players[index];
        if steps < player.inventory.dig_steps(&self.catalog, dig) {
            player.digging = Some(Digging { block: pos, steps });
        } else if !self.storages.contains_key(&pos) && player.inventory.add(&dig.gives).is_ok() {
            // What is in a block would be lost, also if it is no storage any more.
            player.inventory_changed();
            self.change_block(pos, AIR);
        }
    }

    fn place(&mut self, index: usize, Place { item, position }: Place) {
        let player = &self.players[index];
        let yaw = player.look.yaw;
        let Some(target) = self.target(player) else {
            return;
        };
        let (Some(place), Some(side)) = (target.in_front(), target.side) else {
            return;
        };
        if position.and_then(block_pos) != Some(place) {
            return;
        }
        let Ok(block) = u16::try_from(item) else {
            return;
        };
        let Some(id) = self.numbers.id(block) else {
            return;
        };
        let players = self.positions();
        let builder = player.body.position;
        let block_at = |pos| self.world.block(pos);
        if !(self.rules).can_place(&self.movement, block, place, builder, &players, block_at) {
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
    fn positions(&self) -> Vec<[f64; 3]> {
        let positions = self.players.iter().map(|player| player.body.position);
        positions.collect()
    }

    fn turn_door(&mut self, index: usize, TurnDoor { position, open }: TurnDoor) {
        let target = self.target(&self.players[index]).map(|target| target.block);
        let Some(pos) = target.filter(|&pos| position.and_then(block_pos) == Some(pos)) else {
            return;
        };
        let (players, block_at) = (self.positions(), |pos| self.world.block(pos));
        let parts = (self.rules).turn_door(&self.movement, pos, open, &players, block_at);
        for (part, block) in parts.into_iter().flatten() {
            if self.world.block(part) != Some(block) {
                self.change_block(part, block);
            }
        }
    }

    fn craft(&mut self, index: usize, Craft { recipe, times }: Craft) {
        let recipe = usize::try_from(recipe)
            .ok()
            .and_then(|recipe| self.catalog.recipes().get(recipe));
        let (Some(recipe), Some(times)) = (recipe, NonZeroU32::new(times)) else {
            return;
        };
        let player = &mut self.players[index];
        if (player.inventory.craft(&self.catalog, recipe, times)).is_ok() {
            player.inventory_changed();
        }
    }

    fn open_storage(&mut self, index: usize, block: BlockPosition) {
        let player = &self.players[index];
        let target = self.target(player).map(|target| target.block);
        let Some(pos) = target.filter(|&pos| block_pos(block) == Some(pos)) else {
            return;
        };
        if self.contents(pos).is_some() {
            let player = &mut self.players[index];
            player.open_storage = Some(pos);
            player.needs_storage = true;
        }
    }

    /// Everything in a storage with room up to its limit, or `None` if there is no storage.
    fn contents(&self, pos: BlockPos) -> Option<Inventory> {
        let limit = self.rules.storage_limit(self.world.block(pos)?)?;
        let contents = self.storages.get(&pos).cloned();
        Some(contents.unwrap_or(Inventory::new(limit)).with_limit(limit))
    }

    /// The storage that a player has open, if it is still there and in reach.
    fn usable_storage(&self, player: &Player) -> Option<(BlockPos, Inventory)> {
        let eye = self.movement.eye(player.body.position);
        let pos = (player.open_storage).filter(|&pos| self.rules.reaches(eye, pos))?;
        Some((pos, self.contents(pos)?))
    }

    fn move_items(&mut self, index: usize, items: MoveItems) {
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
    fn close_storages(&mut self) {
        for index in 0..self.players.len() {
            let player = &self.players[index];
            if player.open_storage.is_some() && self.usable_storage(player).is_none() {
                self.players[index].lose_storage();
            }
        }
    }

    /// Changes a block that is loaded, for everyone who has its column.
    fn change_block(&mut self, pos: BlockPos, block: u16) {
        let changed = self.world.set_block(pos, block);
        assert!(changed, "only loaded blocks are changed");
        let column = ColumnPos::of(pos.chunk());
        for player in &mut self.players {
            // Even if the next block there is of the same kind, it is a new one.
            player.digging.take_if(|digging| digging.block == pos);
            if player.open_storage == Some(pos) {
                player.lose_storage();
            }
            // Those who get the column later get it with the change.
            if player.columns.contains(&column) {
                player.changed.insert(pos, block);
            }
        }
    }

    /// Tells a player what changed, if the queue has room for that and the positions after it.
    /// Otherwise everything waits: with constant changes, a slow connection would never have room
    /// for the positions.
    fn send_changes(&mut self, index: usize) {
        let outbound = &self.players[index].outbound;
        let half = outbound.max_capacity() / 2;
        // Many changed blocks can need more than the whole queue.
        let mut room = (self.players[index].messages_waiting() + 1).min(half);
        if !self.steps.is_multiple_of(STEPS_PER_POSITIONS) {
            // Leaves the positions of the next step their room.
            room += half;
        }
        if outbound.capacity() < room {
            return;
        }
        self.players[index].send_changed_blocks();
        self.players[index].send_move_answer();
        if self.players[index].needs_inventory {
            let inventory = self.inventory_message(&self.players[index].inventory);
            let message = encode(server_message::Message::Inventory(inventory));
            let player = &mut self.players[index];
            player.needs_inventory = player.outbound.try_send(message).is_err();
        }
        // First, because the player can have opened it again.
        self.players[index].send_lost_storage();
        let player = &self.players[index];
        if player.needs_storage
            && let Some(pos) = player.open_storage
        {
            let contents = self.contents(pos).expect("an open storage is there");
            let message = encode(server_message::Message::StorageContents(StorageContents {
                position: Some(position(pos)),
                contents: Some(self.inventory_message(&contents)),
            }));
            let player = &mut self.players[index];
            player.needs_storage = player.outbound.try_send(message).is_err();
        }
    }

    fn inventory_message(&self, inventory: &Inventory) -> game_proto::Inventory {
        let number = |id| self.numbers.number(id).expect("every item has a number");
        game_proto::Inventory {
            items: (inventory.counts())
                .map(|(id, count)| (number(id).into(), count))
                .collect(),
        }
    }

    /// Hands over what changed in the last second, unless the last write is still going on.
    /// Never waits for the disk.
    fn save(&mut self) {
        let Some(saver) = &mut self.saver else {
            return;
        };
        if let Some(written) = saver.finished() {
            self.world.unsaved.finish_writing(written);
            self.unsaved_players.finish_writing(written);
            self.unsaved_storages.finish_writing(written);
        }
        if saver.is_writing() || self.steps < self.next_save {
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
        Changes {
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
        }
    }

    fn remember(&mut self, name: String, state: PlayerState) {
        if self.known.get(&name) != Some(&state) {
            self.known.insert(name.clone(), state);
            self.unsaved_players.add(name);
        }
    }

    /// Saves the game and closes its file.
    fn stop(mut self) -> Result<(), saving::Error> {
        let Some(mut saver) = self.saver.take() else {
            return Ok(());
        };
        let written = saver.wait().is_ok();
        self.world.unsaved.finish_writing(written);
        self.unsaved_players.finish_writing(written);
        self.unsaved_storages.finish_writing(written);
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

    /// Welcomes new players and returns whether there were any.
    fn accept_joins(&mut self) -> bool {
        let mut any = false;
        while let Ok(join) = self.joins.try_recv() {
            let id = self.last_id + 1;
            let playing = (self.players.iter()).position(|player| player.name == join.name);
            let state = match playing {
                Some(index) => Some(self.players[index].state()),
                None => self.known.get(&join.name).cloned(),
            };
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
            if let Some(index) = playing {
                // Fails if that connection has just ended.
                let _ = self.players.remove(index).replace.send(());
            }
            self.players.push(Player::new(
                id,
                join.name,
                state,
                requests,
                join.outbound,
                replace,
                self.everything.clone(),
            ));
            any = true;
        }
        any
    }

    fn update_player_list(&mut self) {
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

    fn positions_for(&self, player: &Player) -> Frame {
        let center = player.column();
        let others = (self.players.iter())
            .filter(|other| other.id != player.id && other.column().is_within(VIEW_REACH, center))
            .map(|other| {
                let [x, y, z] = other.body.position.map(|value| value as f32);
                OtherPlayer {
                    id: other.id,
                    x,
                    y,
                    z,
                    yaw: other.look.yaw as f32,
                    pitch: other.look.pitch as f32,
                }
            })
            .collect();
        encode(server_message::Message::Positions(Positions {
            last_input: player.last_input,
            position: Some(vector(player.body.position)),
            velocity: Some(vector(player.body.velocity)),
            on_ground: player.body.on_ground,
            others,
            clock: player.needs_clock.then(|| self.clock.message()),
        }))
    }
}

struct Player {
    id: u32,
    name: String,
    body: movement::Player,
    /// The land here was not loaded yet, so it is not known whether the place is free.
    arriving: bool,
    /// An input that only looks where the player looks.
    look: movement::Input,
    /// What the player digs, builds and crafts with.
    inventory: Inventory,
    /// What the player really carries, while `inventory` is endless.
    set_aside: Option<Inventory>,
    /// What the last input dug, unless it is done.
    digging: Option<Digging>,
    /// From the player's network task.
    requests: mpsc::Receiver<PlayerRequest>,
    /// Inputs that have not run yet, oldest first.
    waiting: VecDeque<Input>,
    /// A move that the player asked for after all waiting inputs.
    move_to: Option<MoveTo>,
    /// How many inputs may run now. It grows by one each step, so that nobody moves faster
    /// than real time.
    allowance: u32,
    /// Number of the last input that ran or was skipped.
    last_input: u64,
    outbound: mpsc::Sender<Frame>,
    /// How much land the connection can take.
    pace: Pace,
    /// Tells the network task that someone else has joined with this name.
    replace: oneshot::Sender<()>,
    needs_player_list: bool,
    /// The next positions tell the time.
    needs_clock: bool,
    /// The columns the player has.
    columns: HashSet<ColumnPos>,
    /// Blocks in those columns that changed since they were sent.
    changed: BTreeMap<BlockPos, u16>,
    /// The player does not know the newest inventory.
    needs_inventory: bool,
    /// The player gets its contents after each change.
    open_storage: Option<BlockPos>,
    /// The player does not know the newest contents of the open storage.
    needs_storage: bool,
    /// The storage that was closed for the player, who was not told yet.
    lost_storage: Option<BlockPos>,
    /// What the player was not told yet about the last move. If moves follow each other faster
    /// than answers can be sent, only the newest gets one.
    move_answer: Option<MoveAnswer>,
}

struct Digging {
    block: BlockPos,
    /// How many inputs in a row have dug this block.
    steps: u32,
}

impl Player {
    fn new(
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
            move_to: None,
            allowance: 0,
            last_input: 0,
            outbound,
            pace: Pace::new(),
            replace,
            needs_player_list: true,
            // The welcome has it.
            needs_clock: false,
            columns: HashSet::new(),
            changed: BTreeMap::new(),
            needs_inventory: false,
            open_storage: None,
            needs_storage: false,
            lost_storage: None,
            move_answer: None,
        }
    }

    /// Tells the player soon. An endless inventory never changes.
    fn inventory_changed(&mut self) {
        self.needs_inventory = !self.inventory.is_endless();
    }

    fn column(&self) -> ColumnPos {
        ColumnPos::at(self.body.position)
    }

    fn state(&self) -> PlayerState {
        PlayerState {
            position: self.body.position,
            yaw: self.look.yaw,
            pitch: self.look.pitch,
            inventory: self.set_aside.as_ref().unwrap_or(&self.inventory).clone(),
        }
    }

    /// Puts the player somewhere else, standing still. The inputs from before no longer count.
    fn move_to_place(&mut self, position: [f64; 3]) {
        self.body = movement::Player {
            position,
            velocity: [0.0; 3],
            on_ground: false,
        };
        self.digging = None;
        if let Some(last) = self.waiting.back() {
            self.last_input = last.number;
        }
        self.waiting.clear();
        // The player sends nothing until the answer arrives. With steps left over from before,
        // the server would let them fall in that time, and their prediction would be wrong.
        self.allowance = 0;
    }

    /// Takes in new requests, up to the next move. Returns false if the player left.
    fn receive(&mut self, may_move: bool, step: u64) -> bool {
        // Limited, because a player could send faster than this loop reads.
        for _ in 0..REQUEST_QUEUE {
            match self.requests.try_recv() {
                Ok(PlayerRequest::Input(input)) => self.waiting.push_back(input),
                Ok(PlayerRequest::MoveTo(to)) if may_move => {
                    self.move_to = Some(to);
                    // What follows is for the new place.
                    break;
                }
                // On a shared server, nobody can.
                Ok(PlayerRequest::MoveTo(_)) => {}
                Ok(PlayerRequest::Pong(content)) => self.pace.pong(&content, step),
                Err(mpsc::error::TryRecvError::Empty) => break,
                Err(mpsc::error::TryRecvError::Disconnected) => return false,
            }
        }
        true
    }

    /// Takes the next input that may run now, and looks where it looks.
    fn next_input(&mut self) -> Option<(movement::Input, Option<Action>)> {
        if self.allowance == 0 {
            return None;
        }
        let input = self.waiting.pop_front()?;
        self.allowance -= 1;
        self.last_input = input.number;
        let action = input.action;
        let input = movement::Input {
            right: input.right,
            forward: input.forward,
            jump: input.jump,
            yaw: input.yaw,
            pitch: input.pitch,
        }
        .limited();
        self.look = look(input.yaw, input.pitch);
        Some((input, action))
    }

    /// Skips the oldest inputs if too many are waiting.
    fn skip_inputs(&mut self) {
        while self.waiting.len() > MAX_WAITING_INPUTS {
            if let Some(skipped) = self.waiting.pop_front() {
                self.last_input = skipped.number;
            }
        }
    }

    /// Whether something changed that the player was not told yet.
    fn lacks_changes(&self) -> bool {
        self.messages_waiting() > 0
    }

    /// How many messages it takes to tell the player everything that changed.
    fn messages_waiting(&self) -> usize {
        self.changed.len().div_ceil(MAX_CHANGED_BLOCKS)
            + usize::from(self.needs_inventory)
            + usize::from(self.needs_storage && self.open_storage.is_some())
            + usize::from(self.lost_storage.is_some())
            + usize::from(self.move_answer.is_some())
    }

    /// Sends the blocks that changed, as far as the queue has room.
    fn send_changed_blocks(&mut self) {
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
    fn lose_storage(&mut self) {
        self.lost_storage = self.open_storage.take();
    }

    fn send_lost_storage(&mut self) {
        if let Some(pos) = self.lost_storage {
            let message = server_message::Message::StorageClosed(StorageClosed {
                position: Some(position(pos)),
            });
            if self.outbound.try_send(encode(message)).is_ok() {
                self.lost_storage = None;
            }
        }
    }

    fn send_move_answer(&mut self) {
        if let Some(answer) = self.move_answer {
            let message = encode(server_message::Message::MoveAnswer(answer));
            if self.outbound.try_send(message).is_ok() {
                self.move_answer = None;
            }
        }
    }

    fn send_player_list(&mut self, list: &Frame) {
        if self.needs_player_list && self.outbound.try_send(list.clone()).is_ok() {
            self.needs_player_list = false;
        }
    }

    /// Tells the player to forget columns that are now far away.
    fn drop_columns(&mut self) {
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
    fn send_columns(&mut self, view: &[(i32, i32)], world: &mut World) {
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
                self.pace.land_sent(size);
            }
        }
    }

    /// Asks when the land sent so far has arrived. If the queue is full, the next step does.
    fn send_ping(&mut self, step: u64) {
        if let Some(content) = self.pace.next_ping()
            && self.outbound.try_send(Frame::Ping(content)).is_ok()
        {
            self.pace.ping_sent(step);
        }
    }
}

/// Whether it is known what is around a player at `position`, which can be up to four columns: the
/// blocks they are in and those next to them, and all that have a say in the shape of slopes there.
fn has_land(settings: &movement::Settings, world: &World, position: [f64; 3]) -> bool {
    let [x, y, z] = position;
    let side = settings.width() / 2.0 + 1.0 + f64::from(slope::REACH);
    [(-side, -side), (-side, side), (side, -side), (side, side)]
        .map(|(right, back)| ColumnPos::at([x + right, y, z + back]))
        .into_iter()
        .all(|column| world.is_settled(column) || !column.is_in_world())
}

/// From a player's own column to those in view, closest first.
fn columns_in_view() -> Vec<(i32, i32)> {
    let center = ColumnPos { x: 0, z: 0 };
    let mut view: Vec<_> = (-VIEW_REACH..=VIEW_REACH)
        .flat_map(|x| (-VIEW_REACH..=VIEW_REACH).map(move |z| (x, z)))
        .filter(|&(x, z)| ColumnPos { x, z }.is_within(VIEW_REACH, center))
        .collect();
    view.sort_by_key(|(x, z)| x * x + z * z);
    view
}

/// An input that only looks somewhere.
fn look(yaw: f64, pitch: f64) -> movement::Input {
    movement::Input {
        yaw,
        pitch,
        ..movement::Input::default()
    }
}

fn position(pos: BlockPos) -> BlockPosition {
    BlockPosition {
        x: pos.x() as i32,
        y: pos.y() as i32,
        z: pos.z() as i32,
    }
}

/// `None` if it is outside the world.
fn block_pos(BlockPosition { x, y, z }: BlockPosition) -> Option<BlockPos> {
    BlockPos::new(x, y, z)
}

fn vector([x, y, z]: [f64; 3]) -> Vector {
    Vector { x, y, z }
}

#[cfg(test)]
mod tests {
    use game_core::block::{BlockState, Facing};
    use game_core::chunk::Chunk;
    use game_core::{CHUNK_SIZE, WORLD_HEIGHT};
    use game_proto::server_message::Message;
    use game_proto::{ChunkColumn, CloseStorage, ServerMessage};
    use prost::Message as _;
    use rusqlite::Connection;
    use std::path::Path;
    use std::sync::mpsc::Sender;
    use tempfile::TempDir;

    use super::*;
    use crate::stock::Stock;
    use crate::{OUTBOUND_QUEUE, WorldFile};

    const NORTH_EAST: Input = Input {
        number: 0,
        right: 1.0,
        forward: 1.0,
        // Climbs the hills on the way.
        jump: true,
        yaw: 0.0,
        pitch: 0.0,
        action: None,
    };

    struct Game {
        simulation: Simulation,
        joins: Sender<Join>,
    }

    /// A player's side of the queues.
    struct Client {
        id: u32,
        spawn: [f64; 3],
        messages: mpsc::Receiver<Frame>,
        requests: mpsc::Sender<PlayerRequest>,
        replaced: oneshot::Receiver<()>,
        last_number: u64,
        /// What the server sent so far.
        names: Vec<String>,
        positions: Positions,
        columns: Vec<(i32, i32)>,
        dropped: Vec<(i32, i32)>,
        /// The columns as they came, and all blocks in them that changed later.
        land: HashMap<(i32, i32), ChunkColumn>,
        changed: HashMap<BlockPos, u16>,
        /// By item number.
        inventory: HashMap<u32, u32>,
        /// The storage that is open, and what is in it.
        storage: Option<(BlockPos, HashMap<u32, u32>)>,
        /// How often the server closed one.
        lost_storages: u32,
        move_answers: Vec<MoveAnswer>,
    }

    impl Game {
        fn start() -> Self {
            Self::with(Config::default())
        }

        fn solo() -> Self {
            Self::with(Config {
                solo: true,
                ..Config::default()
            })
        }

        /// Starts a game with the world at `path`.
        fn open(path: &Path) -> Self {
            Self::with(Config {
                world: Some(WorldFile::open(path, None).unwrap()),
                ..Config::default()
            })
        }

        fn with(config: Config) -> Self {
            let (joins, new_players) = std::sync::mpsc::channel();
            let simulation = Simulation::new(config, new_players);
            Self { simulation, joins }
        }

        /// Runs steps until something is true.
        fn wait_until(&mut self, what: &str, mut done: impl FnMut(&mut Simulation) -> bool) {
            let deadline = Instant::now() + Duration::from_secs(20);
            while !done(&mut self.simulation) {
                assert!(Instant::now() < deadline, "waited too long for {what}");
                self.simulation.step();
                thread::sleep(Duration::from_millis(1));
            }
        }

        fn wait_until_saved(&mut self) {
            self.wait_until("the save", |simulation| {
                simulation.world.unsaved.iter().next().is_none()
                    && simulation.unsaved_players.iter().next().is_none()
                    && simulation.unsaved_storages.iter().next().is_none()
            });
        }

        /// Ends like a killed server: what was not handed over to be written is lost.
        fn kill(self) {
            let Simulation { saver, world, .. } = self.simulation;
            world.close();
            // Releases the file.
            if let Some(mut saver) = saver {
                let _ = saver.wait();
                saver.close();
            }
        }

        /// Joins, waits for the land, and leaves again.
        fn visit(&mut self, name: &str) {
            let mut client = self.join(name);
            self.load(&mut client);
        }

        fn join(&mut self, name: &str) -> Client {
            let (outbound, mut messages) = mpsc::channel(OUTBOUND_QUEUE);
            let (accepted, mut accept) = oneshot::channel();
            let join = Join {
                name: name.to_owned(),
                outbound,
                accepted,
            };
            self.joins.send(join).unwrap();
            self.simulation.step();
            let welcome = ServerMessage::decode(messages.try_recv().unwrap().into_data()).unwrap();
            let Some(Message::Welcome(welcome)) = welcome.message else {
                panic!("expected the welcome first, got {welcome:?}");
            };
            let Accepted { requests, replaced } = accept.try_recv().unwrap();
            let Vector { x, y, z } = welcome.spawn.unwrap();
            let inventory = welcome.inventory.unwrap().items;
            Client {
                id: welcome.player_id,
                spawn: [x, y, z],
                messages,
                requests,
                replaced,
                last_number: 0,
                names: Vec::new(),
                positions: Positions::default(),
                columns: Vec::new(),
                dropped: Vec::new(),
                land: HashMap::new(),
                changed: HashMap::new(),
                inventory,
                storage: None,
                lost_storages: 0,
                move_answers: Vec::new(),
            }
        }

        fn player(&mut self, client: &Client) -> &mut Player {
            let mut players = self.simulation.players.iter_mut();
            players.find(|player| player.id == client.id).unwrap()
        }

        /// Runs steps until the client has all columns in view.
        fn load(&mut self, client: &mut Client) {
            let deadline = Instant::now() + Duration::from_secs(20);
            loop {
                self.simulation.step();
                client.read();
                let center = self.player(client).column();
                if (in_view(center).iter()).all(|column| client.columns.contains(column)) {
                    return;
                }
                assert!(Instant::now() < deadline, "the land never arrived");
                // Lets the generator threads work.
                thread::sleep(Duration::from_millis(1));
            }
        }
    }

    impl Client {
        fn send(&mut self, input: Input) {
            self.last_number += 1;
            let number = self.last_number;
            let input = Input { number, ..input };
            (self.requests.try_send(PlayerRequest::Input(input))).unwrap();
        }

        fn ask_to_move(&mut self, id: u64, position: Option<Vector>) {
            let request = PlayerRequest::MoveTo(MoveTo { id, position });
            self.requests.try_send(request).unwrap();
        }

        fn read(&mut self) {
            while self.read_one() {}
        }

        /// Reads the next message, if there is one.
        fn read_one(&mut self) -> bool {
            if let Ok(frame) = self.messages.try_recv() {
                if let Frame::Ping(content) = frame {
                    // Fails if the player was replaced.
                    let _ = self.requests.try_send(PlayerRequest::Pong(content));
                    return true;
                }
                match ServerMessage::decode(frame.into_data())
                    .unwrap()
                    .message
                    .unwrap()
                {
                    Message::PlayerList(list) => {
                        self.names = list.players.into_iter().map(|player| player.name).collect();
                    }
                    Message::Positions(positions) => self.positions = positions,
                    Message::ChunkColumn(column) => {
                        assert!(!self.columns.contains(&(column.x, column.z)));
                        self.columns.push((column.x, column.z));
                        self.land.insert((column.x, column.z), column);
                    }
                    Message::DropColumns(dropped) => {
                        for ColumnPosition { x, z } in dropped.columns {
                            let had = self.columns.len();
                            self.columns.retain(|column| *column != (x, z));
                            assert_eq!(self.columns.len(), had - 1);
                            self.dropped.push((x, z));
                            self.land.remove(&(x, z));
                            self.changed.retain(|pos, _| column_of(*pos) != (x, z));
                        }
                    }
                    Message::ChangedBlocks(changed) => {
                        assert!((1..=MAX_CHANGED_BLOCKS).contains(&changed.blocks.len()));
                        for ChangedBlock { position, block } in changed.blocks {
                            let pos = block_pos(position.unwrap()).unwrap();
                            assert!(self.columns.contains(&column_of(pos)));
                            self.changed.insert(pos, block as u16);
                        }
                    }
                    Message::Inventory(inventory) => self.inventory = inventory.items,
                    Message::MoveAnswer(answer) => self.move_answers.push(answer),
                    Message::StorageContents(StorageContents { position, contents }) => {
                        let pos = block_pos(position.unwrap()).unwrap();
                        self.storage = Some((pos, contents.unwrap().items));
                    }
                    Message::StorageClosed(StorageClosed { position }) => {
                        let pos = block_pos(position.unwrap());
                        self.storage.take_if(|(open, _)| Some(*open) == pos);
                        self.lost_storages += 1;
                    }
                    other => panic!("unexpected {other:?}"),
                }
                return true;
            }
            false
        }

        fn sees(&self, other: &Self) -> bool {
            self.positions.others.iter().any(|seen| seen.id == other.id)
        }
    }

    fn column_of(pos: BlockPos) -> (i32, i32) {
        let ColumnPos { x, z } = ColumnPos::of(pos.chunk());
        (x, z)
    }

    /// The columns to send to a player, which are all inside the world in these tests.
    fn in_view(center: ColumnPos) -> Vec<(i32, i32)> {
        (columns_in_view().iter())
            .map(|(x, z)| (center.x + x, center.z + z))
            .collect()
    }

    fn distance(column: (i32, i32), center: ColumnPos) -> i32 {
        (column.0 - center.x).pow(2) + (column.1 - center.z).pow(2)
    }

    #[test]
    fn the_view_covers_what_a_client_needs_to_draw_eight_chunks() {
        // The player stands anywhere in column 0, 0. Everything closer than 8 chunks is drawn.
        for player in [(0.0, 0.0), (0.5, 0.5), (0.99, 0.0), (0.99, 0.99)] {
            for (x, z) in (-12..=12).flat_map(|x| (-12..=12).map(move |z| (x, z))) {
                let gap = |player: f64, column: i32| {
                    let start = f64::from(column);
                    (start - player).max(player - start - 1.0).max(0.0)
                };
                if gap(player.0, x).hypot(gap(player.1, z)) >= 8.0 {
                    continue;
                }
                for neighbor in (-1..=1).flat_map(|a| (-1..=1).map(move |b| (x + a, z + b))) {
                    assert!(columns_in_view().contains(&neighbor), "{neighbor:?}");
                }
            }
        }
    }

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
    fn extra_inputs_do_not_move_a_player_faster() {
        let mut game = Game::start();
        let mut honest = game.join("honest");
        let mut cheater = game.join("cheater");
        game.load(&mut honest);
        game.load(&mut cheater);
        // Both have waited, so start from the same allowance.
        for client in [&honest, &cheater] {
            game.player(client).allowance = 0;
        }

        let steps = 40;
        for _ in 0..steps {
            honest.send(NORTH_EAST);
            for _ in 0..5 {
                cheater.send(NORTH_EAST);
            }
            game.simulation.step();
        }

        let walked = game.player(&honest).body;
        assert_ne!(walked, game.simulation.spawn);
        assert_eq!(game.player(&cheater).body, walked);
        assert_eq!(game.player(&honest).last_input, steps);
        // Skipped inputs count as handled.
        let waiting = MAX_WAITING_INPUTS as u64;
        assert_eq!(game.player(&cheater).last_input, 5 * steps - waiting);
    }

    #[test]
    fn a_short_pause_is_caught_up_exactly() {
        let mut game = Game::start();
        let mut steady = game.join("steady");
        let mut paused = game.join("paused");
        game.load(&mut steady);
        game.load(&mut paused);
        for client in [&steady, &paused] {
            game.player(client).allowance = 0;
        }

        for step in 1..=20 {
            steady.send(NORTH_EAST);
            // Ten inputs arrive late, together with the next one.
            if step == 11 {
                (0..11).for_each(|_| paused.send(NORTH_EAST));
            } else if step > 11 {
                paused.send(NORTH_EAST);
            }
            game.simulation.step();
        }
        // The allowance covers ten, so one input is still waiting.
        game.simulation.step();

        let walked = game.player(&steady).body;
        assert_ne!(walked, game.simulation.spawn);
        assert_eq!(game.player(&paused).body, walked);
        assert_eq!(game.player(&paused).last_input, 20);
    }

    #[test]
    fn a_player_without_inputs_falls() {
        let mut game = Game::start();
        let mut client = game.join("idle");
        game.load(&mut client);
        let ground = game.player(&client).body.position;
        let body = &mut game.player(&client).body;
        body.position[1] += 3.0;
        body.on_ground = false;

        (0..40).for_each(|_| game.simulation.step());

        assert_eq!(game.player(&client).body.position, ground);
    }

    #[test]
    fn only_players_in_view_are_sent() {
        let mut game = Game::start();
        let mut one = game.join("one");
        let mut two = game.join("two");
        let mut update = |game: &mut Game| {
            (0..STEPS_PER_POSITIONS).for_each(|_| game.simulation.step());
            one.read();
            two.read();
            (one.sees(&two), two.sees(&one), one.sees(&one))
        };
        let blocks = f64::from(game_core::CHUNK_SIZE);

        assert_eq!(update(&mut game), (true, true, false));
        game.simulation.players[1].body.position[0] += f64::from(VIEW_REACH) * blocks;
        assert_eq!(update(&mut game), (true, true, false));
        game.simulation.players[1].body.position[0] += blocks;
        assert_eq!(update(&mut game), (false, false, false));
    }

    #[test]
    fn a_full_queue_delays_nobody_else_and_loses_nothing() {
        let mut game = Game::start();
        let mut slow = game.join("slow");
        let mut other = game.join("other");

        // The slow player reads nothing, while the other one gets everything.
        game.load(&mut other);
        assert_eq!(slow.messages.len(), OUTBOUND_QUEUE);
        other.send(NORTH_EAST);
        (0..STEPS_PER_POSITIONS).for_each(|_| game.simulation.step());
        other.read();
        assert_eq!(other.positions.last_input, 1);

        let third = game.join("third");
        drop(third);
        game.simulation.step();
        game.load(&mut slow);
        assert_eq!(slow.names, ["slow", "other"]);
        let start = game.player(&slow).column();
        assert!((slow.columns).is_sorted_by_key(|column| distance(*column, start)));
    }

    #[test]
    fn the_time_is_sent_again_even_when_positions_were_skipped() {
        let mut game = Game::start();
        let mut client = game.join("Ann");
        let clocks = |client: &mut Client| {
            let mut clocks = 0;
            while let Ok(bytes) = client.messages.try_recv() {
                if let Some(Message::Positions(positions)) =
                    ServerMessage::decode(bytes.into_data()).unwrap().message
                {
                    clocks += u32::from(positions.clock.is_some());
                }
            }
            clocks
        };
        let mut count = 0;
        for _ in 0..5 * STEPS_PER_CLOCK {
            game.simulation.step();
            count += clocks(&mut client);
        }
        assert_eq!(count, 5);

        // The queue is full when the next one is due.
        for _ in 0..STEPS_PER_CLOCK {
            game.simulation.step();
        }
        clocks(&mut client);
        (0..STEPS_PER_POSITIONS).for_each(|_| game.simulation.step());
        assert_eq!(clocks(&mut client), 1);
    }

    /// A block of the ground at the spawn, in the player's own column.
    fn ground(game: &Game) -> BlockPos {
        let [x, y, z] = game.simulation.spawn.position.map(|value| value as i32);
        BlockPos::new(x, y - 1, z).unwrap()
    }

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

    fn is_unloaded(simulation: &Simulation, pos: BlockPos) -> bool {
        simulation.world.block(pos).is_none()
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

    /// The next column arrives later than their own, and a roof goes on in it.
    #[test]
    fn a_player_who_joins_on_a_roof_stays_there_until_all_of_it_is_loaded() {
        let folder = TempDir::new().unwrap();
        let mut game = Game::open(&folder.path().join("world.db"));
        let mut client = game.join("Ann");
        game.load(&mut client);
        let own = game.player(&client).column();
        let next = ColumnPos {
            x: own.x + 1,
            ..own
        };
        let edge = next.x * CHUNK_SIZE as i32 - 1;
        let z = own.z * CHUNK_SIZE as i32 + 16;
        let numbers = game.simulation.numbers.clone();
        let [tile, stone] = ["roof_tile", "stone"].map(|name| numbers.number(name).unwrap());
        let place = [f64::from(edge) - 0.2, 110.1, f64::from(z) + 0.5];
        // Without a ceiling, a player could jump up, and with one end on top of it.
        for ceiling in [AIR, stone] {
            let roof = (0..3).map(|step| (edge + step, 110 + step, tile));
            for (x, y, block) in roof.chain([(edge - 1, 112, ceiling), (edge, 112, ceiling)]) {
                for z in z - 2..=z + 2 {
                    let pos = BlockPos::new(x, y, z).unwrap();
                    assert!(game.simulation.world.set_block(pos, block));
                }
            }
            game.wait_until_saved();

            game.simulation.world.retain(|column| column != next);
            assert!(!game.simulation.world.is_settled(next));
            let player = game.player(&client);
            player.body.position = place;
            player.arriving = true;
            player.allowance = MAX_ALLOWANCE;
            player.columns.remove(&next);
            game.wait_until("the player to stand", |simulation| {
                let player = &simulation.players[0];
                let away = [0, 1, 2].map(|axis| player.body.position[axis] - place[axis]);
                assert!(away.iter().all(|away| away.abs() < 1e-6), "{away:?}");
                !player.arriving
            });
            for _ in 0..5 {
                game.simulation.step();
                assert!((game.player(&client).body.position[1] - place[1]).abs() < 1e-6);
            }
            client.columns.clear();
            client.read();
        }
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
    }

    /// Straight down.
    const DOWN: Input = Input {
        pitch: -2.0,
        right: 0.0,
        forward: 0.0,
        jump: false,
        ..NORTH_EAST
    };

    fn dig(pos: BlockPos) -> Option<Action> {
        Some(Action::Dig(position(pos)))
    }

    fn place(item: u16, pos: BlockPos) -> Option<Action> {
        let position = Some(position(pos));
        let item = item.into();
        Some(Action::Place(Place { item, position }))
    }

    fn open(pos: BlockPos) -> Option<Action> {
        Some(Action::OpenStorage(position(pos)))
    }

    fn turn(pos: BlockPos, open: bool) -> Option<Action> {
        let position = Some(position(pos));
        Some(Action::TurnDoor(TurnDoor { position, open }))
    }

    fn put(pos: BlockPos, item: u16, count: u32) -> Option<Action> {
        Some(Action::MoveItems(MoveItems {
            storage: Some(position(pos)),
            item: item.into(),
            count,
            put_in: true,
        }))
    }

    fn take(pos: BlockPos, item: u16, count: u32) -> Option<Action> {
        let Some(Action::MoveItems(items)) = put(pos, item, count) else {
            unreachable!("that is what it makes");
        };
        let put_in = false;
        Some(Action::MoveItems(MoveItems { put_in, ..items }))
    }

    fn owned<const N: usize>(items: [(&str, u32); N]) -> Vec<(String, u32)> {
        items.map(|(id, count)| (id.to_owned(), count)).into()
    }

    fn beside(pos: BlockPos, x: i32, y: i32, z: i32) -> BlockPos {
        let [px, py, pz] = [pos.x(), pos.y(), pos.z()].map(|value| value as i32);
        BlockPos::new(px + x, py + y, pz + z).unwrap()
    }

    impl Game {
        fn block(&self, pos: BlockPos) -> u16 {
            self.simulation.world.block(pos).unwrap()
        }

        fn number(&self, id: &str) -> u16 {
            self.simulation.numbers.number(id).unwrap()
        }

        /// Crafts the first recipe for an item.
        fn craft(&self, output: &str, times: u32) -> Option<Action> {
            let mut recipes = self.simulation.catalog.recipes().iter();
            let recipe = recipes.position(|recipe| recipe.output.item == output);
            let recipe = recipe.unwrap() as u32;
            Some(Action::Craft(Craft { recipe, times }))
        }

        /// Runs one input and returns whether it changed the block.
        fn act(&mut self, client: &mut Client, input: Input, pos: BlockPos) -> bool {
            let before = self.block(pos);
            client.send(input);
            self.simulation.step();
            client.read();
            self.block(pos) != before
        }

        /// Digs down at a block until it is gone, and returns how many inputs that took.
        fn dig_down(&mut self, client: &mut Client, pos: BlockPos) -> u32 {
            let input = Input {
                action: dig(pos),
                ..DOWN
            };
            1 + (0..100)
                .take_while(|_| !self.act(client, input, pos))
                .count() as u32
        }

        fn give(&mut self, client: &Client, items: &[(&str, u32)]) {
            let limit = building().carry_limit();
            let items = items.iter().map(|&(id, count)| (id.to_owned(), count));
            let player = self.player(client);
            player.inventory = Inventory::with_items(limit, items).unwrap();
            player.needs_inventory = true;
        }

        fn carried(&mut self, client: &Client) -> Vec<(String, u32)> {
            let inventory = &self.player(client).inventory;
            let counts = inventory.counts();
            counts.map(|(id, count)| (id.to_owned(), count)).collect()
        }

        /// Puts an empty storage into the ground below the spawn.
        fn add_storage(&mut self) -> BlockPos {
            let pos = ground(self);
            let block = self.number("storage");
            self.simulation.change_block(pos, block);
            pos
        }

        /// Does something while looking down, and reads what the server says.
        fn run(&mut self, client: &mut Client, action: Option<Action>) {
            // Makes room for the answer.
            client.read();
            client.send(Input { action, ..DOWN });
            self.simulation.step();
            client.read();
        }

        fn stored(&self, pos: BlockPos) -> Vec<(String, u32)> {
            let contents = self.simulation.storages.get(&pos);
            let counts = contents.iter().flat_map(|contents| contents.counts());
            counts.map(|(id, count)| (id.to_owned(), count)).collect()
        }

        /// By ID, as in `carried`.
        fn named(&self, items: &HashMap<u32, u32>) -> Vec<(String, u32)> {
            let id = |number: u32| self.simulation.numbers.id(number as u16).unwrap();
            let named = items
                .iter()
                .map(|(&number, &count)| (id(number).to_owned(), count));
            named.collect::<BTreeMap<_, _>>().into_iter().collect()
        }

        /// Checks that a client knows the land and its items once it has read everything.
        fn assert_knows_everything(&mut self, client: &mut Client) {
            // What did not fit in the queue comes after what did.
            client.read();
            self.simulation.step();
            client.read();
            assert_eq!(self.named(&client.inventory), self.carried(client));
            // Without one, the client can still show the one it closed itself.
            if let Some(pos) = self.player(client).open_storage {
                let (known, contents) = client.storage.as_ref().unwrap();
                assert_eq!(*known, pos);
                assert_eq!(self.named(contents), self.stored(pos));
            }
            assert_eq!(client.land.len(), client.columns.len());
            for (&(x, z), column) in &client.land {
                let mut chunks: Vec<_> = (column.chunks.iter())
                    .map(|chunk| Chunk::decode(chunk).unwrap())
                    .collect();
                for (pos, &block) in &client.changed {
                    if column_of(*pos) == (x, z) {
                        chunks[pos.chunk().y() as usize].set(pos.local(), block);
                    }
                }
                let now = self.simulation.world.message(ColumnPos { x, z }).unwrap();
                let Some(Message::ChunkColumn(now)) =
                    ServerMessage::decode(now.into_data()).unwrap().message
                else {
                    panic!("expected a column");
                };
                for (chunk, now) in chunks.iter().zip(&now.chunks) {
                    assert!(*chunk == Chunk::decode(now).unwrap(), "{x} {z}");
                }
            }
        }

        /// Everything around the spawn, in storage blocks and in the hands of players.
        fn stock(&mut self) -> Stock {
            let mut stock = Stock::default();
            let center = ColumnPos::at(self.simulation.spawn.position);
            let around = (-2..=2).flat_map(|x| (-2..=2).map(move |z| (center.x + x, center.z + z)));
            for (x, z) in around {
                let mut message = None;
                self.wait_until("the land", |simulation| {
                    message = simulation.world.message(ColumnPos { x, z });
                    message.is_some()
                });
                let message = ServerMessage::decode(message.unwrap().into_data())
                    .unwrap()
                    .message;
                let Some(Message::ChunkColumn(column)) = message else {
                    panic!("expected a column");
                };
                for chunk in &column.chunks {
                    let Simulation {
                        catalog, numbers, ..
                    } = &self.simulation;
                    stock.add_blocks(catalog, numbers, &Chunk::decode(chunk).unwrap());
                }
            }
            for contents in self.simulation.storages.values() {
                assert!(contents.total() > 0);
                stock.add_carried(contents.counts());
            }
            for player in &self.simulation.players {
                stock.add_carried(player.inventory.counts());
            }
            for (name, state) in &self.simulation.known {
                if !(self.simulation.players.iter()).any(|player| player.name == *name) {
                    stock.add_carried(state.inventory.counts());
                }
            }
            stock
        }
    }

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
        // As after the limit was lowered.
        for count in [1000, 5000] {
            game.give(&client, &[("wood", count)]);
            for _ in 0..25 {
                assert!(!game.act(&mut client, digs, ground));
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
            // Not the place that the player looks at, and where something is.
            (level, place(dirt, beside(in_front, 0, 1, 0))),
            (level, place(dirt, wall)),
        ];
        for (index, (look, action)) in tries.into_iter().enumerate() {
            for _ in 0..30 {
                client.send(Input { action, ..look });
                game.simulation.step();
            }
            assert!(land(&game) == land_before, "{index}");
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
            assert_eq!(parts(game, door), [expected; 3], "{action:?}");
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
            parts(game, door)
        };
        assert_eq!(close(&mut game, true), [true; 3]);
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
            assert_eq!(close(&mut game, false), [true; 3], "{x} {y}");
        }
        // Right beside it is not in it.
        game.player(&ben).body.position = [feet[0] + 1.31, feet[1], feet[2] + 0.5];
        assert_eq!(close(&mut game, false), [false; 3]);
        // Nobody is moved, and opening works with someone there.
        game.player(&ben).body.position = [feet[0] + 0.5, feet[1], feet[2] + 0.5];
        assert_eq!(close(&mut game, true), [true; 3]);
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

    /// A place on the ground, 40 blocks to the east of the spawn, and the block below.
    fn elsewhere(game: &Game) -> ([f64; 3], BlockPos) {
        let ground = beside(ground(game), 40, 0, 0);
        let height = (1..WORLD_HEIGHT as i32)
            .rev()
            .find(|&y| {
                let pos = BlockPos::new(ground.x() as i32, y, ground.z() as i32).unwrap();
                (game.simulation.spaces).is_solid(game.simulation.world.block(pos))
            })
            .unwrap();
        let below = BlockPos::new(ground.x() as i32, height, ground.z() as i32).unwrap();
        let [x, y, z] = [below.x(), below.y(), below.z()].map(f64::from);
        ([x + 0.5, y + 1.0, z + 0.5], below)
    }

    fn moved_to(id: u64, position: [f64; 3]) -> MoveAnswer {
        MoveAnswer {
            id,
            result: Some(move_answer::Result::Position(vector(position))),
        }
    }

    #[test]
    fn a_solo_player_moves_at_once_and_stands_still_and_that_is_saved() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("world.db");
        let mut game = Game::with(Config {
            world: Some(WorldFile::open(&path, None).unwrap()),
            solo: true,
            ..Config::default()
        });
        let mut client = game.join("Ann");
        game.load(&mut client);
        let (there, below) = elsewhere(&game);
        let above = [there[0], there[1] + 20.0, there[2]];
        game.player(&client).body.velocity = [1.0, -30.0, 2.0];

        client.ask_to_move(7, Some(vector(above)));
        game.simulation.step();

        client.read();
        assert_eq!(client.move_answers, [moved_to(7, above)]);
        let body = game.player(&client).body;
        assert_eq!((body.position[0], body.position[2]), (above[0], above[2]));
        // One step of falling from a stand at most.
        assert!(body.velocity[1] > -3.0, "{body:?}");
        assert!(above[1] - body.position[1] < 0.2, "{body:?}");

        // Digging starts from nothing, also at a block that was half done.
        client.ask_to_move(8, Some(vector(there)));
        game.simulation.step();
        let digs = Input {
            action: dig(below),
            ..DOWN
        };
        assert!(!game.act(&mut client, digs, below));
        assert!(game.player(&client).digging.is_some());
        client.ask_to_move(9, Some(vector(there)));
        game.simulation.step();
        assert!(game.player(&client).digging.is_none());
        game.dig_down(&mut client, below);
        assert_eq!(game.block(below), AIR);
        client.read();
        assert_eq!(client.move_answers.len(), 3);

        let left = game.player(&client).state();
        assert_eq!(left.position[0], there[0]);
        game.simulation.stop().unwrap();
        let mut game = Game::open(&path);
        assert_eq!(game.join("Ann").spawn, left.position);
    }

    #[test]
    fn a_move_is_refused_with_the_reason_and_changes_nothing() {
        let mut game = Game::solo();
        let mut client = game.join("Ann");
        game.load(&mut client);
        let (there, _) = elsewhere(&game);
        let [x, y, z] = there;
        let before = game.player(&client).body;
        let blocks = f64::from(game_core::CHUNK_SIZE);
        let edge = f64::from(game_core::WORLD_SIZE);

        let mut tries = vec![
            (None, MoveRefusal::Outside),
            (Some([x, y - 1.0, z]), MoveRefusal::InBlock),
            (Some([x, y - 0.5, z]), MoveRefusal::InBlock),
            // Only the head would be in the block above.
            (Some([x, y - 2.0, z]), MoveRefusal::InBlock),
            (Some([x + 30.0 * blocks, 100.0, z]), MoveRefusal::NotLoaded),
            (Some([x, 600.0, z]), MoveRefusal::Outside),
            (Some([x, -1.0, z]), MoveRefusal::Outside),
            (Some([-5.0, 100.0, z]), MoveRefusal::Outside),
            (Some([x, 100.0, edge + 5.0]), MoveRefusal::Outside),
        ];
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e300, -1e300] {
            for axis in 0..3 {
                let mut place = there;
                place[axis] = bad;
                tries.push((Some(place), MoveRefusal::Outside));
            }
        }
        for (index, (place, refusal)) in tries.into_iter().enumerate() {
            let id = index as u64;
            client.ask_to_move(id, place.map(vector));
            game.simulation.step();
            client.read();
            let result = Some(move_answer::Result::Refusal(refusal.into()));
            let expected = MoveAnswer { id, result };
            assert_eq!(client.move_answers.pop(), Some(expected), "{place:?}");
            assert_eq!(game.player(&client).body.position, before.position);
        }

        // A refusal ends nothing that the player does.
        client.send(NORTH_EAST);
        client.ask_to_move(99, None);
        client.send(NORTH_EAST);
        for last_input in [1, 2] {
            game.simulation.step();
            assert_eq!(game.player(&client).last_input, last_input);
        }
        assert_ne!(game.player(&client).body.position, before.position);
    }

    #[test]
    fn a_shared_server_ignores_moves() {
        let mut game = Game::start();
        let mut client = game.join("Ann");
        game.load(&mut client);
        let (there, _) = elsewhere(&game);
        let before = game.player(&client).body.position;

        client.ask_to_move(1, Some(vector(there)));
        client.ask_to_move(2, None);
        for _ in 0..10 {
            game.simulation.step();
            client.read();
        }

        assert_eq!(game.player(&client).body.position, before);
        assert_eq!(client.move_answers, []);
        // The player goes on as if nothing had been asked.
        client.ask_to_move(3, Some(vector(there)));
        client.send(NORTH_EAST);
        game.simulation.step();
        assert_eq!(game.player(&client).last_input, 1);
        let walked = game.player(&client).body.position;
        assert_ne!(walked, before);
        assert!((walked[0] - before[0]).abs() < 1.0);
    }

    #[test]
    fn a_move_is_not_lost_among_skipped_inputs() {
        let mut game = Game::solo();
        let mut client = game.join("Ann");
        game.load(&mut client);
        let (there, _) = elsewhere(&game);
        let above = [there[0], there[1] + 20.0, there[2]];
        game.player(&client).allowance = 0;

        (0..20).for_each(|_| client.send(NORTH_EAST));
        client.ask_to_move(1, Some(vector(above)));
        game.simulation.step();
        client.read();

        assert_eq!(client.move_answers, [moved_to(1, above)]);
        // None of the inputs from before moves the player at the new place.
        let player = game.player(&client);
        assert_eq!((player.last_input, player.waiting.len()), (20, 0));
        let [x, _, z] = player.body.position;
        assert_eq!((x, z), (above[0], above[2]));

        // Those that come after a move wait for it, however many there are.
        client.ask_to_move(2, Some(vector(there)));
        (0..20).for_each(|_| client.send(NORTH_EAST));
        game.simulation.step();
        assert_eq!(game.player(&client).body.position, there);
        assert_eq!(game.player(&client).last_input, 20);
        game.simulation.step();
        client.read();
        assert_eq!(client.move_answers.len(), 2);
        assert!(game.player(&client).last_input > 20);
        assert_ne!(game.player(&client).body.position, there);
    }

    /// Moves a player with this allowance high into the air, and returns the state there.
    fn move_into_the_air(game: &mut Game, client: &mut Client, allowance: u32) -> movement::Player {
        let ([x, y, z], _) = elsewhere(game);
        let above = [x, y + 40.0, z];
        game.player(client).allowance = allowance;
        client.ask_to_move(1, Some(vector(above)));
        game.simulation.step();
        client.read();
        assert_eq!(client.move_answers.pop(), Some(moved_to(1, above)));
        movement::Player {
            position: above,
            velocity: [0.0; 3],
            on_ground: false,
        }
    }

    /// The state after some more inputs like `NORTH_EAST`, as the client predicts it.
    fn predict(game: &Game, body: movement::Player, inputs: u32) -> movement::Player {
        let input = movement::Input {
            right: NORTH_EAST.right,
            forward: NORTH_EAST.forward,
            jump: NORTH_EAST.jump,
            yaw: NORTH_EAST.yaw,
            pitch: NORTH_EAST.pitch,
        };
        let Simulation {
            movement,
            spaces,
            world,
            ..
        } = &game.simulation;
        (0..inputs).fold(body, |body, _| {
            movement::step(movement, body, input, |pos| {
                spaces.space(pos, |pos| world.block(pos))
            })
        })
    }

    #[test]
    fn a_player_moved_into_the_air_falls_only_after_a_while_without_inputs() {
        let mut game = Game::solo();
        let mut client = game.join("Ann");
        game.load(&mut client);
        for allowance in 0..=MAX_ALLOWANCE {
            let start = move_into_the_air(&mut game, &mut client, allowance);
            assert_eq!(game.player(&client).body, start, "{allowance}");
            // The answer and the first input are on the way for up to half a second.
            for _ in 1..MAX_ALLOWANCE {
                game.simulation.step();
                assert_eq!(game.player(&client).body, start, "{allowance}");
            }
            // Nobody stays up there by sending nothing.
            for steps in 1..=20 {
                game.simulation.step();
                let fallen = start.position[1] - game.player(&client).body.position[1];
                assert!(fallen > 0.02 * f64::from(steps), "{fallen} in {steps}");
            }
            // Makes room for the next answer.
            client.read();
        }
    }

    #[test]
    fn a_move_gives_no_extra_steps() {
        let mut game = Game::solo();
        let mut client = game.join("Ann");
        game.load(&mut client);
        let start = move_into_the_air(&mut game, &mut client, MAX_ALLOWANCE);

        for steps in 1..=10 {
            (0..5).for_each(|_| client.send(NORTH_EAST));
            game.simulation.step();
            // The step of the move counts too.
            let expected = predict(&game, start, steps + 1);
            assert_eq!(game.player(&client).body, expected, "{steps}");
        }
    }

    #[test]
    fn uneven_inputs_after_a_move_all_run_at_once() {
        let mut game = Game::solo();
        let mut client = game.join("Ann");
        game.load(&mut client);
        // How many arrive in each step after the move. In total, never more than there were steps
        // since the answer, plus one.
        for arrivals in [
            vec![1; 15],
            vec![2, 0, 1, 2, 0, 1, 1],
            vec![0, 0, 3, 0, 0, 0, 4, 1, 0, 2, 1],
            vec![0, 1, 0, 0, 0, 0, 5, 1, 1, 0, 2, 1],
            vec![0, 0, 0, 0, 0, 0, 0, 0, 9, 1, 1],
        ] {
            for allowance in 0..=MAX_ALLOWANCE {
                let start = move_into_the_air(&mut game, &mut client, allowance);
                let mut sent = 0;
                for &count in &arrivals {
                    (0..count).for_each(|_| client.send(NORTH_EAST));
                    sent += count;
                    game.simulation.step();
                    let expected = predict(&game, start, sent);
                    let player = game.player(&client);
                    assert_eq!(player.last_input, client.last_number, "{arrivals:?}");
                    assert_eq!(player.body, expected, "{allowance} {arrivals:?}");
                    client.read();
                }
            }
        }
    }

    #[test]
    fn the_answer_to_a_move_waits_for_room_and_comes_before_the_new_position() {
        let mut game = Game::solo();
        let mut client = game.join("Ann");
        game.load(&mut client);
        let (there, _) = elsewhere(&game);
        for _ in 0..3 * OUTBOUND_QUEUE as u64 * STEPS_PER_POSITIONS {
            game.simulation.step();
        }
        assert_eq!(client.messages.len(), OUTBOUND_QUEUE);

        client.ask_to_move(1, Some(vector(there)));
        game.simulation.step();
        // The network can make room at any moment, and then this keeps positions back.
        assert!(game.player(&client).lacks_changes());
        let mut answered = false;
        for _ in 0..200 {
            game.simulation.step();
            let bytes = client.messages.try_recv().unwrap();
            match ServerMessage::decode(bytes.into_data())
                .unwrap()
                .message
                .unwrap()
            {
                Message::MoveAnswer(answer) => {
                    assert_eq!(answer, moved_to(1, there));
                    answered = true;
                }
                Message::Positions(positions) => {
                    let is_there = positions.position == Some(vector(there));
                    assert_eq!(is_there, answered);
                    if is_there {
                        return;
                    }
                }
                _ => {}
            }
        }
        panic!("no position after the move");
    }

    #[test]
    fn changes_wait_while_the_queue_is_full() {
        let mut game = Game::start();
        let (mut slow, mut fast) = (game.join("slow"), game.join("fast"));
        game.load(&mut slow);
        game.load(&mut fast);
        let ground = ground(&game);
        // The queue fills up with positions.
        for _ in 0..3 * OUTBOUND_QUEUE as u64 * STEPS_PER_POSITIONS {
            game.simulation.step();
            fast.read();
        }
        assert_eq!(slow.messages.len(), OUTBOUND_QUEUE);
        // More than fit in one message, some of them twice, and the one that Ann digs.
        let stone = game.number("rock");
        let many = MAX_CHANGED_BLOCKS as i32 + 500;
        for block in [AIR, stone] {
            for index in 0..many {
                let pos = beside(
                    ground,
                    index % 16 - 8,
                    -1 - index / 256,
                    index / 16 % 16 - 8,
                );
                game.simulation.change_block(pos, block);
            }
        }
        game.player(&slow).needs_inventory = true;
        game.give(&slow, &[("wood", 3)]);
        (0..10).for_each(|_| game.simulation.step());
        assert!(slow.changed.is_empty());

        // The first positions after the pause come after all changes.
        while let Ok(bytes) = slow.messages.try_recv() {
            assert!(matches!(
                ServerMessage::decode(bytes.into_data()).unwrap().message,
                Some(Message::Positions(_))
            ));
        }
        game.simulation.step();
        slow.read();
        assert_eq!(slow.changed.len(), many as usize);
        for client in [&mut slow, &mut fast] {
            game.assert_knows_everything(client);
        }

        // Changes that wait are forgotten together with their column.
        let mut away = slow;
        while away.messages.len() < OUTBOUND_QUEUE {
            game.simulation.step();
        }
        game.simulation.change_block(ground, stone);
        let start = game.player(&away).body.position;
        game.player(&away).body.position[0] += 20.0 * 32.0;
        game.simulation.step();
        assert_eq!(game.player(&away).changed.len(), 1);
        away.read();
        // The network can make room at any moment, here after the changes were tried.
        game.player(&away).drop_columns();
        assert!(game.player(&away).changed.is_empty());
        game.load(&mut away);
        game.simulation.change_block(ground, AIR);
        game.player(&away).body.position = start;
        game.load(&mut away);
        game.assert_knows_everything(&mut away);
        game.assert_knows_everything(&mut fast);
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
    fn constant_building_does_not_keep_positions_back() {
        let mut game = Game::start();
        // How many messages the connection takes in how many steps, and when it starts.
        for (messages, steps, start) in [(1, 1, 0), (2, 1, 0), (3, 2, 0), (3, 2, 1)] {
            let mut client = game.join("Ann");
            game.load(&mut client);
            let chest = game.add_storage();
            let ground = beside(chest, 1, 0, 0);
            let stone = game.number("rock");
            game.player(&client).open_storage = Some(chest);
            while client.messages.len() < OUTBOUND_QUEUE {
                game.simulation.step();
            }

            let (mut waited, mut longest) = (0, 0);
            for step in 0..400 {
                // Digging, placing and storing in every step.
                let block = if step % 2 == 0 { AIR } else { stone };
                game.simulation.change_block(ground, block);
                let player = game.player(&client);
                player.needs_inventory = true;
                player.needs_storage = true;
                client.send(DOWN);
                game.simulation.step();
                waited += 1;
                if step % steps == start {
                    for _ in 0..messages {
                        client.positions = Positions::default();
                        client.read_one();
                        if client.positions.position.is_some() {
                            waited = 0;
                        }
                    }
                }
                longest = longest.max(waited);
            }
            // Half a second.
            assert!(longest <= 10, "{messages} in {steps}: {longest} steps");
        }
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
    fn crafting_takes_the_inputs_and_gives_the_output_and_is_told_and_saved() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("world.db");
        let mut game = Game::open(&path);
        let (mut ann, ben) = (game.join("Ann"), game.join("Ben"));
        for client in [&ann, &ben] {
            game.give(client, &[("ore", 9), ("coal", 5), ("wood", 1)]);
        }
        // What was given is told now, and not together with what is made.
        game.simulation.step();
        let made = [("coal", 1), ("metal_block", 8), ("ore", 1), ("wood", 1)];
        let made = made.map(|(id, count)| (id.to_owned(), count));

        // Also where nothing is in reach.
        let action = game.craft("metal_block", 2);
        ann.send(Input {
            action,
            ..NORTH_EAST
        });
        game.simulation.step();

        assert_eq!(game.carried(&ann), made);
        ann.read();
        let number = u32::from(game.number("metal_block"));
        assert_eq!(ann.inventory[&number], 8);
        assert_eq!(game.carried(&ben).len(), 3);
        assert_eq!(game.carried(&ben)[1], ("ore".to_owned(), 9));
        // A save starts at most this much later.
        (0..=STEPS_PER_SAVE).for_each(|_| game.simulation.step());
        game.wait_until_saved();
        game.kill();
        let mut game = Game::open(&path);
        let ann = game.join("Ann");
        assert_eq!(game.carried(&ann), made);
    }

    #[test]
    fn crafts_that_are_not_allowed_change_nothing() {
        let mut catalog = CatalogText::default();
        catalog.items += "[[item]]\nid = \"old\"\nname = \"\"\ncategory = \"\"\ntexture = \"\"\n\
                          retired = true\n";
        catalog.recipes += "[[recipe]]\noutput = { item = \"old\", count = 1 }\n\
                            inputs = { wood = 1 }\n";
        let mut game = Game::with(Config {
            catalog,
            ..Config::default()
        });
        let mut client = game.join("Ann");
        let recipes = game.simulation.catalog.recipes().len() as u32;
        let craft = |recipe, times| Some(Action::Craft(Craft { recipe, times }));
        let plain = [("wood", 5), ("stone", 7)];
        // Planks need room for three more items each time.
        let full = [("wood", 5), ("dirt", 993)];
        let tries = [
            (&plain[..], game.craft("planks", 0)),
            (&plain, game.craft("planks", 6)),
            (&plain, game.craft("stone_brick", 2)),
            (&plain, game.craft("glass", 1)),
            (&plain, game.craft("old", 1)),
            // In 32 bits, these would cost nothing or make few.
            (&plain, game.craft("stone_brick", 1 << 30)),
            (&plain, game.craft("planks", 1 << 30)),
            (&plain, game.craft("planks", u32::MAX)),
            (&plain, craft(recipes, 1)),
            (&plain, craft(1 << 16, 1)),
            (&plain, craft(u32::MAX, 1)),
            (&full, game.craft("planks", 1)),
            (&full, game.craft("planks", 5)),
        ];
        for (index, (items, action)) in tries.into_iter().enumerate() {
            game.give(&client, items);
            let before = game.carried(&client);
            for _ in 0..3 {
                client.send(Input { action, ..DOWN });
                game.simulation.step();
            }
            assert_eq!(game.carried(&client), before, "{index}");
            client.read();
        }
        // The player is still connected, and what is allowed works.
        game.give(&client, &full[..1]);
        let action = game.craft("planks", 5);
        client.send(Input { action, ..DOWN });
        game.simulation.step();
        assert_eq!(game.carried(&client), [("planks".to_owned(), 20)]);
    }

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
            let mut catalog = CatalogText::default();
            let now = "storage = { limit = 5000 }";
            assert_eq!(catalog.items.matches(now).count(), 1);
            catalog.items = catalog.items.replace(now, behavior);
            Game::with(Config {
                world: Some(WorldFile::open_with_catalog(&path, None, catalog).unwrap()),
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

    /// The same stock with a quarter of each item turned back into what it is made of. Crafting
    /// never changes this.
    fn uncrafted(game: &Game, stock: &Stock) -> Stock {
        let mut raw = Stock::default();
        let recipes = game.simulation.catalog.recipes();
        for (id, count) in &stock.0 {
            let mut add = |id: &str, count| *raw.0.entry(id.to_owned()).or_default() += count;
            let Some(recipe) = recipes.iter().find(|recipe| recipe.output.item == *id) else {
                add(id, 4 * count);
                continue;
            };
            let made = i64::from(recipe.output.count.get());
            assert_eq!(4 % made, 0, "{id}");
            for (input, needed) in &recipe.inputs {
                add(input, count * i64::from(needed.get()) * 4 / made);
            }
        }
        raw.0.retain(|_, count| *count != 0);
        raw
    }

    #[test]
    fn whatever_players_do_no_item_is_created_or_lost() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("world.db");
        let mut random = 1_u32;
        let mut below = |limit: u32| {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (random >> 16) % limit
        };
        let mut game = Game::open(&path);
        let names = ["Ann", "Ben", "Cid", "Dan"];
        let mut clients = names.map(|name| game.join(name));
        for client in &mut clients {
            game.load(client);
        }
        game.give(
            &clients[0],
            &[
                ("better_tools", 1),
                ("planks", 40),
                ("door", 40),
                ("ladder", 30),
            ],
        );
        game.give(&clients[1], &[("dirt", 995)]);
        game.give(&clients[2], &[("glass", 1500)]);
        let supplies = ["wood", "stone", "ore", "fiber", "coal"].map(|id| (id, 90));
        game.give(&clients[3], &supplies);
        // Where the players start, and where they come back to.
        let ground = ground(&game);
        let block = game.number("storage");
        let door = game.number("door");
        for (x, z) in (-2..=2).flat_map(|x| (-2..=2).map(move |z| (x, z))) {
            if x % 2 == 0 && z % 2 == 0 {
                game.simulation.change_block(beside(ground, x, 0, z), block);
            } else if x % 2 != 0 && z % 2 != 0 {
                game.simulation.change_block(beside(ground, x, 1, z), door);
            }
        }
        let mut turned = 0;
        let mut stock = game.stock();
        let start = uncrafted(&game, &stock);
        let recipes = game.simulation.catalog.recipes().len() as u32;
        let mut plans = [(DOWN, 0); 4];
        let (mut dug, mut placed, mut crafted, mut stored) = (0, 0, 0, 0);
        for round in 0..6 {
            for _ in 0..600 {
                for (client, (input, left)) in clients.iter_mut().zip(&mut plans) {
                    if *left == 0 {
                        *left = below(50) + 1;
                        *input = Input {
                            yaw: f64::from(below(628)) / 100.0,
                            pitch: f64::from(below(250)) / 100.0 - 1.6,
                            forward: f64::from(below(6) / 5),
                            jump: below(3) == 0,
                            ..DOWN
                        };
                    }
                    *left -= 1;
                    // Mostly what the server also finds, from where the player is.
                    let player = game.player(client);
                    player.look = look(input.yaw, input.pitch);
                    let (id, body) = (player.id, player.body);
                    let player = game
                        .simulation
                        .players
                        .iter()
                        .find(|player| player.id == id);
                    let target = game.simulation.target(player.unwrap());
                    let storage = player.unwrap().open_storage;
                    let contents = storage.and_then(|pos| game.simulation.contents(pos));
                    let [x, y, z] = body.position.map(|value| value as i32);
                    let anywhere = BlockPos::new(
                        x + below(9) as i32 - 4,
                        y + below(9) as i32 - 4,
                        z + below(9) as i32 - 4,
                    );
                    let kinds = game.simulation.numbers.entries().count() as u32;
                    let mut carried: Vec<_> = client.inventory.keys().copied().collect();
                    carried.sort_unstable();
                    let item = match below(5) {
                        0 => below(kinds + 3) as u16,
                        n => (carried.get(n as usize % carried.len().max(1)))
                            .map_or(0, |&item| item as u16),
                    };
                    let mut kept: Vec<_> = (contents.iter())
                        .flat_map(|contents| contents.counts())
                        .map(|(id, _)| game.simulation.numbers.number(id).unwrap())
                        .collect();
                    kept.push(item);
                    let kept = kept[below(kept.len() as u32) as usize];
                    let amount = [0, 1, 1, 5, 10, 40, 400, 990, u32::MAX][below(9) as usize];
                    input.action = match below(29) {
                        26.. => target.and_then(|target| turn(target.block, below(2) == 0)),
                        20..22 => target.and_then(|target| open(target.block)),
                        22..24 => storage.and_then(|pos| put(pos, item, amount)),
                        24 => storage.and_then(|pos| take(pos, kept, amount)),
                        25 if below(20) == 0 => Some(Action::CloseStorage(CloseStorage {})),
                        25 => storage.and_then(|pos| take(pos, kept, amount)),
                        0 => anywhere.and_then(dig),
                        1 => anywhere.and_then(|pos| place(item, pos)),
                        2 if below(2) == 0 => None,
                        2 => Some(Action::Craft(Craft {
                            recipe: below(recipes + 1),
                            times: [0, 1, 1, 2, 3, 1 << 30, u32::MAX][below(7) as usize],
                        })),
                        3..6 => (target.and_then(|target| target.in_front()))
                            .and_then(|pos| place(item, pos)),
                        _ => target.and_then(|target| dig(target.block)),
                    };
                    // Now and then more than real time allows.
                    for _ in 0..1 + below(20) / 19 * 8 {
                        client.last_number += 1;
                        let number = client.last_number;
                        let input = Input { number, ..*input };
                        let _ = client.requests.try_send(PlayerRequest::Input(input));
                    }
                }
                let doors = |game: &Game| {
                    let around = (-3..=3).flat_map(|x| (-3..=3).map(move |z| (x, z)));
                    around
                        .flat_map(|(x, z)| (0..4).map(move |y| (x, y, z)))
                        .map(|(x, y, z)| BlockState::of(game.block(beside(ground, x, y, z))))
                        .filter(|state| state.number == door && state.open)
                        .count()
                };
                let before = doors(&game);
                game.simulation.step();
                turned += u32::from(doors(&game) != before);
                for client in &mut clients {
                    // Reading less often than the server sends.
                    if below(8) == 0 {
                        client.read();
                    }
                }
            }
            let center = ColumnPos::at(game.simulation.spawn.position);
            for pos in clients.iter().flat_map(|client| client.changed.keys()) {
                let (x, z) = column_of(*pos);
                let is_counted = x.abs_diff(center.x) <= 2 && z.abs_diff(center.z) <= 2;
                assert!(is_counted, "{pos:?} is not counted");
            }
            let now = game.stock();
            assert_eq!(uncrafted(&game, &now), start, "{round}");
            let totals = game.simulation.storages.values().map(Inventory::total);
            stored += totals.sum::<u32>();
            crafted += u32::from(now != stock);
            stock = now;
            for client in &mut clients {
                game.load(client);
                game.assert_knows_everything(client);
            }
            // Cid stays until the server is killed, and has seen everything since the start.
            if round % 3 == 1 || round == 5 {
                let blocks = clients[2].changed.values();
                let empty = blocks.filter(|block| **block == AIR).count();
                dug += empty;
                placed += clients[2].changed.len() - empty;
            }
            match round % 3 {
                // Someone takes over, and someone leaves and comes back.
                0 => {
                    clients[0] = game.join(names[0]);
                    clients[1] = game.join("someone else");
                    game.simulation.step();
                    clients[1] = game.join(names[1]);
                }
                // The server is killed.
                1 => {
                    game.kill();
                    game = Game::open(&path);
                    stock = game.stock();
                    assert_eq!(uncrafted(&game, &stock), start, "after a kill");
                    clients = names.map(|name| game.join(name));
                }
                _ => {}
            }
            for client in &mut clients {
                // Back to where everything is counted.
                let spawn = game.simulation.spawn;
                let player = game.player(client);
                (player.body, player.arriving) = (spawn, true);
                game.load(client);
            }
        }
        assert!(dug > 20 && placed > 20, "{dug} {placed}");
        assert!(crafted > 2, "{crafted}");
        assert!(stored > 100, "{stored}");
        assert!(turned > 5, "{turned}");
    }
}
