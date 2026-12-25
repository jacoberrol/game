//! The simulation: one thread that owns the world and the players.
//!
//! Network tasks reach it only through queues, and it never waits for them.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use game_core::TICKS_PER_SECOND;
use game_core::catalog::{Catalog, ItemNumbers};
use game_core::movement::{self, SolidBlocks};
use game_core::worldgen::{self, WorldGenerator};
use game_proto::{
    ColumnPosition, DropColumns, Input, ListedPlayer, OtherPlayer, PlayerList, Positions, Vector,
    Welcome, server_message,
};
use prost::bytes::Bytes;
use tokio::sync::{mpsc, oneshot};

use crate::clock::WorldClock;
use crate::saving::{self, Changes, PlayerState, Saver, Unsaved};
use crate::world::{ColumnPos, World};
use crate::{Config, encode, log};

const ITEMS: &str = include_str!("../../../data/items.toml");
const RECIPES: &str = include_str!("../../../data/recipes.toml");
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
/// Inputs taken from a player's network task in one step. More wait there.
const INPUT_QUEUE: usize = 64;

/// A player who said hello.
pub struct Join {
    pub name: String,
    /// Encoded messages to the player. The player is gone when it closes.
    pub outbound: mpsc::Sender<Bytes>,
    /// Gets its value once the welcome is sent.
    pub accepted: oneshot::Sender<Accepted>,
}

/// What connects the network task of a joined player to the simulation.
pub struct Accepted {
    /// For the player's inputs. Dropping it means the player left.
    pub inputs: mpsc::Sender<Input>,
    /// Gets a value when someone else joins with the same name. Closes when the simulation
    /// drops the player for another reason.
    pub replaced: oneshot::Receiver<()>,
}

/// The built-in catalog.
///
/// # Panics
///
/// If the files in `data/`, which are built in, are invalid.
pub fn catalog() -> Catalog {
    Catalog::parse(ITEMS, RECIPES).expect("the catalog is valid")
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
    movement: movement::Settings,
    solid: SolidBlocks,
    world: World,
    clock: WorldClock,
    /// What every new player gets, except for their ID and the time.
    welcome: Welcome,
    /// Where new players start.
    spawn: movement::Player,
    /// From a player's own column to those in view, closest first.
    view: Vec<(i32, i32)>,
    /// In the order they joined.
    players: Vec<Player>,
    /// Everyone who ever joined, by name. Those who are playing are brought up to date before
    /// each write and when they leave.
    known: HashMap<String, PlayerState>,
    /// Names in `known` that differ from the file.
    unsaved_players: Unsaved<String>,
    /// `None` if the world has no file.
    saver: Option<Saver>,
    /// The first step that may write again.
    next_save: u64,
    /// The encoded list of all players.
    player_list: Bytes,
    last_id: u32,
    steps: u64,
}

impl Simulation {
    /// # Panics
    ///
    /// If the files in `data/`, which are built in, are invalid.
    fn new(config: Config, joins: Receiver<Join>) -> Self {
        let catalog = catalog();
        let (seed, numbers, known, readers, saver) = match config.world {
            Some(file) => {
                let saver = Saver::start(file.writer);
                (
                    file.seed,
                    file.numbers,
                    file.players,
                    file.readers,
                    Some(saver),
                )
            }
            None => {
                let mut numbers = ItemNumbers::default();
                (numbers.extend(&catalog)).expect("the catalog fits the numbers");
                (config.seed, numbers, HashMap::new(), Vec::new(), None)
            }
        };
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
        let welcome = Welcome {
            player_id: 0,
            spawn: Some(vector(spawn.position)),
            items: ITEMS.to_owned(),
            recipes: RECIPES.to_owned(),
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
        Self {
            joins,
            movement,
            solid: SolidBlocks::new(&catalog, &numbers),
            world: World::new(generator, readers),
            clock: WorldClock::new(config.clock),
            welcome,
            spawn,
            view: columns_in_view(),
            players: Vec::new(),
            known,
            unsaved_players: Unsaved::default(),
            saver,
            next_save: 0,
            player_list: Bytes::new(),
            last_id: 0,
            steps: 0,
        }
    }

    /// Advances the game by one step.
    fn step(&mut self) {
        self.steps += 1;
        self.world.receive();

        let left: Vec<_> = (self.players)
            .extract_if(.., |player| !player.receive_inputs())
            .collect();
        for player in &left {
            self.remember(player.name.clone(), player.state());
        }
        let joined = self.accept_joins();
        if !left.is_empty() || joined {
            self.update_player_list();
        }

        for player in &mut self.players {
            let is_solid = |pos| self.solid.is_solid(self.world.block(pos));
            if player.arriving && player.has_land(&self.movement, &self.world) {
                player.body = movement::raise(&self.movement, player.body, is_solid);
                player.arriving = false;
            }
            player.run_inputs(&self.movement, is_solid);
        }

        if self.steps.is_multiple_of(STEPS_PER_CLOCK) {
            for player in &mut self.players {
                player.needs_clock = true;
            }
        }
        if self.steps.is_multiple_of(STEPS_PER_POSITIONS) {
            for index in 0..self.players.len() {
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
        }

        if self.steps.is_multiple_of(STEPS_PER_UNLOAD) {
            let centers: Vec<_> = self.players.iter().map(Player::column).collect();
            self.world
                .retain(|column| (centers.iter()).any(|&at| column.is_within(KEEP_REACH, at)));
        }
        self.save();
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
                .map(|name| (name.clone(), self.known[name]))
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
                None => self.known.get(&join.name).copied(),
            };
            let state = state.unwrap_or(PlayerState {
                position: self.spawn.position,
                yaw: 0.0,
                pitch: 0.0,
            });
            let welcome = server_message::Message::Welcome(Welcome {
                player_id: id,
                spawn: Some(vector(state.position)),
                clock: Some(self.clock.message()),
                yaw: state.yaw,
                pitch: state.pitch,
                ..self.welcome.clone()
            });
            let (sender, inputs) = mpsc::channel(INPUT_QUEUE);
            let (replace, replaced) = oneshot::channel();
            let accepted = Accepted {
                inputs: sender,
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
                movement::Player {
                    position: state.position,
                    ..self.spawn
                },
                look(state.yaw, state.pitch),
                inputs,
                join.outbound,
                replace,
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

    fn positions_for(&self, player: &Player) -> Bytes {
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
    /// From the player's network task.
    inputs: mpsc::Receiver<Input>,
    /// Inputs that have not run yet, oldest first.
    waiting: VecDeque<Input>,
    /// How many inputs may run now. It grows by one each step, so that nobody moves faster
    /// than real time.
    allowance: u32,
    /// Number of the last input that ran or was skipped.
    last_input: u64,
    outbound: mpsc::Sender<Bytes>,
    /// Tells the network task that someone else has joined with this name.
    replace: oneshot::Sender<()>,
    needs_player_list: bool,
    /// The next positions tell the time.
    needs_clock: bool,
    /// The columns the player has.
    columns: HashSet<ColumnPos>,
}

impl Player {
    fn new(
        id: u32,
        name: String,
        body: movement::Player,
        look: movement::Input,
        inputs: mpsc::Receiver<Input>,
        outbound: mpsc::Sender<Bytes>,
        replace: oneshot::Sender<()>,
    ) -> Self {
        Self {
            id,
            name,
            body,
            arriving: true,
            look,
            inputs,
            waiting: VecDeque::new(),
            allowance: 0,
            last_input: 0,
            outbound,
            replace,
            needs_player_list: true,
            // The welcome has it.
            needs_clock: false,
            columns: HashSet::new(),
        }
    }

    fn column(&self) -> ColumnPos {
        ColumnPos::at(self.body.position)
    }

    fn state(&self) -> PlayerState {
        PlayerState {
            position: self.body.position,
            yaw: self.look.yaw,
            pitch: self.look.pitch,
        }
    }

    /// Whether it is known what the player stands in, which can be up to four columns.
    fn has_land(&self, settings: &movement::Settings, world: &World) -> bool {
        let [x, y, z] = self.body.position;
        let side = settings.width() / 2.0;
        [(-side, -side), (-side, side), (side, -side), (side, side)]
            .map(|(right, back)| ColumnPos::at([x + right, y, z + back]))
            .into_iter()
            .all(|column| world.is_settled(column) || !column.is_in_world())
    }

    /// Takes in new inputs. Returns false if the player left.
    fn receive_inputs(&mut self) -> bool {
        // Limited, because a player could send faster than this loop reads.
        for _ in 0..INPUT_QUEUE {
            match self.inputs.try_recv() {
                Ok(input) => self.waiting.push_back(input),
                Err(mpsc::error::TryRecvError::Empty) => break,
                Err(mpsc::error::TryRecvError::Disconnected) => return false,
            }
        }
        true
    }

    /// Moves the player by as many inputs as real time allows.
    fn run_inputs(
        &mut self,
        settings: &movement::Settings,
        is_solid: impl Fn(game_core::position::BlockPos) -> bool,
    ) {
        if self.allowance < MAX_ALLOWANCE {
            self.allowance += 1;
        } else if self.waiting.is_empty() {
            // Without inputs for this long, the player still falls. This uses up the step
            // that did not fit in the allowance.
            self.body = movement::step(settings, self.body, self.look, &is_solid);
        }
        while self.allowance > 0
            && let Some(input) = self.waiting.pop_front()
        {
            self.allowance -= 1;
            self.last_input = input.number;
            let input = movement::Input {
                right: input.right,
                forward: input.forward,
                jump: input.jump,
                yaw: input.yaw,
                pitch: input.pitch,
            }
            .limited();
            self.look = look(input.yaw, input.pitch);
            self.body = movement::step(settings, self.body, input, &is_solid);
        }
        while self.waiting.len() > MAX_WAITING_INPUTS {
            if let Some(skipped) = self.waiting.pop_front() {
                self.last_input = skipped.number;
            }
        }
    }

    fn send_player_list(&mut self, list: &Bytes) {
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
                && self.outbound.capacity() > self.outbound.max_capacity() / 2;
            sending =
                sending && message.is_some_and(|message| self.outbound.try_send(message).is_ok());
            if sending {
                self.columns.insert(column);
            }
        }
    }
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

fn vector([x, y, z]: [f64; 3]) -> Vector {
    Vector { x, y, z }
}

#[cfg(test)]
mod tests {
    use game_core::WORLD_HEIGHT;
    use game_core::position::BlockPos;
    use game_proto::ServerMessage;
    use game_proto::server_message::Message;
    use prost::Message as _;
    use rusqlite::Connection;
    use std::path::Path;
    use std::sync::mpsc::Sender;
    use tempfile::TempDir;

    use super::*;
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
        messages: mpsc::Receiver<Bytes>,
        inputs: mpsc::Sender<Input>,
        replaced: oneshot::Receiver<()>,
        last_number: u64,
        /// What the server sent so far.
        names: Vec<String>,
        positions: Positions,
        columns: Vec<(i32, i32)>,
        dropped: Vec<(i32, i32)>,
    }

    impl Game {
        fn start() -> Self {
            Self::with(Config::default())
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
            });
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
            let welcome = ServerMessage::decode(messages.try_recv().unwrap()).unwrap();
            let Some(Message::Welcome(welcome)) = welcome.message else {
                panic!("expected the welcome first, got {welcome:?}");
            };
            let Accepted { inputs, replaced } = accept.try_recv().unwrap();
            let Vector { x, y, z } = welcome.spawn.unwrap();
            Client {
                id: welcome.player_id,
                spawn: [x, y, z],
                messages,
                inputs,
                replaced,
                last_number: 0,
                names: Vec::new(),
                positions: Positions::default(),
                columns: Vec::new(),
                dropped: Vec::new(),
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
            self.inputs.try_send(Input { number, ..input }).unwrap();
        }

        fn read(&mut self) {
            while let Ok(bytes) = self.messages.try_recv() {
                match ServerMessage::decode(bytes).unwrap().message.unwrap() {
                    Message::PlayerList(list) => {
                        self.names = list.players.into_iter().map(|player| player.name).collect();
                    }
                    Message::Positions(positions) => self.positions = positions,
                    Message::ChunkColumn(column) => {
                        assert!(!self.columns.contains(&(column.x, column.z)));
                        self.columns.push((column.x, column.z));
                    }
                    Message::DropColumns(dropped) => {
                        for ColumnPosition { x, z } in dropped.columns {
                            let had = self.columns.len();
                            self.columns.retain(|column| *column != (x, z));
                            assert_eq!(self.columns.len(), had - 1);
                            self.dropped.push((x, z));
                        }
                    }
                    other => panic!("unexpected {other:?}"),
                }
            }
        }

        fn sees(&self, other: &Self) -> bool {
            self.positions.others.iter().any(|seen| seen.id == other.id)
        }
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
        let message = ServerMessage::decode(message.unwrap()).unwrap();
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
            assert!(game.simulation.solid.is_solid(Some(sent)));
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
            let _ = client.inputs.try_send(NORTH_EAST);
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
        assert!(old.inputs.try_send(NORTH_EAST).is_err());
    }
}
