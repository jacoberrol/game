//! A game without a network, for the tests of all modules of the simulation.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};

use game_core::chunk::Chunk;
use game_core::inventory::Inventory;
use game_core::plots::{Estate, Plots};
use game_core::position::{BlockPos, PlotPos};
use game_proto::input::Action;
use game_proto::server_message::Message;
use game_proto::{
    Animal, ChangedBlock, ChunkColumn, ColumnPosition, Craft, Input, MAX_CHANGED_BLOCKS,
    MAX_ESTATES, MoveItems, Place, Positions, Refusal, ServerMessage, StorageClosed,
    StorageContents, TurnDoor, Vector,
};
use prost::Message as _;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message as Frame;

use crate::simulation::player::Player;
use crate::simulation::{
    Accepted, Join, PlayerRequest, STEPS_PER_POSITIONS, Simulation, block_pos, building,
    columns_in_view, position,
};
use crate::stock::Stock;
use crate::world::ColumnPos;
use crate::{Config, OUTBOUND_QUEUE, WorldFile};

pub const NORTH_EAST: Input = Input {
    number: 0,
    right: 1.0,
    forward: 1.0,
    // Climbs the hills on the way.
    jump: true,
    yaw: 0.0,
    pitch: 0.0,
    action: None,
    fly: None,
};

/// Straight down.
pub const DOWN: Input = Input {
    pitch: -2.0,
    right: 0.0,
    forward: 0.0,
    jump: false,
    ..NORTH_EAST
};

pub struct Game {
    pub simulation: Simulation,
    pub joins: Sender<Join>,
}

/// A player's side of the queues.
pub struct Client {
    pub id: u32,
    pub spawn: [f64; 3],
    pub messages: mpsc::Receiver<Frame>,
    pub requests: mpsc::Sender<PlayerRequest>,
    pub replaced: oneshot::Receiver<()>,
    pub last_number: u64,
    /// What the server sent so far.
    pub names: Vec<String>,
    pub positions: Positions,
    pub columns: Vec<(i32, i32)>,
    pub dropped: Vec<(i32, i32)>,
    /// The columns as they came, and all blocks in them that changed later.
    pub land: HashMap<(i32, i32), ChunkColumn>,
    pub changed: HashMap<BlockPos, u16>,
    /// By ID.
    pub animals: HashMap<u32, Animal>,
    /// By item number.
    pub inventory: HashMap<u32, u32>,
    /// The storage that is open, and what is in it.
    pub storage: Option<(BlockPos, HashMap<u32, u32>)>,
    /// How often the server closed one.
    pub lost_storages: u32,
    /// Why the last action was refused, until a test takes it.
    pub refusal: Option<Refusal>,
    /// What the client knows about the land of everyone.
    pub plots: Plots,
}

impl Game {
    pub fn start() -> Self {
        Self::with(Config::default())
    }

    /// Starts a game with the world at `path`.
    pub fn open(path: &Path) -> Self {
        Self::with(Config {
            world: Some(WorldFile::open(path, None).unwrap()),
            ..Config::default()
        })
    }

    pub fn with(config: Config) -> Self {
        let (joins, new_players) = std::sync::mpsc::channel();
        let simulation = Simulation::new(config, new_players);
        Self { simulation, joins }
    }

    /// Runs steps until something is true.
    pub fn wait_until(&mut self, what: &str, mut done: impl FnMut(&mut Simulation) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !done(&mut self.simulation) {
            assert!(Instant::now() < deadline, "waited too long for {what}");
            self.simulation.step();
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// Runs steps until the queue of someone who reads nothing is full of positions. Animals stop
    /// walking, because news of them can wait for more room than is left, and positions behind it.
    pub fn fill_queue(&mut self, slow: &Client, mut other: Option<&mut Client>) {
        self.simulation.herds.keep_still();
        for _ in 0..3 * OUTBOUND_QUEUE as u64 * STEPS_PER_POSITIONS {
            if slow.messages.len() == OUTBOUND_QUEUE {
                return;
            }
            self.simulation.step();
            if let Some(other) = &mut other {
                other.read();
            }
        }
        panic!("the queue never filled up");
    }

    pub fn wait_until_saved(&mut self) {
        self.wait_until("the save", |simulation| {
            simulation.world.unsaved.iter().next().is_none()
                && simulation.unsaved_players.iter().next().is_none()
                && simulation.unsaved_storages.iter().next().is_none()
                && simulation.unsaved_estates.iter().next().is_none()
                && simulation.unsaved_trees.iter().next().is_none()
                && simulation.herds.unsaved.iter().next().is_none()
        });
    }

    /// Ends like a killed server: what was not handed over to be written is lost.
    pub fn kill(self) {
        let Simulation { saver, world, .. } = self.simulation;
        world.close();
        // Releases the file.
        if let Some(mut saver) = saver {
            let _ = saver.wait();
            saver.close();
        }
    }

    /// Joins, waits for the land, and leaves again.
    pub fn visit(&mut self, name: &str) {
        let mut client = self.join(name);
        self.load(&mut client);
    }

    pub fn join(&mut self, name: &str) -> Client {
        let (outbound, mut messages) = mpsc::channel(OUTBOUND_QUEUE);
        let (accepted, mut accept) = oneshot::channel();
        let join = Join {
            name: name.to_owned(),
            account: None,
            token: String::new(),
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
            animals: HashMap::new(),
            inventory,
            storage: None,
            lost_storages: 0,
            refusal: None,
            plots: Plots::default(),
        }
    }

    pub fn player(&mut self, client: &Client) -> &mut Player {
        let mut players = self.simulation.players.iter_mut();
        players.find(|player| player.id == client.id).unwrap()
    }

    /// Runs steps until the client has all columns in view.
    pub fn load(&mut self, client: &mut Client) {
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

impl Game {
    /// From now on, no animal of the land that is here walks, and everyone knows where they are.
    pub fn keep_animals_still(&mut self, clients: &mut [&mut Client]) {
        self.simulation.herds.keep_still();
        self.simulation.step();
        clients.iter_mut().for_each(|client| client.read());
    }
}

impl Client {
    pub fn send(&mut self, input: Input) {
        self.last_number += 1;
        let number = self.last_number;
        let input = Input { number, ..input };
        (self.requests.try_send(PlayerRequest::Input(input))).unwrap();
    }

    pub fn read(&mut self) {
        while self.read_one() {}
    }

    /// Reads the next message, if there is one.
    pub fn read_one(&mut self) -> bool {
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
                        self.animals
                            .retain(|_, animal| column_of(feet(animal)) != (x, z));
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
                Message::Animals(message) => {
                    assert!(!message.animals.is_empty());
                    for animal in message.animals {
                        assert!(self.columns.contains(&column_of(feet(&animal))));
                        self.animals.insert(animal.id, animal);
                    }
                }
                Message::Inventory(inventory) => self.inventory = inventory.items,
                Message::StorageContents(StorageContents { position, contents }) => {
                    let pos = block_pos(position.unwrap()).unwrap();
                    self.storage = Some((pos, contents.unwrap().items));
                }
                Message::StorageClosed(StorageClosed { position }) => {
                    let pos = block_pos(position.unwrap());
                    self.storage.take_if(|(open, _)| Some(*open) == pos);
                    self.lost_storages += 1;
                }
                Message::Refused(refused) => {
                    assert!(refused.input <= self.last_number);
                    self.refusal = Some(refused.reason());
                }
                Message::Estates(message) => {
                    assert!((1..=MAX_ESTATES).contains(&message.estates.len()));
                    for estate in message.estates {
                        let plots = estate.plots.iter();
                        let plots = plots.map(|plot| PlotPos::new(plot.x, plot.z).unwrap());
                        let known = Estate {
                            plots: plots.collect(),
                            allowed: estate.allowed.into_iter().collect(),
                        };
                        self.plots.set(estate.owner, known);
                    }
                }
                other => panic!("unexpected {other:?}"),
            }
            return true;
        }
        false
    }

    pub fn sees(&self, other: &Self) -> bool {
        self.positions.others.iter().any(|seen| seen.id == other.id)
    }
}

/// Where an animal stays after its walk.
pub fn feet(animal: &Animal) -> BlockPos {
    block_pos(animal.places[animal.places.len() - 1]).unwrap()
}

pub fn column_of(pos: BlockPos) -> (i32, i32) {
    let ColumnPos { x, z } = ColumnPos::of(pos.chunk());
    (x, z)
}

/// The columns to send to a player, which are all inside the world in these tests.
pub fn in_view(center: ColumnPos) -> Vec<(i32, i32)> {
    (columns_in_view().iter())
        .map(|(x, z)| (center.x + x, center.z + z))
        .collect()
}

pub fn distance(column: (i32, i32), center: ColumnPos) -> i32 {
    (column.0 - center.x).pow(2) + (column.1 - center.z).pow(2)
}

/// A block of the ground at the spawn, in the player's own column.
pub fn ground(game: &Game) -> BlockPos {
    let [x, y, z] = game.simulation.spawn.position.map(|value| value as i32);
    BlockPos::new(x, y - 1, z).unwrap()
}

pub fn is_unloaded(simulation: &Simulation, pos: BlockPos) -> bool {
    simulation.world.block(pos).is_none()
}

pub fn dig(pos: BlockPos) -> Option<Action> {
    Some(Action::Dig(position(pos)))
}

pub fn place(item: u16, pos: BlockPos) -> Option<Action> {
    let position = Some(position(pos));
    let item = item.into();
    Some(Action::Place(Place { item, position }))
}

pub fn open(pos: BlockPos) -> Option<Action> {
    Some(Action::OpenStorage(position(pos)))
}

pub fn turn(pos: BlockPos, open: bool) -> Option<Action> {
    let position = Some(position(pos));
    Some(Action::TurnDoor(TurnDoor { position, open }))
}

pub fn put(pos: BlockPos, item: u16, count: u32) -> Option<Action> {
    Some(Action::MoveItems(MoveItems {
        storage: Some(position(pos)),
        item: item.into(),
        count,
        put_in: true,
    }))
}

pub fn take(pos: BlockPos, item: u16, count: u32) -> Option<Action> {
    let Some(Action::MoveItems(items)) = put(pos, item, count) else {
        unreachable!("that is what it makes");
    };
    let put_in = false;
    Some(Action::MoveItems(MoveItems { put_in, ..items }))
}

pub fn owned<const N: usize>(items: [(&str, u32); N]) -> Vec<(String, u32)> {
    items.map(|(id, count)| (id.to_owned(), count)).into()
}

pub fn beside(pos: BlockPos, x: i32, y: i32, z: i32) -> BlockPos {
    let [px, py, pz] = [pos.x(), pos.y(), pos.z()].map(|value| value as i32);
    BlockPos::new(px + x, py + y, pz + z).unwrap()
}

impl Game {
    pub fn block(&self, pos: BlockPos) -> u16 {
        self.simulation.world.block(pos).unwrap()
    }

    pub fn number(&self, id: &str) -> u16 {
        self.simulation.numbers.number(id).unwrap()
    }

    /// Crafts the first recipe for an item.
    pub fn craft(&self, output: &str, times: u32) -> Option<Action> {
        let mut recipes = self.simulation.catalog.recipes().iter();
        let recipe = recipes.position(|recipe| recipe.output.item == output);
        let recipe = recipe.unwrap() as u32;
        Some(Action::Craft(Craft { recipe, times }))
    }

    /// Runs one input and returns whether it changed the block.
    pub fn act(&mut self, client: &mut Client, input: Input, pos: BlockPos) -> bool {
        let before = self.block(pos);
        client.send(input);
        self.simulation.step();
        client.read();
        self.block(pos) != before
    }

    /// Digs down at a block until it is gone, and returns how many inputs that took.
    pub fn dig_down(&mut self, client: &mut Client, pos: BlockPos) -> u32 {
        let input = Input {
            action: dig(pos),
            ..DOWN
        };
        1 + (0..100)
            .take_while(|_| !self.act(client, input, pos))
            .count() as u32
    }

    pub fn give(&mut self, client: &Client, items: &[(&str, u32)]) {
        let limit = building().carry_limit();
        let items = items.iter().map(|&(id, count)| (id.to_owned(), count));
        let player = self.player(client);
        player.inventory = Inventory::with_items(limit, items).unwrap();
        player.needs_inventory = true;
    }

    pub fn carried(&mut self, client: &Client) -> Vec<(String, u32)> {
        let inventory = &self.player(client).inventory;
        let counts = inventory.counts();
        counts.map(|(id, count)| (id.to_owned(), count)).collect()
    }

    /// Puts an empty storage into the ground below the spawn.
    pub fn add_storage(&mut self) -> BlockPos {
        let pos = ground(self);
        let block = self.number("storage");
        self.simulation.change_block(pos, block);
        pos
    }

    /// Does something while looking down, and reads what the server says.
    pub fn run(&mut self, client: &mut Client, action: Option<Action>) {
        // Makes room for the answer.
        client.read();
        client.send(Input { action, ..DOWN });
        self.simulation.step();
        client.read();
    }

    pub fn stored(&self, pos: BlockPos) -> Vec<(String, u32)> {
        let contents = self.simulation.storages.get(&pos);
        let counts = contents.iter().flat_map(|contents| contents.counts());
        counts.map(|(id, count)| (id.to_owned(), count)).collect()
    }

    /// By ID, as in `carried`.
    pub fn named(&self, items: &HashMap<u32, u32>) -> Vec<(String, u32)> {
        let id = |number: u32| self.simulation.numbers.id(number as u16).unwrap();
        let named = items
            .iter()
            .map(|(&number, &count)| (id(number).to_owned(), count));
        named.collect::<BTreeMap<_, _>>().into_iter().collect()
    }

    /// Checks that a client knows the land and its items once it has read everything.
    pub fn assert_knows_everything(&mut self, client: &mut Client) {
        // What did not fit in the queue comes after what did.
        client.read();
        self.simulation.step();
        client.read();
        assert_eq!(self.named(&client.inventory), self.carried(client));
        assert_eq!(client.plots, self.simulation.plots);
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
    pub fn stock(&mut self) -> Stock {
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
