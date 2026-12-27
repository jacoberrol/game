//! The simulation: one thread that owns the world and the players.
//!
//! Network tasks reach it only through queues, and it never waits for them.

mod blocks;
mod claims;
mod crafting;
mod forests;
mod herds;
mod joining;
mod player;
mod saves;
mod storages;

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use game_core::TICKS_PER_SECOND;
use game_core::building::{self, BlockRules, Target};
use game_core::catalog::{Catalog, ItemNumbers};
use game_core::inventory::Inventory;
use game_core::movement::{self, Space, Spaces};
use game_core::plots::{self, Plots};
use game_core::position::{BlockPos, PlotPos};
use game_core::slope;
use game_core::worldgen::{self, WorldGenerator};
use game_proto::input::Action;
use game_proto::{
    BlockPosition, ItemFile, OtherPlayer, Positions, StorageContents, Vector, Welcome,
    server_message,
};
use prost::bytes::Bytes;
use ring::rand::{SecureRandom, SystemRandom};
use tokio_tungstenite::tungstenite::Message as Frame;

use self::herds::Herds;
pub use self::joining::{Accepted, Join};
use self::player::Player;
pub use self::player::PlayerRequest;
use crate::clock::WorldClock;
use crate::saving::{self, PlayerState, Saver, Unsaved};
use crate::world::{ColumnPos, World};
use crate::{Config, encode, log};

const WORLDGEN: &str = include_str!("../../../data/worldgen.toml");
const MOVEMENT: &str = include_str!("../../../data/movement.toml");
const BUILDING: &str = include_str!("../../../data/building.toml");
const PLOTS: &str = include_str!("../../../data/plots.toml");
const HERDS: &str = include_str!("../../../data/herds.toml");

const STEP: Duration = Duration::from_millis(1000 / TICKS_PER_SECOND as u64);
/// Positions go out 10 times a second.
const STEPS_PER_POSITIONS: u64 = TICKS_PER_SECOND as u64 / 10;
/// Players get the time again every 2 seconds.
const STEPS_PER_CLOCK: u64 = 2 * TICKS_PER_SECOND as u64;
const STEPS_PER_UNLOAD: u64 = TICKS_PER_SECOND as u64;
const STEPS_PER_SAVE: u64 = TICKS_PER_SECOND as u64;
/// While nothing else changes. A crash loses at most this much of the time that trees waited.
const STEPS_PER_TIME_SAVE: u64 = STEPS_PER_MINUTE;
const STEPS_PER_MINUTE: u64 = 60 * TICKS_PER_SECOND as u64;

/// How many columns away players get chunks and see each other. The client draws one less.
const VIEW_REACH: i32 = 9;
/// How many columns away chunks are kept. Farther than the view, so that walking back and
/// forth does not send them again.
const KEEP_REACH: i32 = 11;

/// Steps a player can catch up after a pause in their inputs.
const MAX_ALLOWANCE: u32 = 10;
/// Steps that a player in the air waits for late inputs before falling without them. A quarter of a
/// second covers most gaps in a connection, and hardly shows when someone does it on purpose.
const MAX_BEHIND: u32 = TICKS_PER_SECOND / 4;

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
    /// Whether players can fly.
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
    /// What land belongs to whom.
    plots: Plots,
    /// The owners whose estates differ from the file.
    unsaved_estates: Unsaved<String>,
    plot_settings: plots::Settings,
    /// Where new players start.
    spawn_plot: PlotPos,
    /// The trees of forests that were cut, by the lowest block of their trunk, and the step when
    /// each grows back.
    cut_trees: HashMap<BlockPos, u64>,
    /// The cut trees that differ from the file.
    unsaved_trees: Unsaved<BlockPos>,
    herds: Herds,
    /// `None` if the world has no file.
    saver: Option<Saver>,
    /// The first step that may write again.
    next_save: u64,
    /// The first step that writes the time even if nothing else changed.
    next_time_save: u64,
    /// The encoded list of all players.
    player_list: Frame,
    last_id: u32,
    /// Since the world was made, without the time when no server ran it.
    steps: u64,
}

impl Simulation {
    /// # Panics
    ///
    /// If the catalog or another file in `data/`, which is built in, is invalid.
    fn new(config: Config, joins: Receiver<Join>) -> Self {
        let (mut steps, mut cut_trees, mut shorn_animals) = (0, HashMap::new(), HashMap::new());
        let mut identity = random_identity();
        let (items, seed, numbers, known, storages, plots, readers, saver) = match config.world {
            Some(file) => {
                let saver = Saver::start(file.writer);
                (steps, cut_trees) = (file.steps, file.cut_trees);
                (identity, shorn_animals) = (file.identity, file.shorn_animals);
                (
                    file.items,
                    file.seed,
                    Some(file.numbers),
                    file.players,
                    file.storages,
                    file.plots,
                    file.readers,
                    Some(saver),
                )
            }
            None => {
                let (known, storages) = (HashMap::new(), HashMap::new());
                let (seed, items) = (config.seed, config.items);
                let plots = Plots::default();
                (items, seed, None, known, storages, plots, Vec::new(), None)
            }
        };
        let catalog = Catalog::parse(&items).expect("the catalog is valid");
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

        let herds = game_core::herds::Settings::parse(HERDS, &catalog);
        let herds = herds.expect("the herd settings are valid");
        let herds = Herds::new(herds, seed, shorn_animals);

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
        let items = items.into_iter();
        let welcome = Welcome {
            player_id: 0,
            spawn: Some(vector(spawn.position)),
            items: items.map(|(id, text)| ItemFile { id, text }).collect(),
            movement: MOVEMENT.to_owned(),
            item_numbers: (numbers.entries())
                .map(|(number, id)| (number.into(), id.to_owned()))
                .collect(),
            building: BUILDING.to_owned(),
            herds: HERDS.to_owned(),
            start: Some(position(block)),
            world: identity,
            // Each player has their own.
            clock: None,
            inventory: None,
            yaw: 0.0,
            pitch: 0.0,
            token: String::new(),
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
            plots,
            unsaved_estates: Unsaved::default(),
            plot_settings: plots::Settings::parse(PLOTS).expect("the plot settings are valid"),
            spawn_plot: block.plot(),
            cut_trees,
            unsaved_trees: Unsaved::default(),
            herds,
            saver,
            next_save: 0,
            next_time_save: 0,
            player_list: Frame::Binary(Bytes::new()),
            last_id: 0,
            steps,
        }
    }

    /// Advances the game by one step.
    fn step(&mut self) {
        self.steps += 1;
        self.world.receive();
        // Before new land goes out to players.
        self.grow_trees();
        self.move_animals();

        let left: Vec<_> = (self.players)
            .extract_if(.., |player| {
                !player.receive(self.steps) || player.pace.is_stuck(self.send_limit)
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
            self.allow_players(index);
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
            player.send_columns(&self.view, &mut self.world, &self.herds);
            player.send_ping(self.steps);
        }

        if self.steps.is_multiple_of(STEPS_PER_UNLOAD) {
            let centers: Vec<_> = self.players.iter().map(Player::column).collect();
            self.world
                .retain(|column| (centers.iter()).any(|&at| column.is_within(KEEP_REACH, at)));
        }
        self.save();
    }

    /// Runs as many of a player's inputs as real time allows.
    fn run_inputs(&mut self, index: usize) {
        let space = |pos| self.spaces.space(pos, |pos| self.world.block(pos));
        let player = &mut self.players[index];
        if player.arriving && has_land(&self.movement, &self.world, player.body.position) {
            player.body = movement::raise(&self.movement, player.body, space);
            player.arriving = false;
        }
        let [x, y, z] = player.body.position.map(|value| value.floor() as i32);
        let on_ladder = BlockPos::new(x, y, z).is_some_and(|feet| space(feet) == Space::Ladder);
        let waits = player.waiting.is_empty() && !player.arriving;
        // Where the player gets without an input. It matters only to those whose inputs are late.
        let next = (waits || player.behind > 0)
            .then(|| movement::step(&self.movement, player.body, player.look, space));
        // Just after an edge the body still counts as on the ground, but the next step falls.
        let on_ground = player.body.on_ground && next.is_none_or(|next| next.on_ground);
        let in_air = !on_ground && !on_ladder && player.look.fly.is_none();
        player.behind += u32::from(in_air);
        let goes_on = if in_air {
            player.behind > MAX_BEHIND
        } else {
            player.allowance == MAX_ALLOWANCE
        };
        if let Some(next) = next
            && waits
            && goes_on
        {
            // Without inputs for this long, the player still falls or flies. This uses up the step
            // instead of saving it.
            player.body = next;
            player.behind = player.behind.saturating_sub(1);
        } else {
            player.allowance = (player.allowance + 1).min(MAX_ALLOWANCE);
        }
        while let Some((input, action)) = self.players[index].next_input(self.solo) {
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
    ///
    /// A new action gets a line here and a method in the module of its topic, which checks
    /// everything that the client says. It calls [`Player::refuse`] where the player has to know why
    /// nothing happens.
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
            Some(Action::ClaimPlot(plot)) => self.claim_plot(index, plot),
            Some(Action::GiveUpPlot(plot)) => self.give_up_plot(index, plot),
            Some(Action::Shear(animal)) => self.shear(index, animal, digging),
            None => {}
        }
    }

    /// The block that a player really looks at.
    fn target(&self, player: &Player) -> Option<Target> {
        let eye = self.movement.eye(player.body.position);
        let block_at = |pos| self.world.block(pos);
        (self.rules).find_target(eye, player.look.yaw, player.look.pitch, block_at)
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
        self.players[index].send_refused();
        self.players[index].send_estates(&self.plots);
        self.players[index].send_changed_blocks();
        self.send_animals(index);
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

/// A number that no other world has. For a world without a file.
fn random_identity() -> u64 {
    let mut bytes = [0; 8];
    let random = SystemRandom::new();
    random
        .fill(&mut bytes)
        .expect("the system has random numbers");
    u64::from_le_bytes(bytes)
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
    pub(super) mod game;
    mod gaps;

    use game_core::CHUNK_SIZE;
    use game_core::block::BlockState;
    use game_core::catalog::AIR;
    use game_proto::server_message::Message;
    use game_proto::{CloseStorage, Craft, Flight, Input, MAX_CHANGED_BLOCKS, ServerMessage};
    use prost::Message as _;
    use tempfile::TempDir;

    use self::game::*;
    use super::player::{MAX_WAITING_INPUTS, look};
    use super::*;
    use crate::stock::Stock;
    use crate::{OUTBOUND_QUEUE, WorldFile};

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
            while let Ok(frame) = client.messages.try_recv() {
                // Land that is ready early brings a ping.
                let Frame::Binary(bytes) = frame else {
                    continue;
                };
                if let Some(Message::Positions(positions)) =
                    ServerMessage::decode(bytes).unwrap().message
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

    /// The next column arrives later than their own, and a roof goes on in it.
    #[test]
    fn a_player_who_joins_at_a_roof_stays_there_until_all_of_it_is_loaded() {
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
        let on_roof = [f64::from(edge) - 0.2, 110.1, f64::from(z) + 0.5];
        let with_ceiling = |block| {
            let roof = (0..3).map(|step| (edge + step, 110 + step, tile));
            let ceiling = [(edge - 1, 112, block), (edge, 112, block)];
            roof.chain(ceiling).collect::<Vec<_>>()
        };
        // Another one goes down to the next column, with the head just below its underside.
        let above = (0..3).map(|step| (edge + step, 115 - step, tile)).collect();
        let slope::Role::Slope(thickness) = game.simulation.spaces.role(Some(tile)) else {
            panic!("roof tiles form no slopes");
        };
        let movement = &game.simulation.movement;
        let under_roof = [
            f64::from(edge) + 0.05 - movement.width() / 2.0,
            115.94 - thickness - movement.height(),
            on_roof[2],
        ];
        // Without a ceiling, a player could jump up, and with one end on top of it.
        for (blocks, place, stands) in [
            (with_ceiling(AIR), on_roof, true),
            (with_ceiling(stone), on_roof, true),
            (above, under_roof, false),
        ] {
            for (x, y, block) in blocks {
                for z in z - 2..=z + 2 {
                    let pos = BlockPos::new(x, y, z).unwrap();
                    assert!(game.simulation.world.set_block(pos, block));
                }
            }
            game.wait_until_saved();

            // Both sides forget the next column.
            client.read();
            client.columns.retain(|column| *column != (next.x, next.z));
            game.simulation.world.retain(|column| column != next);
            assert!(!game.simulation.world.is_settled(next));
            let player = game.player(&client);
            player.body.position = place;
            player.arriving = true;
            player.allowance = MAX_ALLOWANCE;
            player.columns.remove(&next);
            game.wait_until("the player to arrive", |simulation| {
                let player = &simulation.players[0];
                let away = [0, 1, 2].map(|axis| player.body.position[axis] - place[axis]);
                let is_there = away.iter().all(|away| away.abs() < 1e-6);
                assert!(is_there || !stands && !player.arriving, "{away:?}");
                !player.arriving
            });
            assert!(game.simulation.world.is_settled(next));
            for _ in 0..5 {
                game.simulation.step();
                let away = game.player(&client).body.position[1] - place[1];
                assert!(away < 1e-6 && (away > -1e-6 || !stands), "{away}");
            }
        }
    }

    /// They were there before the roof was, or before it had an underside.
    #[test]
    fn a_player_who_joins_with_the_head_in_a_roof_stays_below_it() {
        let folder = TempDir::new().unwrap();
        let mut game = Game::open(&folder.path().join("world.db"));
        let mut client = game.join("Ann");
        game.load(&mut client);
        let own = game.player(&client).column();
        let [x, z] = [own.x, own.z].map(|at| at * CHUNK_SIZE as i32 + 16);
        let numbers = game.simulation.numbers.clone();
        let [tile, stone] = ["roof_tile", "stone"].map(|name| numbers.number(name).unwrap());
        for by_z in -3..=3 {
            for step in 0..5 {
                for (y, block) in [(109, stone), (112 + step, tile)] {
                    let pos = BlockPos::new(x + step, y, z + by_z).unwrap();
                    assert!(game.simulation.world.set_block(pos, block));
                }
            }
        }
        // The lowest row begins at the player's edge, so any underside is in the way.
        let place = [f64::from(x) + 0.35, 110.0, f64::from(z) + 0.5];
        let player = game.player(&client);
        player.body.position = place;
        player.arriving = true;
        player.allowance = MAX_ALLOWANCE;
        for _ in 0..3 {
            game.simulation.step();
        }
        let player = game.player(&client);
        assert!(!player.arriving);
        assert_eq!(player.body.position, place);
    }

    #[test]
    fn nobody_moves_before_their_land_is_there() {
        let mut game = Game::start();
        let mut client = game.join("Ann");
        game.load(&mut client);
        // In the air beside a column that is not there.
        let own = game.player(&client).column();
        let next = ColumnPos {
            x: own.x + 1,
            ..own
        };
        game.simulation.world.retain(|column| column != next);
        let player = game.player(&client);
        player.body.position[0] = f64::from(next.x * CHUNK_SIZE as i32) - 0.5;
        player.body.position[1] += 10.0;
        player.arriving = true;
        player.allowance = MAX_ALLOWANCE;
        let body = player.body;

        client.send(NORTH_EAST);
        game.simulation.step();

        let player = game.player(&client);
        assert!(player.arriving);
        assert_eq!((player.last_input, player.body), (1, body));
    }

    fn fly(up: f64) -> Option<Flight> {
        Some(Flight { up, fast: false })
    }

    #[test]
    fn nobody_flies_on_a_shared_server() {
        let mut game = Game::start();
        let (mut ann, mut ben) = (game.join("Ann"), game.join("Ben"));
        game.load(&mut ann);
        game.load(&mut ben);
        for client in [&ann, &ben] {
            game.player(client).allowance = 0;
            game.player(client).body.position[1] += 5.0;
        }
        let start = game.player(&ann).body.position;
        let mut both_do = |input, fly| {
            ann.send(Input { fly, ..input });
            ben.send(input);
            game.simulation.step();
            let [ann, ben] = [&ann, &ben].map(|client| game.player(client).body);
            assert_eq!(ann, ben, "{fly:?}");
        };
        let fast = Some(Flight {
            up: 1.0,
            fast: true,
        });
        for fly in [fly(0.0), fly(1.0), fly(-1.0), fly(f64::NAN), fast] {
            (0..10).for_each(|_| both_do(NORTH_EAST, fly));
            both_do(DOWN, fly);
        }
        // Nor by sending nothing after that.
        both_do(NORTH_EAST, fast);
        (0..2 * MAX_ALLOWANCE).for_each(|_| game.simulation.step());
        let [ann, ben] = [&ann, &ben].map(|client| game.player(client).body);
        assert_eq!(ann, ben);
        assert!(ann.position[1] < start[1]);
    }

    #[test]
    fn a_flying_player_builds_and_stays_in_the_air_until_they_leave() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("world.db");
        let mut game = Game::with(Config {
            world: Some(WorldFile::open(&path, None).unwrap()),
            solo: true,
            everything: true,
            ..Config::default()
        });
        let mut client = game.join("Ann");
        game.load(&mut client);
        let ground = ground(&game);
        let up = Input {
            fly: fly(1.0),
            ..DOWN
        };
        // Half a block for each.
        for _ in 0..41 {
            client.send(up);
            game.simulation.step();
        }
        let [glass, door] = ["glass", "door"].map(|id| game.number(id));
        // The feet are in the middle of this place.
        let feet = beside(ground, 0, 21, 0);
        let height = f64::from(feet.y()) + 0.5;
        assert_eq!(game.player(&client).body.position[1], height);
        game.simulation.change_block(beside(feet, 0, -1, 0), glass);

        let stay = |action| Input {
            action,
            fly: fly(0.0),
            ..DOWN
        };
        assert!(!game.act(&mut client, stay(place(glass, feet)), feet));
        // Once they are above it.
        client.send(up);
        game.simulation.step();
        assert!(game.act(&mut client, stay(place(glass, feet)), feet));
        while !game.act(&mut client, stay(dig(feet)), feet) {}
        let ahead = beside(feet, 1, 0, 0);
        game.simulation.change_block(ahead, door);
        let action = turn(ahead, true);
        let look = Input {
            yaw: std::f64::consts::FRAC_PI_2,
            pitch: -1.15,
            ..stay(action)
        };
        assert!(game.act(&mut client, look, ahead));

        // Also without inputs, such as while the client waits for land.
        (0..3 * MAX_ALLOWANCE).for_each(|_| game.simulation.step());
        let place_left = game.player(&client).body.position;
        assert_eq!(place_left[1], height + 0.5);

        game.simulation.stop().unwrap();
        let mut game = Game::open(&path);
        let mut client = game.join("Ann");
        assert_eq!(client.spawn, place_left);
        game.load(&mut client);
        (0..40).for_each(|_| game.run(&mut client, None));
        // On the glass below.
        let body = game.player(&client).body;
        assert!(body.on_ground, "{body:?}");
        assert_eq!(body.position[1], f64::from(feet.y()));
    }

    #[test]
    fn changes_wait_while_the_queue_is_full() {
        let mut game = Game::start();
        let (mut slow, mut fast) = (game.join("slow"), game.join("fast"));
        game.load(&mut slow);
        game.load(&mut fast);
        game.keep_animals_still(&mut [&mut slow, &mut fast]);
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
        // Positions do not overtake them, even if there is room for those.
        slow.messages.try_recv().unwrap();
        (0..STEPS_PER_POSITIONS).for_each(|_| game.simulation.step());
        assert_eq!(slow.messages.len(), OUTBOUND_QUEUE - 1);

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
