//! The simulation: one thread that owns the world and the players.
//!
//! Network tasks reach it only through queues, and it never waits for them.

use std::collections::{HashSet, VecDeque};
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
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

use crate::clock::{ClockOptions, WorldClock};
use crate::encode;
use crate::world::{ColumnPos, World};

const ITEMS: &str = include_str!("../../../data/items.toml");
const RECIPES: &str = include_str!("../../../data/recipes.toml");
const WORLDGEN: &str = include_str!("../../../data/worldgen.toml");
const MOVEMENT: &str = include_str!("../../../data/movement.toml");

const STEP: Duration = Duration::from_millis(1000 / TICKS_PER_SECOND as u64);
/// Positions go out 10 times a second.
const STEPS_PER_POSITIONS: u64 = TICKS_PER_SECOND as u64 / 10;
/// Players get the time again every 2 seconds.
const STEPS_PER_CLOCK: u64 = 2 * TICKS_PER_SECOND as u64;
const STEPS_PER_UNLOAD: u64 = TICKS_PER_SECOND as u64;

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
    /// Gets the queue for the player's inputs once the welcome is sent. Dropping that queue
    /// means the player left.
    pub accepted: oneshot::Sender<mpsc::Sender<Input>>,
}

/// Runs the game until all senders of `joins` are gone. `step_times` gets the time each step
/// took.
pub fn run(
    seed: u64,
    clock: ClockOptions,
    joins: Receiver<Join>,
    step_times: Option<Sender<Duration>>,
) {
    let mut simulation = Simulation::new(seed, clock, joins);
    let mut last_log: Option<Instant> = None;
    let mut next = Instant::now();
    loop {
        let start = Instant::now();
        if !simulation.step() {
            return;
        }
        let took = start.elapsed();
        if let Some(step_times) = &step_times {
            // The receiver may have seen enough.
            let _ = step_times.send(took);
        }

        next += STEP;
        let now = Instant::now();
        if let Some(late) = now.checked_duration_since(next) {
            if last_log.is_none_or(|at| at.elapsed() >= Duration::from_secs(1)) {
                eprintln!("the simulation is {late:.1?} late; the last step took {took:.1?}");
                last_log = Some(now);
            }
            // Skip the lost time instead of catching up with a burst of steps.
            next = now;
        } else {
            thread::sleep(next - now);
        }
    }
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
    /// The encoded list of all players.
    player_list: Bytes,
    last_id: u32,
    steps: u64,
}

impl Simulation {
    /// # Panics
    ///
    /// If the files in `data/`, which are built in, are invalid.
    fn new(seed: u64, clock: ClockOptions, joins: Receiver<Join>) -> Self {
        let catalog = Catalog::parse(ITEMS, RECIPES).expect("the catalog is valid");
        // Made again at every start until worlds are saved.
        let mut numbers = ItemNumbers::default();
        (numbers.extend(&catalog)).expect("the catalog fits the numbers");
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
            clock: None,
        };
        Self {
            joins,
            movement,
            solid: SolidBlocks::new(&catalog, &numbers),
            world: World::new(generator),
            clock: WorldClock::new(clock),
            welcome,
            spawn,
            view: columns_in_view(),
            players: Vec::new(),
            player_list: Bytes::new(),
            last_id: 0,
            steps: 0,
        }
    }

    /// Advances the game by one step. Returns false once nobody can join anymore.
    fn step(&mut self) -> bool {
        self.steps += 1;
        self.world.receive();

        let before = self.players.len();
        self.players.retain_mut(Player::receive_inputs);
        let left = self.players.len() < before;
        let Some(joined) = self.accept_joins() else {
            return false;
        };
        if left || joined {
            self.update_player_list();
        }

        for player in &mut self.players {
            player.run_inputs(&self.movement, |pos| {
                self.solid.is_solid(self.world.block(pos))
            });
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
        true
    }

    /// Welcomes new players and returns whether there were any, or `None` once nobody can
    /// join anymore.
    fn accept_joins(&mut self) -> Option<bool> {
        let mut any = false;
        loop {
            let join = match self.joins.try_recv() {
                Ok(join) => join,
                Err(TryRecvError::Empty) => return Some(any),
                Err(TryRecvError::Disconnected) => return None,
            };
            let id = self.last_id + 1;
            let welcome = server_message::Message::Welcome(Welcome {
                player_id: id,
                clock: Some(self.clock.message()),
                ..self.welcome.clone()
            });
            let (sender, inputs) = mpsc::channel(INPUT_QUEUE);
            if join.outbound.try_send(encode(welcome)).is_err()
                || join.accepted.send(sender).is_err()
            {
                // Already gone.
                continue;
            }
            self.last_id = id;
            self.players.push(Player::new(
                id,
                join.name,
                self.spawn,
                inputs,
                join.outbound,
            ));
            any = true;
        }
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
        inputs: mpsc::Receiver<Input>,
        outbound: mpsc::Sender<Bytes>,
    ) -> Self {
        Self {
            id,
            name,
            body,
            look: movement::Input::default(),
            inputs,
            waiting: VecDeque::new(),
            allowance: 0,
            last_input: 0,
            outbound,
            needs_player_list: true,
            // The welcome has it.
            needs_clock: false,
            columns: HashSet::new(),
        }
    }

    fn column(&self) -> ColumnPos {
        ColumnPos::at(self.body.position)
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
            self.look = movement::Input {
                yaw: input.yaw,
                pitch: input.pitch,
                ..movement::Input::default()
            };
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

fn vector([x, y, z]: [f64; 3]) -> Vector {
    Vector { x, y, z }
}

#[cfg(test)]
mod tests {
    use game_proto::ServerMessage;
    use game_proto::server_message::Message;
    use prost::Message as _;

    use super::*;
    use crate::OUTBOUND_QUEUE;

    const NORTH_EAST: Input = Input {
        number: 0,
        right: 1.0,
        forward: 1.0,
        // Climbs the hills on the way.
        jump: true,
        yaw: 0.0,
        pitch: 0.0,
    };

    struct Game {
        simulation: Simulation,
        joins: Sender<Join>,
    }

    /// A player's side of the queues.
    struct Client {
        id: u32,
        messages: mpsc::Receiver<Bytes>,
        inputs: mpsc::Sender<Input>,
        last_number: u64,
        /// What the server sent so far.
        names: Vec<String>,
        positions: Positions,
        columns: Vec<(i32, i32)>,
        dropped: Vec<(i32, i32)>,
    }

    impl Game {
        fn start() -> Self {
            let (joins, new_players) = std::sync::mpsc::channel();
            let simulation = Simulation::new(1, ClockOptions::default(), new_players);
            Self { simulation, joins }
        }

        fn join(&mut self, name: &str) -> Client {
            let (outbound, mut messages) = mpsc::channel(OUTBOUND_QUEUE);
            let (accepted, mut inputs) = oneshot::channel();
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
            Client {
                id: welcome.player_id,
                messages,
                inputs: inputs.try_recv().unwrap(),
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

        (0..40).for_each(|_| assert!(game.simulation.step()));

        assert_eq!(game.player(&client).body.position, ground);
    }

    #[test]
    fn only_players_in_view_are_sent() {
        let mut game = Game::start();
        let mut one = game.join("one");
        let mut two = game.join("two");
        let mut update = |game: &mut Game| {
            (0..STEPS_PER_POSITIONS).for_each(|_| assert!(game.simulation.step()));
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
        (0..STEPS_PER_POSITIONS).for_each(|_| assert!(game.simulation.step()));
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
        (0..STEPS_PER_POSITIONS).for_each(|_| _ = game.simulation.step());
        assert_eq!(clocks(&mut client), 1);
    }
}
