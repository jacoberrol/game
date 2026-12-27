//! One game on a server: turns events from the network and the player's input into what the
//! window shows. Makes no graphics calls.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use game_core::block::BlockState;
use game_core::building::{BlockRules, Target};
use game_core::catalog::{Catalog, Item, ItemNumbers};
use game_core::clock::Clock as WorldClock;
use game_core::herds;
use game_core::inventory::Inventory;
use game_core::movement::{self, Input, Settings, Spaces};
use game_core::plots::Plots;
use game_core::position::{BlockPos, PlotPos};
use game_draw::{Figure, Material, PEOPLE, Terrain, VIEW_DISTANCE, is_in_air, on_slope};
use game_proto::input::Action;
use game_proto::{
    BlockPosition, CloseStorage, Craft, Flight, MoveItems, Place, PlotPosition, Refusal, TurnDoor,
    client_message,
};
use glam::{DVec2, DVec3, IVec2, Vec3};
use tokio::sync::mpsc::{Receiver, UnboundedSender};
use tokio::sync::watch;

use crate::game::animals::Animals;
use crate::game::noise::{self, Noise, Noises};
use crate::game::notices::Notices;
use crate::game::players::Players;
use crate::game::prediction::{Clock, Prediction};
use crate::game::server_clock::ServerClock;
use crate::login::Login;
use crate::network::{self, EVENT_QUEUE, Event, Joined, Problem, Update};

pub struct Session {
    url: String,
    events: Receiver<Event>,
    status: Status,
    clock: Clock,
    /// The current game, or the last one after losing the connection.
    game: Option<Game>,
    /// The server is that of a solo game where players have every item without limit.
    everything: bool,
    /// Messages can name options of the program, because the player started it with some.
    pub names_options: bool,
    /// Where to look at the start of the first game, until it is taken.
    first_look: Option<network::Look>,
    /// The player's newest position along x and z.
    position: watch::Sender<Option<DVec2>>,
}

enum Status {
    /// For the first time.
    Connecting,
    Playing,
    Disconnected {
        problem: Problem,
        /// Still set during the next attempt.
        retry_at: Option<Instant>,
    },
}

pub struct Game {
    pub terrain: Terrain,
    pub movement: Settings,
    spaces: Spaces,
    /// What can be dug and placed, as the server decides it.
    pub rules: BlockRules,
    pub catalog: Catalog,
    pub numbers: ItemNumbers,
    /// What the player carries, as the server last said.
    pub inventory: Inventory,
    clock: ServerClock,
    prediction: Prediction,
    digging: Option<Digging>,
    noises: Noises,
    /// What was picked up, and what the server refused.
    pub notices: Notices,
    /// The items that the player crafts or takes out of a storage, and the number of the last
    /// input that does. The server has not said yet that it is done.
    expected: HashMap<String, u64>,
    /// The storage that the player opened.
    storage: Option<Storage>,
    /// The server has to be told that the player closed the storage.
    closing: bool,
    others: Players,
    animals: Animals,
    herds: herds::Settings,
    /// Tells this world apart from any other at the same address.
    pub identity: u64,
    /// The middle of the block where new players start.
    pub start: Vec3,
    names: HashMap<u32, String>,
    /// The player's own ID.
    id: u32,
    /// What land belongs to whom.
    plots: Plots,
    /// The same by plot, as this player sees it.
    owners: Owners,
    /// What the player chose to do with plots and the server has not answered yet, with the number
    /// of the input.
    asked: Vec<(u64, LandUse)>,
    /// The last of these that the server refused: the plot, why, and when.
    pub refused_land: Option<(PlotPos, Refusal, Instant)>,
    /// Where the player looked in the last tick.
    yaw: f32,
    outbound: UnboundedSender<client_message::Message>,
    /// How far off the prediction was at each update, in blocks.
    #[cfg(test)]
    corrections: Vec<f64>,
}

/// What the player does besides moving.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hands {
    pub dig: bool,
    /// The number of the item to place once.
    pub place: Option<u16>,
    /// What to craft once.
    pub craft: Option<Craft>,
    /// What to do once with a storage.
    pub storage: Option<StorageUse>,
    /// Which door to open or close once.
    pub door: Option<TurnDoor>,
    /// What to do once with a plot.
    pub land: Option<LandUse>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LandUse {
    Claim(PlotPos),
    GiveUp(PlotPos),
}

impl LandUse {
    fn plot(self) -> PlotPos {
        match self {
            Self::Claim(plot) | Self::GiveUp(plot) => plot,
        }
    }
}

/// Whose land it is, for the player who looks at it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Land {
    Own,
    Other,
    /// Of nobody.
    Open,
}

/// Every plot that belongs to someone, counted in plots, with a number for each owner.
pub type Owners = HashMap<IVec2, (u32, Land)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StorageUse {
    Open(BlockPos),
    Move(MoveItems),
}

struct Storage {
    block: BlockPos,
    /// The number of the last input that opens it.
    asked: u64,
    /// `None` until the server has sent it.
    contents: Option<Inventory>,
}

/// What takes the player several inputs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Work {
    Dig(BlockPos),
    /// The ID of the animal.
    Shear(u32),
}

/// What the player digs or shears. Only the server decides when it is done.
struct Digging {
    work: Work,
    /// The number of the first input that did it.
    first: u64,
    /// Why the server refused it, if it did.
    refusal: Option<Refusal>,
}

/// Something to tell the player about the connection.
#[derive(Debug, PartialEq, Eq)]
pub struct Message {
    pub title: String,
    pub lines: Vec<String>,
}

impl Session {
    /// Starts to connect. `everything` says that the server gives every item without limit, as
    /// only one in this program can.
    pub fn new(url: String, name: String, login: Login, everything: bool) -> std::io::Result<Self> {
        Ok(Self {
            events: network::start(url.clone(), name, login)?,
            url,
            status: Status::Connecting,
            clock: Clock::new(Instant::now()),
            game: None,
            everything,
            names_options: true,
            first_look: None,
            position: watch::Sender::new(None),
        })
    }

    /// Always holds the player's newest position along x and z, or `None` before the first.
    pub fn position(&self) -> watch::Receiver<Option<DVec2>> {
        self.position.subscribe()
    }

    pub fn game_mut(&mut self) -> Option<&mut Game> {
        self.game.as_mut()
    }

    /// Where the player looked when leaving, once after joining for the first time. After losing
    /// the connection, the player keeps looking where they do.
    pub fn take_first_look(&mut self) -> Option<network::Look> {
        self.first_look.take()
    }

    /// Takes in what arrived. Returns the colors of the blocks if a new game started.
    ///
    /// A server can send faster than this runs, so each call takes a limited number of
    /// events and corrects the movement only once.
    pub fn receive(&mut self) -> Option<Vec<Material>> {
        let mut new_materials = None;
        let mut newest_update = None;
        for _ in 0..EVENT_QUEUE {
            let Ok(event) = self.events.try_recv() else {
                break;
            };
            match event {
                Event::Positions(update) => {
                    // Here and not below, because the newest update may have no clock.
                    if let (Some(clock), Some(game)) = (update.clock, &mut self.game) {
                        game.clock.update(clock);
                    }
                    newest_update = Some(update);
                }
                event => {
                    if matches!(event, Event::Joined(_)) {
                        // It was about the game before.
                        newest_update = None;
                    }
                    new_materials = self.handle(event).or(new_materials);
                }
            }
        }
        if let (Some(update), Some(game)) = (newest_update, &mut self.game) {
            game.update_positions(&update, Instant::now());
            let [x, _, z] = update.body.position;
            self.position.send_replace(Some(DVec2::new(x, z)));
        }
        new_materials
    }

    fn handle(&mut self, event: Event) -> Option<Vec<Material>> {
        match event {
            Event::Joined(mut joined) => {
                if self.everything {
                    joined.inventory = Inventory::endless(&joined.world.catalog);
                }
                if self.game.is_none() {
                    self.first_look = Some(joined.look);
                }
                let (game, materials) = Game::new(*joined);
                self.game = Some(game);
                self.status = Status::Playing;
                return Some(materials);
            }
            Event::Disconnected { problem, retry_in } => {
                self.status = Status::Disconnected {
                    problem,
                    retry_at: retry_in.map(|delay| Instant::now() + delay),
                };
            }
            event => {
                if let Some(game) = &mut self.game {
                    game.receive(event);
                }
            }
        }
        None
    }

    /// When [`tick`](Self::tick) has something to do again.
    pub fn next_tick(&self) -> Instant {
        self.clock.next()
    }

    /// Moves the player by the ticks that are due. Returns whether there were any.
    pub fn tick(&mut self, now: Instant, input: Input, mut hands: Hands) -> bool {
        let due = self.clock.take_due(now);
        if let Some(game) = &mut self.game {
            let playing = matches!(self.status, Status::Playing);
            for _ in 0..due {
                game.tick(playing, input, hands);
                (hands.place, hands.craft) = (None, None);
                (hands.storage, hands.door) = (None, None);
                // What to do with land is not sent again before the answer.
            }
        }
        due > 0
    }

    /// Where the player's eyes are, or `None` before the first game.
    pub fn eyes(&self, now: Instant) -> Option<Vec3> {
        let game = self.game.as_ref()?;
        let feet = game.prediction.view(&self.clock, now);
        Some((feet + DVec3::Y * game.movement.eye_height()).as_vec3())
    }

    /// What the player digs or shears, and how far that is, from 0 to 1.
    pub fn digging(&self, now: Instant) -> Option<(Work, f32)> {
        let game = self.game.as_ref()?;
        let Digging { work, first, .. } = game.digging.as_ref()?;
        // After a refusal, the first one may still have to come.
        let sent = game.prediction.last_number().saturating_sub(*first);
        let steps = sent as f64 + self.clock.progress(now);
        let part = steps / f64::from(game.work_steps(*work)?);
        Some((*work, part.min(1.0) as f32))
    }

    /// Why there is no connection, and whether another name or invite code can help. `None` if there
    /// is a connection, or while connecting for the first time.
    pub fn problem(&self) -> Option<(Message, bool)> {
        let Status::Disconnected { problem, .. } = &self.status else {
            return None;
        };
        // The server says only in words what is wrong.
        let names_help = |reason: &str| reason.contains("name") || reason.contains("invite code");
        let needs_other = matches!(problem, Problem::Refused(reason) if names_help(reason));
        let (title, text, hints) = match problem {
            Problem::NoServer(details) => (
                format!("No game server answers at {}", self.url),
                format!("({details})"),
                &[
                    "Start one with: cargo serve --no-login",
                    "Or join another one with: cargo play --server <url>",
                ][..],
            ),
            Problem::Lost(details) => {
                let title = "Connection lost".to_owned();
                (title, format!("({details})"), &[][..])
            }
            Problem::Refused(reason) => (
                "The server did not let you in".to_owned(),
                reason.clone(),
                if needs_other {
                    &["--name chooses a name, and --invite asks for an invite code"][..]
                } else {
                    &[]
                },
            ),
        };
        let mut lines = vec![text];
        if self.names_options {
            lines.extend(hints.iter().map(|hint| hint.to_string()));
        }
        Some((Message { title, lines }, needs_other))
    }

    /// What to show over the view, or `None` while playing.
    pub fn message(&self, now: Instant) -> Option<Message> {
        let retry_at = match &self.status {
            Status::Playing => return None,
            Status::Connecting => {
                let title = format!("Connecting to {}", self.url);
                return Some(Message {
                    title,
                    lines: vec![],
                });
            }
            Status::Disconnected { retry_at, .. } => *retry_at,
        };
        let (mut message, _) = self.problem()?;
        if let Some(retry_at) = retry_at {
            let left = retry_at.saturating_duration_since(now);
            message.lines.push(match left.as_millis().div_ceil(1000) {
                0 => "Trying again now".to_owned(),
                seconds => format!("Trying again in {seconds} s"),
            });
        }
        Some(message)
    }
}

impl Game {
    fn new(joined: Joined) -> (Self, Vec<Material>) {
        let world = joined.world;
        let game = Self {
            terrain: Terrain::new(world.looks, VIEW_DISTANCE),
            movement: world.movement,
            spaces: world.spaces,
            rules: joined.rules,
            catalog: world.catalog,
            numbers: world.numbers,
            inventory: joined.inventory,
            clock: joined.clock,
            prediction: Prediction::new(joined.spawn, Instant::now()),
            digging: None,
            noises: Noises::default(),
            notices: Notices::default(),
            expected: HashMap::new(),
            storage: None,
            closing: false,
            others: Players::default(),
            animals: Animals::new(joined.herds.walk_speed),
            herds: joined.herds,
            identity: joined.identity,
            start: noise::middle(joined.start),
            names: HashMap::new(),
            id: joined.id,
            plots: Plots::default(),
            owners: Owners::new(),
            asked: Vec::new(),
            refused_land: None,
            yaw: 0.0,
            outbound: joined.outbound,
            #[cfg(test)]
            corrections: Vec::new(),
        };
        (game, world.materials)
    }

    fn receive(&mut self, event: Event) {
        match event {
            Event::PlayerList(names) => {
                self.names = names;
                self.find_owners();
            }
            Event::Column(column, chunks) => self.terrain.insert(column, chunks),
            Event::DropColumns(columns) => {
                for column in columns {
                    self.terrain.remove(column);
                    self.animals.drop_column(column);
                }
            }
            Event::ChangedBlocks(blocks) => {
                for (pos, block) in blocks {
                    // The server starts again, even if the next block is of the same kind.
                    (self.digging).take_if(|digging| digging.work == Work::Dig(pos));
                    let before = self.terrain.block(pos);
                    self.terrain.set_block(pos, block);
                    let material = |block| noise::material(&self.catalog, &self.numbers, block);
                    self.noises.block_changed(pos, before, block, material);
                }
            }
            Event::Animals(animals) => {
                for animal in animals {
                    let id = animal.id;
                    let at = self.animals.with_wool(id, animal.received);
                    if self.animals.update(animal) {
                        (self.digging).take_if(|digging| digging.work == Work::Shear(id));
                        self.noises.sheared(at);
                    }
                }
            }
            Event::Inventory(inventory) => {
                self.noises.carries(&self.inventory, &inventory);
                let is_expected = |item: &str| self.expected.contains_key(item);
                let now = Instant::now();
                (self.notices).carries(&self.inventory, &inventory, is_expected, now);
                self.inventory = inventory;
            }
            Event::StorageContents(block, contents) => {
                let kind = self.terrain.block(block);
                let limit = kind.and_then(|kind| self.rules.storage_limit(kind));
                // Another one was closed here, and the server does not know that yet.
                if let Some(storage) = &mut self.storage
                    && storage.block == block
                {
                    storage.contents = Some(contents.with_limit(limit.unwrap_or(0)));
                }
            }
            Event::StorageClosed(block) => {
                // While it is being opened again, this is about the time before.
                (self.storage).take_if(|open| open.block == block && open.contents.is_some());
            }
            Event::Refused(input, reason) => {
                let now = Instant::now();
                self.notices.refused(reason, now);
                let mut answered = self.asked.extract_if(.., |(number, _)| *number == input);
                if let Some((_, land)) = answered.next() {
                    self.refused_land = Some((land.plot(), reason, now));
                }
                // It can also be about something from before the player started to dig.
                if let Some(digging) = &mut self.digging
                    && input >= digging.first
                {
                    digging.refusal = Some(reason);
                }
            }
            Event::Estates(estates) => {
                for (owner, estate) in estates {
                    self.plots.set(owner, estate);
                }
                self.find_owners();
            }
            // Handled by the session.
            Event::Positions(_) | Event::Joined(_) | Event::Disconnected { .. } => {}
        }
    }

    fn update_positions(&mut self, update: &Update, now: Instant) {
        let space = |pos| (self.spaces).space(pos, |pos| self.terrain.block(pos));
        let before = *self.prediction.body();
        let correction =
            self.prediction
                .correct(&self.movement, update.last_input, update.body, space, now);
        if correction > 0.0 {
            let after = *self.prediction.body();
            let ground = self.ground(&after);
            (self.noises).corrected(&before, &after, self.movement.gravity(), ground);
        }
        #[cfg(test)]
        self.corrections.push(correction);
        self.others.update(update.received, &update.others);
        // What an input changed always arrives before this.
        (self.expected).retain(|_, number| *number > update.last_input);
        (self.asked).retain(|(number, _)| *number > update.last_input);
        // A storage without contents was not opened. The input can also have been skipped.
        (self.storage).take_if(|open| open.contents.is_none() && open.asked <= update.last_input);
        // So if the last input for a block or an animal changed nothing, the server refused it, such
        // as without room for the items, and the player starts again.
        if let Some(work) = self.digging.as_ref().map(|digging| digging.work)
            && let (Some(steps), Some(digging)) = (self.work_steps(work), &mut self.digging)
            && let Some(done) = (update.last_input + 1).checked_sub(digging.first)
        {
            let refused = done / u64::from(steps);
            digging.first += refused * u64::from(steps);
            if let Some(reason) = digging.refusal {
                // While the player goes on, it stays, although most blocks take longer to dig.
                self.notices.refused(reason, now);
            }
        }
    }

    /// Brings `owners` up to date.
    fn find_owners(&mut self) {
        let own_name = self.names.get(&self.id);
        let plots = (0..).zip(self.plots.owners()).flat_map(|(number, name)| {
            let is_own = own_name.is_some_and(|own| own == name);
            let land = if is_own { Land::Own } else { Land::Other };
            let estate = self.plots.estate(name).into_iter();
            estate.flat_map(move |estate| {
                (estate.plots.iter()).map(move |plot| (plot_place(*plot), (number, land)))
            })
        });
        self.owners = plots.collect();
    }

    /// Who owns land, also where the player has never been.
    pub fn owners(&self) -> &Owners {
        &self.owners
    }

    /// The name of the owner of a plot.
    pub fn owner_name(&self, plot: IVec2) -> Option<&str> {
        let plot = PlotPos::new(plot.x, plot.y)?;
        self.plots.owner(plot).map(|(name, _)| name)
    }

    /// Where the player is, and where they looked in the last tick.
    pub fn place(&self) -> (Vec3, f32) {
        let position = DVec3::from(self.prediction.body().position);
        (position.as_vec3(), self.yaw)
    }

    /// Whether the land allows the player to change this block. The server decides it again.
    fn may_change(&self, block: BlockPos) -> bool {
        let name = self.names.get(&self.id);
        name.is_none_or(|name| self.plots.may_change(name, block))
    }

    /// The item of a storage block and its limit, or `None` if there is no storage.
    fn storage_at(&self, block: BlockPos) -> Option<(&Item, u32)> {
        let block = self.terrain.block(block)?;
        let limit = self.rules.storage_limit(block)?;
        let id = self.numbers.id(BlockState::of(block).number)?;
        Some((self.catalog.item(id)?, limit))
    }

    /// The storage that someone looks at whose eyes are here.
    pub fn target_storage(&self, eye: DVec3, yaw: f64, pitch: f64) -> Option<BlockPos> {
        let Target { block, .. } = self.target(eye, yaw, pitch)?;
        self.storage_at(block).map(|_| block)
    }

    /// What turns the door that someone looks at whose eyes are here.
    pub fn target_door(&self, eye: DVec3, yaw: f64, pitch: f64) -> Option<TurnDoor> {
        let Target { block, .. } = self.target(eye, yaw, pitch)?;
        let is_open = self.rules.is_open(self.terrain.block(block)?)?;
        Some(TurnDoor {
            position: Some(position(block)),
            open: !is_open,
        })
    }

    /// The storage that is open, its name and what is in it. `None` until the server has
    /// answered.
    pub fn storage(&self) -> Option<(BlockPos, &str, &Inventory)> {
        let Storage {
            block, contents, ..
        } = self.storage.as_ref()?;
        let (item, _) = self.storage_at(*block)?;
        Some((*block, &item.name, contents.as_ref()?))
    }

    /// Closes the storage, also if the server has not answered yet.
    pub fn close_storage(&mut self) {
        self.closing |= self.storage.take().is_some();
    }

    /// How many inputs in a row dig a block, or `None` if it cannot be dug.
    fn dig_steps(&self, block: BlockPos) -> Option<u32> {
        let dig = self.rules.dig(self.terrain.block(block)?)?;
        Some(self.inventory.dig_steps(&self.catalog, dig))
    }

    /// How many inputs in a row something takes, or `None` if it cannot be done.
    fn work_steps(&self, work: Work) -> Option<u32> {
        match work {
            Work::Dig(block) => self.dig_steps(block),
            Work::Shear(animal) => {
                let has_wool = self.animals.with_wool(animal, Instant::now()).is_some();
                has_wool.then(|| self.herds.shear_steps())
            }
        }
    }

    /// How long until an animal has its wool back, if it has none.
    pub fn animal_regrows(&self, id: u32, now: Instant) -> Option<Duration> {
        self.animals.regrows(id, now)
    }

    /// The animal that someone looks at whose eyes are here, in front of any block.
    pub fn target_animal(&self, eye: DVec3, yaw: f64, pitch: f64) -> Option<u32> {
        let block_at = |pos| self.terrain.block(pos);
        let animals = self.animals.stands(Instant::now());
        let seen = animals.filter_map(|(id, stand)| {
            let away =
                (self.rules).sees_animal(eye.to_array(), yaw, pitch, &stand, 0.0, block_at)?;
            Some((id, away))
        });
        let nearest = seen.min_by(|(_, one), (_, other)| one.total_cmp(other));
        nearest.map(|(id, _)| id)
    }

    /// The animals to draw.
    pub fn animals(&self, now: Instant) -> impl Iterator<Item = Figure> {
        self.animals.figures(now)
    }

    /// The plots of the herds in the land that is here.
    pub fn herds(&self) -> HashSet<PlotPos> {
        self.animals.plots()
    }

    /// The block that someone looks at whose eyes are here.
    pub fn target(&self, eye: DVec3, yaw: f64, pitch: f64) -> Option<Target> {
        let block_at = |pos| self.terrain.block(pos);
        (self.rules).find_target(eye.to_array(), yaw, pitch, block_at)
    }

    /// What the hands do in the next input. The server looks for the block from where the player
    /// is before moving.
    fn act(&mut self, input: Input, hands: Hands) -> Option<Action> {
        let before = self.digging.take();
        match hands.storage {
            Some(StorageUse::Open(block)) => {
                let asked = self.prediction.last_number() + 1;
                let open = self.storage.take().filter(|open| open.block == block);
                let contents = open.and_then(|open| open.contents);
                self.storage = Some(Storage {
                    block,
                    asked,
                    contents,
                });
                self.closing = false;
                return Some(Action::OpenStorage(position(block)));
            }
            Some(StorageUse::Move(items)) => return Some(Action::MoveItems(items)),
            None => {}
        }
        if let Some(door) = hands.door {
            return Some(Action::TurnDoor(door));
        }
        if let Some(craft) = hands.craft {
            return Some(Action::Craft(craft));
        }
        // Another click while the player waits for the answer changes nothing.
        let is_asked = |land: &LandUse| self.asked.iter().any(|(_, asked)| asked == land);
        if let Some(land) = hands.land.filter(|land| !is_asked(land)) {
            self.asked.push((self.prediction.last_number() + 1, land));
            let position = |plot: PlotPos| PlotPosition {
                x: plot.x() as i32,
                z: plot.z() as i32,
            };
            return Some(match land {
                LandUse::Claim(plot) => Action::ClaimPlot(position(plot)),
                LandUse::GiveUp(plot) => Action::GiveUpPlot(position(plot)),
            });
        }
        // After what the player chose before closing it.
        if std::mem::take(&mut self.closing) {
            return Some(Action::CloseStorage(CloseStorage {}));
        }
        if hands == Hands::default() {
            return None;
        }
        let eye = self.movement.eye(self.prediction.body().position);
        let target = self.target(eye.into(), input.yaw, input.pitch);
        if let (Some(item), Some(place)) = (hands.place, target.and_then(|at| at.in_front())) {
            return Some(Action::Place(Place {
                item: item.into(),
                position: Some(position(place)),
            }));
        }
        if !hands.dig {
            return None;
        }
        // An animal keeps the player from digging what is behind it, also without its wool.
        let work = match self.target_animal(eye.into(), input.yaw, input.pitch) {
            Some(animal) => Work::Shear(animal),
            None => Work::Dig(target?.block),
        };
        self.work_steps(work)?;
        let first = self.prediction.last_number() + 1;
        let (action, place) = match work {
            Work::Dig(block) => (Action::Dig(position(block)), Some(block)),
            Work::Shear(animal) => (Action::Shear(animal), self.animals.place(animal)),
        };
        self.digging = before
            .filter(|digging| digging.work == work)
            .or(Some(Digging {
                work,
                first,
                refusal: None,
            }))
            // The server says why nothing happens.
            .filter(|_| place.is_some_and(|place| self.may_change(place)));
        Some(action)
    }

    fn tick(&mut self, playing: bool, input: Input, hands: Hands) {
        self.yaw = input.yaw as f32;
        let position = DVec3::from(self.prediction.body().position).as_vec3();
        // Missing land would stop the player here and not on the server, so wait for it.
        if !playing || !self.terrain.has_land_around(position) {
            self.prediction.rest();
            self.digging = None;
            return;
        }
        let action = self.act(input, hands);
        self.hear_digging();
        let space = |pos| (self.spaces).space(pos, |pos| self.terrain.block(pos));
        let before = *self.prediction.body();
        let number = self.prediction.tick(&self.movement, input, space);
        let after = *self.prediction.body();
        let ground = self.ground(&after);
        (self.noises).moved(&before, &after, |_| ground);
        if matches!(action, Some(Action::Craft(_))) && self.inventory.is_endless() {
            // The server has no news about it.
            self.noises.picked_up();
        }
        let expected = match action {
            Some(Action::Craft(Craft { recipe, .. })) => {
                let recipe = self.catalog.recipes().get(recipe as usize);
                recipe.map(|recipe| recipe.output.item.as_str())
            }
            Some(Action::MoveItems(items)) if !items.put_in => {
                (u16::try_from(items.item).ok()).and_then(|item| self.numbers.id(item))
            }
            _ => None,
        };
        if let Some(item) = expected {
            self.expected.insert(item.to_owned(), number);
        }
        // If the connection is gone, an event says so soon.
        let _ = (self.outbound).send(client_message::Message::Input(game_proto::Input {
            number,
            right: input.right,
            forward: input.forward,
            jump: input.jump,
            yaw: input.yaw,
            pitch: input.pitch,
            action,
            fly: (input.fly).map(|movement::Flight { up, fast }| Flight { up, fast }),
        }));
    }

    /// What a player stands on.
    fn ground(&self, player: &movement::Player) -> game_core::catalog::Material {
        let is_solid = |pos| self.spaces.is_solid(self.terrain.block(pos));
        let ground = noise::ground(DVec3::from(player.position).as_vec3(), is_solid);
        let block = ground.and_then(|pos| self.terrain.block(pos));
        noise::material(&self.catalog, &self.numbers, block)
    }

    /// The next input digs. Only the server decides when the block breaks, so there are no more
    /// hits after the last input that it needs.
    fn hear_digging(&mut self) {
        let Some(Digging { work, first, .. }) = self.digging else {
            return;
        };
        // After a refusal, the first one may still have to come.
        let next = self.prediction.last_number() + 1;
        let (Some(done), Some(steps)) = (next.checked_sub(first), self.work_steps(work)) else {
            return;
        };
        if done >= steps.into() {
            return;
        }
        match work {
            Work::Dig(block) => {
                let kind = self.terrain.block(block);
                let material = noise::material(&self.catalog, &self.numbers, kind);
                self.noises.dug(noise::middle(block), done, material);
            }
            Work::Shear(animal) => {
                if let Some(at) = self.animals.with_wool(animal, Instant::now()) {
                    self.noises.dug(at, done, noise::WOOL);
                }
            }
        }
    }

    /// What there was to hear since the last time.
    pub fn take_noises(&mut self) -> Vec<Noise> {
        self.noises.take()
    }

    /// The date and time in the world.
    pub fn clock(&self, now: Instant) -> WorldClock {
        self.clock.at(now)
    }

    /// Moves the legs of the other players on for a new frame.
    pub fn walk_others(&mut self, now: Instant) {
        let Self {
            others,
            terrain,
            spaces,
            ..
        } = self;
        let is_solid = |pos| spaces.is_solid(terrain.block(pos));
        others.walk(now, |feet| is_in_air(feet, is_solid));
    }

    /// The other players to draw and their names. Those whose name is not known yet are left
    /// out, because their look depends on it.
    pub fn others(&self, now: Instant) -> impl Iterator<Item = (Figure, &str)> {
        self.others.at(now).filter_map(|(other, walk)| {
            let look = PEOPLE.look(other.id, &self.names)?;
            let feet = self.on_slope(other.position);
            let figure = Figure::new(look, feet, other.yaw, walk);
            Some((figure, self.names[&other.id].as_str()))
        })
    }

    /// Where to draw a player with their feet here.
    fn on_slope(&self, feet: Vec3) -> Vec3 {
        on_slope(feet, |pos| {
            (self.spaces).space(pos, |pos| self.terrain.block(pos))
        })
    }
}

pub fn plot_place(plot: PlotPos) -> IVec2 {
    IVec2::new(plot.x() as i32, plot.z() as i32)
}

pub fn position(pos: BlockPos) -> BlockPosition {
    BlockPosition {
        x: pos.x() as i32,
        y: pos.y() as i32,
        z: pos.z() as i32,
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::path::Path;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use futures_util::{SinkExt, StreamExt};
    use game_core::catalog::{AIR, ITEMS};
    use game_core::chunk::Chunk;
    use game_core::position::LocalPos;
    use game_core::worldgen::{self, WorldGenerator};
    use game_core::{CHUNK_SIZE, PLOT_SIZE, WORLD_HEIGHT};
    use game_draw::Camera;
    use game_proto::{
        AllowPlayer, BlockPosition, ChangedBlock, ChangedBlocks, ChunkColumn, ItemFile, PlayerList,
        Pong, Positions, ServerMessage, Welcome, server_message,
    };
    use game_server::{ClockOptions, Config, Logins, WorldFile, built_in_items};
    use glam::Vec3Swizzles;
    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::task::{JoinHandle, JoinSet};
    use tokio::time::{sleep, timeout};
    use tokio_tungstenite::accept_async;
    use tokio_tungstenite::tungstenite::Message as Frame;

    use super::*;
    use crate::control::Controls;
    use crate::game::bar::Bar;
    use crate::game::notices::Notice;
    use crate::game::world::tests::{BUILDING, HERDS, MOVEMENT, item_files};
    use crate::login::Store;
    use crate::screens::icons::Icons;
    use crate::screens::land;
    use crate::screens::map::Map;
    use crate::screens::menu::Menu;
    use crate::screens::menu::tests::Page;
    use crate::screens::page::{self, Change, PageKeys};
    use crate::screens::start_page::StartPage;
    use crate::screens::storage;
    use crate::solo::Solo;
    use crate::sound::Sound;
    use prost::Message as _;

    mod slow_line;
    mod tls;

    const CLOCK: &str = include_str!("../../../../data/clock.toml");

    /// Half of the added round trip.
    const DELAY: Duration = Duration::from_millis(40);

    /// Longest time that taking in events may take, half of a frame.
    const MAX_RECEIVE_TIME: Duration = Duration::from_millis(8);

    async fn listen() -> (TcpListener, SocketAddr) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        (listener, address)
    }

    async fn start_server() -> SocketAddr {
        let (listener, address) = listen().await;
        tokio::spawn(game_server::serve(listener, Config::default()));
        address
    }

    /// What is between a player and the server, the same in both directions.
    #[derive(Clone, Copy)]
    struct Line {
        delay: Duration,
        /// The most that is added to the delay. It changes all the time, always in the same way.
        variation: Duration,
        /// `None` if there is no limit.
        bytes_per_second: Option<u32>,
    }

    impl Line {
        /// The most that one step of the line passes on, about one packet.
        const PACKET: usize = 1024;
        /// Packets that wait in the line, as in a router. After that, the sender has to wait.
        const WAITING: usize = 64;
    }

    /// Passes everything on to the server `DELAY` later, plus up to `variation`. Aborting it
    /// cuts all connections.
    fn start_relay(
        listener: TcpListener,
        server: SocketAddr,
        variation: Duration,
    ) -> JoinHandle<()> {
        let line = Line {
            delay: DELAY,
            variation,
            bytes_per_second: None,
        };
        start_line(listener, server, line)
    }

    /// Puts a line between the players who connect and the server. Aborting it cuts all
    /// connections.
    fn start_line(listener: TcpListener, server: SocketAddr, line: Line) -> JoinHandle<()> {
        tokio::spawn(async move {
            let mut connections = JoinSet::new();
            while let Ok((player, _)) = listener.accept().await {
                let server = TcpStream::connect(server).await.unwrap();
                player.set_nodelay(true).unwrap();
                server.set_nodelay(true).unwrap();
                let (from_player, to_player) = player.into_split();
                let (from_server, to_server) = server.into_split();
                connections.spawn(pass_on(from_player, to_server, line));
                connections.spawn(pass_on(from_server, to_player, line));
            }
        })
    }

    async fn pass_on(
        mut from: impl AsyncRead + Unpin,
        mut to: impl AsyncWrite + Unpin,
        line: Line,
    ) {
        let (size, places) = match line.bytes_per_second {
            Some(_) => (Line::PACKET, Line::WAITING),
            None => (64 * 1024, tokio::sync::Semaphore::MAX_PERMITS),
        };
        let (queue, mut waiting) = tokio::sync::mpsc::channel(places);
        let read = async move {
            let mut bytes = vec![0; size];
            // Any numbers that look random will do.
            let mut random = 1_u32;
            let mut free_at = tokio::time::Instant::now();
            while let Ok(count @ 1..) = from.read(&mut bytes).await {
                random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let extra = line.variation * (random >> 24) / 255;
                free_at = free_at.max(tokio::time::Instant::now());
                if let Some(speed) = line.bytes_per_second {
                    free_at += Duration::from_secs_f64(count as f64 / f64::from(speed));
                }
                let due = free_at + line.delay + extra;
                if queue.send((due, bytes[..count].to_vec())).await.is_err() {
                    return;
                }
            }
        };
        let write = async move {
            while let Some((due, bytes)) = waiting.recv().await {
                tokio::time::sleep_until(due).await;
                if to.write_all(&bytes).await.is_err() {
                    return;
                }
            }
        };
        tokio::join!(read, write);
    }

    fn join(address: SocketAddr, name: &str) -> Session {
        Session::new(
            format!("ws://{address}/play"),
            name.to_owned(),
            Login::None,
            false,
        )
        .unwrap()
    }

    /// Runs the session as the window does, until `done`.
    async fn play_until(session: &mut Session, what: &str, done: impl Fn(&Session) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !done(session) {
            assert!(Instant::now() < deadline, "not in time: {what}");
            session.receive();
            session.tick(Instant::now(), Input::default(), Hands::default());
            sleep(Duration::from_millis(5)).await;
        }
    }

    fn can_walk(session: &Session) -> bool {
        (session.game.as_ref()).is_some_and(|game| {
            let position = DVec3::from(game.prediction.body().position).as_vec3();
            session.message(Instant::now()).is_none() && game.terrain.has_land_around(position)
        })
    }

    fn title(session: &Session) -> String {
        (session.message(Instant::now())).map_or(String::new(), |message| message.title)
    }

    /// What happened during a walk.
    #[derive(Default, Debug)]
    struct Walk {
        /// The size of every correction, in blocks.
        corrections: Vec<f64>,
        ticks_in_air: u32,
        ticks_against_walls: u32,
    }

    impl Walk {
        fn largest_correction(&self) -> f64 {
            self.corrections.iter().copied().fold(0.0, f64::max)
        }

        /// Plays with the same input for a while.
        async fn go(&mut self, session: &mut Session, input: Input, time: Duration) {
            session.game.as_mut().unwrap().corrections.clear();
            let end = Instant::now() + time;
            while Instant::now() < end {
                session.receive();
                let game = session.game.as_mut().unwrap();
                self.corrections.append(&mut game.corrections);
                let ticked = session.tick(Instant::now(), input, Hands::default());
                assert_eq!(session.message(Instant::now()), None);

                let body = session.game.as_ref().unwrap().prediction.body();
                if ticked && input != Input::default() {
                    self.ticks_in_air += u32::from(!body.on_ground);
                    let blocked = body.velocity[0] == 0.0 || body.velocity[2] == 0.0;
                    self.ticks_against_walls += u32::from(blocked);
                }
                sleep(Duration::from_millis(5)).await;
            }
        }

        /// Walks in all directions, first against the hills and then jumping over them.
        async fn around(session: &mut Session) -> Self {
            let mut walk = Self::default();
            for turn in 0..8_u32 {
                let input = Input {
                    right: 0.5,
                    forward: 1.0,
                    jump: turn % 2 == 1,
                    yaw: 0.4 + f64::from(turn / 2) * std::f64::consts::FRAC_PI_2,
                    ..Input::default()
                };
                walk.go(session, input, Duration::from_millis(500)).await;
            }
            assert!(walk.ticks_in_air > 5, "{walk:?}");
            assert!(walk.ticks_against_walls > 5, "{walk:?}");
            assert!(walk.corrections.len() > 20, "{walk:?}");
            walk
        }

        /// Stands still until the server has handled everything before and both sides agree.
        async fn settle(session: &mut Session) {
            let sent = session.game.as_ref().unwrap().prediction.last_number();
            session.game.as_mut().unwrap().corrections.clear();
            let agree = |session: &Session| {
                let game = session.game.as_ref().unwrap();
                let body = game.prediction.body();
                let view = game.prediction.view(&session.clock, Instant::now());
                game.prediction.last_handled() > sent
                    && game.corrections.ends_with(&[0.0; 3])
                    && (body.on_ground, body.velocity) == (true, [0.0; 3])
                    && view == DVec3::from(body.position)
            };
            play_until(session, "both sides agreeing", agree).await;
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn varying_delay_and_wrong_predictions_settle_exactly() {
        let (listener, address) = listen().await;
        // Half in each direction.
        let variation = Duration::from_millis(10);
        start_relay(listener, start_server().await, variation);
        let mut session = join(address, "varying");
        play_until(&mut session, "land", can_walk).await;

        Walk::around(&mut session).await;
        Walk::settle(&mut session).await;

        // Now the client believes that it is somewhere else.
        let game = session.game.as_mut().unwrap();
        game.prediction.misplace(DVec3::new(0.7, 1.5, -0.4));
        game.take_noises();
        let mut walk = Walk::default();
        let still = Input::default();
        walk.go(&mut session, still, Duration::from_millis(300))
            .await;
        assert!(walk.largest_correction() > 0.1, "{walk:?}");
        // The correction put it on the ground, which can be heard.
        assert!(!session.game_mut().unwrap().take_noises().is_empty());
        Walk::settle(&mut session).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn two_players_see_each_other() {
        let server = start_server().await;
        let mut ann = join(server, "Ann");
        let mut ben = join(server, "Ben");

        let sees = |session: &Session, name| {
            (session.game.as_ref())
                .is_some_and(|game| game.others(Instant::now()).any(|(_, seen)| seen == name))
        };
        play_until(&mut ann, "Ben", |ann| sees(ann, "Ben")).await;
        play_until(&mut ben, "Ann", |ben| sees(ben, "Ann")).await;
        drop(ben);
        play_until(&mut ann, "Ben leaving", |ann| !sees(ann, "Ben")).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn others_walk_and_jump_without_a_sound() {
        let server = start_server().await;
        let mut ann = join(server, "Ann");
        let mut ben = join(server, "Ben");
        play_until(&mut ann, "land", can_walk).await;
        play_until(&mut ben, "land", can_walk).await;
        ann.game_mut().unwrap().take_noises();

        let feet = |ann: &mut Session, now| {
            let game = ann.game_mut().unwrap();
            game.walk_others(now);
            game.others(now).next().map(|(figure, _)| figure.feet)
        };
        let start = Instant::now();
        let mut last = None;
        // How far Ann sees Ben walk, and up.
        let (mut way, mut up) = (0.0, 0.0);
        while way < 6.0 || up < 1.0 {
            assert!(start.elapsed() < Duration::from_secs(20), "{way} {up}");
            // In circles, so that no hill stops Ben for long.
            let input = Input {
                forward: 1.0,
                jump: start.elapsed().as_secs() % 2 == 1,
                yaw: start.elapsed().as_secs_f64(),
                ..Input::default()
            };
            ben.receive();
            ben.tick(Instant::now(), input, Hands::default());
            ann.receive();
            let now = Instant::now();
            ann.tick(now, Input::default(), Hands::default());
            let seen = feet(&mut ann, now);
            if let (Some(from), Some(to)) = (last, seen) {
                let moved: Vec3 = to - from;
                way += moved.with_y(0.0).length();
                up += moved.y.max(0.0);
            }
            last = seen;
            assert_eq!(ann.game_mut().unwrap().take_noises(), []);
            sleep(Duration::from_millis(5)).await;
        }
        // Ben hears himself.
        assert!(!ben.game_mut().unwrap().take_noises().is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_position_follows_the_player() {
        let mut session = join(start_server().await, "Player");
        let position = session.position();
        play_until(&mut session, "land", can_walk).await;
        let has_position = |_: &Session| position.borrow().is_some();
        play_until(&mut session, "a position", has_position).await;
        let start = position.borrow().unwrap();

        let input = Input {
            forward: 1.0,
            jump: true,
            yaw: 0.4,
            ..Input::default()
        };
        let mut walk = Walk::default();
        walk.go(&mut session, input, Duration::from_secs(1)).await;
        Walk::settle(&mut session).await;

        let [x, _, z] = session.game.as_ref().unwrap().prediction.body().position;
        let now = DVec2::new(x, z);
        assert!(now.distance(start) > 1.0, "from {start} to {now}");
        assert_eq!(*position.borrow(), Some(now));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn people_walk_around_in_a_solo_world() {
        let solo = Solo::start(None, None, ClockOptions::default(), false).unwrap();
        let url = solo.url.clone();
        // One of the names that they would use.
        let mut session =
            Session::new(url.clone(), " Fern ".to_owned(), Login::None, false).unwrap();
        crate::strollers::start(url, session.position(), " Fern ", 3).unwrap();

        let positions = |session: &Session| -> HashMap<String, Vec3> {
            let others = session
                .game
                .iter()
                .flat_map(|game| game.others(Instant::now()));
            others
                .map(|(figure, name)| (name.to_owned(), figure.feet))
                .collect()
        };
        let all_here = |session: &Session| positions(session).len() == 3;
        play_until(&mut session, "three people", all_here).await;

        let before = positions(&session);
        assert!(!before.contains_key("Fern"), "{before:?}");
        play_until(&mut session, "everyone walking", |session| {
            let now = positions(session);
            before
                .iter()
                .all(|(name, at)| now[name].distance(*at) > 1.0)
        })
        .await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn people_go_to_where_the_player_is_even_out_of_sight() {
        let server = start_server().await;
        let mut session = join(server, "Player");
        let has_position = |session: &Session| session.position().borrow().is_some();
        play_until(&mut session, "a position", has_position).await;
        let start = session.position().borrow().unwrap();
        let eyes = session.eyes(Instant::now()).unwrap().as_dvec3();
        assert!(start.distance(DVec2::new(eyes.x, eyes.z)) < 0.01);

        // They believe this and not what the server shows them.
        let told = watch::Sender::new(Some(start + DVec2::new(400.0, 0.0)));
        crate::strollers::start(format!("ws://{server}/play"), told.subscribe(), "Player", 2)
            .unwrap();
        // Farther than anyone strolls around the real player.
        let on_the_way = |session: &Session| {
            let others = (session.game.iter()).flat_map(|game| game.others(Instant::now()));
            let far = others.filter(|(figure, _)| f64::from(figure.feet.x) > start.x + 25.0);
            far.count() == 2
        };
        play_until(&mut session, "both on the way", on_the_way).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn strollers_who_lose_the_connection_join_again() {
        let server = start_server().await;
        let (listener, address) = listen().await;
        let relay = start_relay(listener, server, Duration::ZERO);
        let mut session = join(server, "Player");
        let url = format!("ws://{address}/play");
        crate::strollers::start(url, session.position(), "Player", 2).unwrap();
        let seen = |session: &Session| {
            (session.game.as_ref()).map_or(0, |game| game.others(Instant::now()).count())
        };
        play_until(&mut session, "two people", |session| seen(session) == 2).await;

        relay.abort();
        play_until(&mut session, "both leaving", |session| seen(session) == 0).await;
        assert_eq!(session.message(Instant::now()), None);

        let listener = TcpListener::bind(address).await.unwrap();
        start_relay(listener, server, Duration::ZERO);
        play_until(&mut session, "both back", |session| seen(session) == 2).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_solo_world_is_the_same_as_on_a_server() {
        const SEED: u64 = 2;
        let (listener, address) = listen().await;
        let config = Config {
            seed: SEED,
            ..Config::default()
        };
        tokio::spawn(game_server::serve(listener, config));
        let mut online = join(address, "online");
        let world = Solo::start(None, Some(SEED), ClockOptions::default(), false).unwrap();
        let mut solo =
            Session::new(world.url.clone(), "solo".to_owned(), Login::None, false).unwrap();

        play_until(&mut online, "land", can_walk).await;
        play_until(&mut solo, "land in the solo world", can_walk).await;

        let blocks = |session: &Session| {
            let terrain = &session.game.as_ref().unwrap().terrain;
            let start = session.eyes(Instant::now()).unwrap().floor().as_ivec3();
            let around = (-8..8).flat_map(|x| (-8..8).map(move |z| (x, z)));
            around
                .flat_map(|(x, z)| (0..WORLD_HEIGHT as i32).map(move |y| (x, y, z)))
                .map(|(x, y, z)| BlockPos::new(start.x + x, y, start.z + z).unwrap())
                .map(|pos| terrain.block(pos).unwrap())
                .collect::<Vec<_>>()
        };
        assert!(blocks(&solo) == blocks(&online));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn everyone_sees_the_same_sun_also_after_joining_again() {
        // Fast enough that any mistake shows.
        let clock = ClockOptions {
            day_length: Some(60.0),
            year_length: Some(600.0),
            start_date: Some("06-21".parse().unwrap()),
        };
        let (listener, server) = listen().await;
        let config = Config {
            clock,
            ..Config::default()
        };
        tokio::spawn(game_server::serve(listener, config));
        let (listener, address) = listen().await;
        let relay = start_relay(listener, server, Duration::ZERO);
        let has_joined = |session: &Session| session.game.is_some();
        let sun = |session: &Session, now| {
            let clock = session.game.as_ref().unwrap().clock(now);
            DVec3::from(clock.sun())
        };
        // At 60 seconds a day, the sun moves by about 0.1 a second.
        let assert_same = |a: &Session, b: &Session| {
            let now = Instant::now();
            let apart = sun(a, now).distance(sun(b, now));
            assert!(apart < 0.03, "{apart}");
        };

        let mut early = join(server, "early");
        play_until(&mut early, "the first welcome", has_joined).await;
        let start = sun(&early, Instant::now());
        sleep(Duration::from_secs(1)).await;
        let mut late = join(address, "late");
        play_until(&mut late, "the second welcome", has_joined).await;
        assert!(sun(&early, Instant::now()).distance(start) > 0.05);
        assert_same(&early, &late);

        relay.abort();
        let lost = |session: &Session| title(session) == "Connection lost";
        play_until(&mut late, "losing the connection", lost).await;
        // The sun goes on.
        assert_same(&early, &late);
        let listener = TcpListener::bind(address).await.unwrap();
        start_relay(listener, server, Duration::ZERO);
        late.game = None;
        play_until(&mut late, "joining again", has_joined).await;
        assert_same(&early, &late);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_sun_is_right_again_after_the_computer_slept() {
        let server = start_server().await;
        let (mut awake, mut asleep) = (join(server, "awake"), join(server, "asleep"));
        let has_joined = |session: &Session| session.game.is_some();
        play_until(&mut awake, "the first welcome", has_joined).await;
        play_until(&mut asleep, "the second welcome", has_joined).await;

        // As if the timer had stood still for an hour.
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let settings = game_core::clock::Settings::parse(CLOCK).unwrap();
        let game = asleep.game.as_mut().unwrap();
        game.clock.clock = settings.real_clock(now.as_secs_f64() - 3600.0);

        let right = |session: &Session| {
            let clock = |session: &Session| session.game.as_ref().unwrap().clock(Instant::now());
            clock(session).seconds_ahead_of(&clock(&awake)).abs() < 0.5
        };
        assert!(!right(&asleep));
        play_until(&mut asleep, "a newer clock", right).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_bad_clock_after_the_welcome_ends_the_connection() {
        let bad = server_message::Message::Positions(Positions {
            position: Some(Default::default()),
            velocity: Some(Default::default()),
            clock: Some(Default::default()),
            ..Default::default()
        });
        let (address, _) = start_fake_server(vec![positions(0), bad], None).await;
        let mut session = join(address, "misled");

        let lost = |session: &Session| title(session) == "Connection lost";
        play_until(&mut session, "losing the connection", lost).await;

        let lines = (session.message(Instant::now()).unwrap().lines).join("\n");
        assert!(lines.contains("the length of a day"), "{lines}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_solo_world_has_the_clock_that_was_asked_for() {
        let start_date = "12-21".parse().unwrap();
        let options = ClockOptions {
            day_length: Some(3600.0),
            year_length: None,
            start_date: Some(start_date),
        };
        let solo = Solo::start(None, None, options, false).unwrap();
        let url = solo.url.clone();
        let mut session = Session::new(url, "solo".to_owned(), Login::None, false).unwrap();
        play_until(&mut session, "the welcome", |session| {
            session.game.is_some()
        })
        .await;

        let clock = session.game.unwrap().clock(Instant::now());
        assert_eq!((clock.day_length, clock.date()), (3600.0, start_date));
        assert!(clock.is_test());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_lost_connection_is_shown_and_joined_again() {
        let server = start_server().await;
        let (listener, address) = listen().await;
        let relay = start_relay(listener, server, Duration::ZERO);
        let mut session = join(address, "loser");
        play_until(&mut session, "land", can_walk).await;

        relay.abort();
        let lost = |session: &Session| title(session) == "Connection lost";
        play_until(&mut session, "losing the connection", lost).await;
        // The last view stays.
        assert!(session.eyes(Instant::now()).is_some());

        let listener = TcpListener::bind(address).await.unwrap();
        start_relay(listener, server, Duration::ZERO);
        play_until(&mut session, "joining again", can_walk).await;
        let mut walk = Walk::default();
        let forward = Input {
            forward: 1.0,
            ..Input::default()
        };
        walk.go(&mut session, forward, Duration::from_millis(500))
            .await;
        assert_ne!(session.game.unwrap().prediction.body().velocity, [0.0; 3]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_player_sees_why_and_does_not_retry() {
        let mut session = join(start_server().await, "a name that is much too long");

        let refused = |session: &Session| title(session) == "The server did not let you in";
        play_until(&mut session, "the refusal", refused).await;

        let message = session.message(Instant::now()).unwrap();
        assert_eq!(message.lines[0], "the name must have 1 to 24 characters");
        let ended = timeout(Duration::from_secs(5), session.events.recv()).await;
        assert!(matches!(ended, Ok(None)));

        // Advice only where it helps.
        for (reason, lines) in [
            ("this name is taken", 2),
            ("This server is newer than your game.", 1),
        ] {
            let problem = Problem::Refused(reason.to_owned());
            session.status = Status::Disconnected {
                problem,
                retry_at: None,
            };
            let message = session.message(Instant::now()).unwrap();
            assert_eq!(message.lines.len(), lines, "{message:?}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_invite_code_gives_a_login_that_is_kept() {
        let folder = tempfile::TempDir::new().unwrap();
        let world = folder.path().join("world.db");
        let file = WorldFile::open(&world, None).unwrap();
        let mut logins = Logins::open(&world).unwrap();
        let code = logins.invite(None).unwrap();
        let (listener, server) = listen().await;
        let config = Config {
            world: Some(file),
            logins: Some(logins),
            ..Config::default()
        };
        tokio::spawn(game_server::serve(listener, config));
        let (listener, address) = listen().await;
        let relay = start_relay(listener, server, Duration::ZERO);
        let url = format!("ws://{address}/play");
        let store = Store::new(folder.path(), &url);
        let start = |login| Session::new(url.clone(), "Ann".to_owned(), login, false).unwrap();
        let playing = |session: &Session| matches!(session.status, Status::Playing);

        let mut session = start(Login::None);
        let refused = |session: &Session| title(session) == "The server did not let you in";
        play_until(&mut session, "the refusal", refused).await;
        let message = session.message(Instant::now()).unwrap();
        assert!(message.lines[1].contains("--invite"), "{message:?}");

        let mut session = start(Login::Code { code, store });
        play_until(&mut session, "the game", playing).await;
        relay.abort();
        play_until(&mut session, "the lost connection", |session| {
            !playing(session)
        })
        .await;
        let listener = TcpListener::bind(address).await.unwrap();
        start_relay(listener, server, Duration::ZERO);
        // The code no longer works.
        play_until(&mut session, "the game again", playing).await;

        let (name, token) = Store::new(folder.path(), &url).read().unwrap().unwrap();
        assert_eq!(name, "Ann");
        let mut later = start(Login::Token(token));
        play_until(&mut later, "the game with the token", playing).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn another_program_on_the_port_is_no_game_server() {
        let (listener, address) = listen().await;
        // Like AirPlay on a Mac.
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let _ = stream.read(&mut [0; 4096]).await;
                let answer = b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n";
                let _ = stream.write_all(answer).await;
            }
        });
        let mut session = join(address, "early");

        let missing = |session: &Session| title(session).starts_with("No game server answers");
        play_until(&mut session, "the explanation", missing).await;

        let lines = (session.message(Instant::now()).unwrap().lines).join("\n");
        for part in [
            "cargo serve --no-login",
            "--server <url>",
            "403",
            "Trying again in 1 s",
        ] {
            assert!(lines.contains(part), "{lines}");
        }
    }

    fn welcome() -> server_message::Message {
        server_message::Message::Welcome(Welcome {
            spawn: Some(Default::default()),
            clock: Some(game_proto::Clock {
                year_length: 600.0,
                day_length: 10.0,
                ..Default::default()
            }),
            items: item_files(),
            movement: MOVEMENT.to_owned(),
            building: BUILDING.to_owned(),
            herds: HERDS.to_owned(),
            start: Some(Default::default()),
            item_numbers: [(1, "thing".to_owned())].into(),
            yaw: 1.0,
            pitch: 0.5,
            ..Default::default()
        })
    }

    fn frame(message: server_message::Message) -> Frame {
        let message = ServerMessage {
            message: Some(message),
        };
        Frame::Binary(message.encode_to_vec().into())
    }

    /// Welcomes one player, sends `first`, and then `flood` again and again, if any. The
    /// task ends when the player is gone.
    async fn start_fake_server(
        first: Vec<server_message::Message>,
        flood: Option<server_message::Message>,
    ) -> (SocketAddr, JoinHandle<()>) {
        let (listener, address) = listen().await;
        let task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            // Later attempts to join fail at once.
            drop(listener);
            let (mut to_player, mut from_player) = accept_async(stream).await.unwrap().split();
            for message in [welcome()].into_iter().chain(first) {
                to_player.send(frame(message)).await.unwrap();
            }
            let flooding = async {
                match flood.map(frame) {
                    Some(flood) => while to_player.send(flood.clone()).await.is_ok() {},
                    None => std::future::pending().await,
                }
            };
            let reading = async { while let Some(Ok(_)) = from_player.next().await {} };
            tokio::select! {
                () = flooding => {}
                () = reading => {}
            }
        });
        (address, task)
    }

    /// The land around the start of the fake server, which is all air.
    fn land() -> Vec<server_message::Message> {
        let column = |(x, z)| {
            server_message::Message::ChunkColumn(ChunkColumn {
                x,
                z,
                chunks: vec![Chunk::default().encode(); 4],
            })
        };
        [(0, 0), (1, 0), (0, 1), (1, 1)].map(column).into()
    }

    fn positions(others: usize) -> server_message::Message {
        server_message::Message::Positions(Positions {
            position: Some(Default::default()),
            velocity: Some(Default::default()),
            others: vec![Default::default(); others],
            ..Default::default()
        })
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn changed_blocks_and_the_inventory_arrive_in_the_game() {
        let block = |x, block| ChangedBlock {
            position: Some(BlockPosition { x, y: 2, z: 3 }),
            block,
        };
        let changed = server_message::Message::ChangedBlocks(ChangedBlocks {
            blocks: vec![block(1, 1), block(2, 1), block(1, 0)],
        });
        let inventory = |count| {
            server_message::Message::Inventory(game_proto::Inventory {
                items: [(1, count)].into(),
            })
        };
        let messages = [land(), vec![inventory(5), changed, inventory(6)]].concat();
        let (address, _) = start_fake_server(messages, None).await;
        let mut session = join(address, "builder");

        let count = |session: &Session| {
            let inventory = session.game.as_ref().map(|game| &game.inventory);
            inventory.map_or(0, |inventory| inventory.count("thing"))
        };
        play_until(&mut session, "the inventory", |session| count(session) == 6).await;

        let terrain = &session.game.as_ref().unwrap().terrain;
        let at = |x| terrain.block(BlockPos::new(x, 2, 3).unwrap());
        assert_eq!([at(1), at(2), at(3)], [Some(0), Some(1), Some(0)]);
    }

    /// Plays with the same input until `done`, and returns how long that took and the longest way
    /// that the view moved in a hundredth of a second.
    async fn hold(
        session: &mut Session,
        input: Input,
        hands: Hands,
        done: impl Fn(&Session) -> bool,
    ) -> (Duration, f64) {
        let start = Instant::now();
        let feet = |session: &Session, now| {
            let game = session.game.as_ref().unwrap();
            game.prediction.view(&session.clock, now)
        };
        let (mut last, mut last_at) = (feet(session, start), start);
        let mut fastest = 0.0_f64;
        let mut hands = hands;
        while !done(session) {
            assert!(start.elapsed() < Duration::from_secs(20), "not in time");
            session.receive();
            let now = Instant::now();
            if session.tick(now, input, hands) {
                (hands.place, hands.craft, hands.storage) = (None, None, None);
            }
            let there = feet(session, now);
            let hundredths = (now - last_at).as_secs_f64() / 0.01;
            fastest = fastest.max(there.distance(last) / hundredths.max(1.0));
            (last, last_at) = (there, now);
            sleep(Duration::from_millis(5)).await;
        }
        (start.elapsed(), fastest)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_player_digs_down_and_builds_up_again() {
        let (listener, address) = listen().await;
        start_relay(listener, start_server().await, Duration::from_millis(10));
        let mut session = join(address, "digger");
        play_until(&mut session, "land", can_walk).await;
        Walk::settle(&mut session).await;

        let down = Input {
            pitch: -1.5,
            ..Input::default()
        };
        let looks_at = |session: &Session| {
            let game = session.game.as_ref().unwrap();
            let eye = game.movement.eye(game.prediction.body().position);
            game.target(eye.into(), down.yaw, down.pitch).unwrap().block
        };
        let total = |session: &Session| session.game.as_ref().unwrap().inventory.total();
        let ground = looks_at(&session);
        let block = |session: &Session| session.game.as_ref().unwrap().terrain.block(ground);
        let kind = block(&session);
        let seconds = {
            let game = session.game.as_ref().unwrap();
            f64::from(game.dig_steps(ground).unwrap()) * 0.05
        };

        let dig = Hands {
            dig: true,
            ..Hands::default()
        };
        let take = |session: &mut Session| session.game_mut().unwrap().take_noises();
        let material = {
            let game = session.game.as_ref().unwrap();
            noise::material(&game.catalog, &game.numbers, kind)
        };
        let at = |pos: BlockPos| Some(glam::UVec3::new(pos.x(), pos.y(), pos.z()).as_vec3() + 0.5);
        let hit = Noise {
            at: at(ground),
            ..Noise::own(Sound::Hit(material))
        };
        take(&mut session);
        let half = |session: &Session| {
            let digging = session.digging(Instant::now());
            digging.is_some_and(|(at, part)| at == Work::Dig(ground) && part > 0.5)
        };
        hold(&mut session, down, dig, half).await;
        assert_eq!(block(&session), kind);
        assert_eq!(take(&mut session), [hit, hit]);
        // Letting go starts again.
        hold(&mut session, down, Hands::default(), |session| {
            session.digging(Instant::now()).is_none()
        })
        .await;
        // What the block gives arrives in a message of its own.
        let gone = |session: &Session| block(session) == Some(AIR) && total(session) > 0;
        let (time, fastest) = hold(&mut session, down, dig, gone).await;
        let time = time.as_secs_f64();
        assert!(
            (seconds..seconds + 0.6).contains(&time),
            "{time} of {seconds}"
        );
        assert!(fastest < 0.2, "{fastest}");
        assert_eq!(total(&session), 1);
        // No more hits while the last input is on its way to the server and back.
        let broken = Noise {
            sound: Sound::Break(material),
            ..hit
        };
        let picked_up = Noise::own(Sound::PickUp);
        // By then, the player can have hit the next block or landed.
        let (heard, mut later): (Vec<_>, Vec<_>) = (take(&mut session).into_iter())
            .partition(|noise| noise.at == hit.at || *noise == picked_up);
        assert_eq!(heard, [hit, hit, broken, picked_up]);
        let game = session.game.as_ref().unwrap();
        let (item, _) = game.inventory.counts().next().unwrap();
        let gained = Notice::Gained { item, count: 1 };
        assert_eq!(notices(&session, Instant::now()), [gained]);

        // The player falls into the hole without a jump of the view.
        let landed = |session: &Session| {
            let body = *session.game.as_ref().unwrap().prediction.body();
            body.on_ground && body.position[1] < f64::from(ground.y()) + 0.01
        };
        let (_, fastest) = hold(&mut session, down, Hands::default(), landed).await;
        assert!(fastest < 0.2, "{fastest}");
        Walk::settle(&mut session).await;
        later.retain(|noise| noise.at.is_none());
        later.extend(take(&mut session));
        let [landing] = later[..] else {
            panic!("not one sound");
        };
        assert!(matches!(landing.sound, Sound::Step(_)), "{landing:?}");

        // Places the block on the ground outside of the hole.
        let ahead = Input {
            pitch: -0.3,
            ..Input::default()
        };
        let game = session.game.as_ref().unwrap();
        let (id, _) = game.inventory.counts().next().unwrap();
        let item = game.numbers.number(id).unwrap();
        let eye = game.movement.eye(game.prediction.body().position);
        let target = game.target(eye.into(), ahead.yaw, ahead.pitch);
        let place = target.and_then(|target| target.in_front()).unwrap();
        let hands = Hands {
            place: Some(item),
            ..Hands::default()
        };
        let placed = |session: &Session| {
            let game = session.game.as_ref().unwrap();
            game.terrain.block(place) == Some(item) && game.inventory.total() == 0
        };
        assert!(!placed(&session));
        hold(&mut session, ahead, hands, placed).await;
        let game = session.game.as_ref().unwrap();
        let material = noise::material(&game.catalog, &game.numbers, Some(item));
        let sound = Sound::Place(material);
        let at = at(place);
        assert_eq!(
            take(&mut session),
            [Noise {
                at,
                ..Noise::own(sound)
            }]
        );
    }

    fn notices(session: &Session, now: Instant) -> Vec<Notice<'_>> {
        let notices = &session.game.as_ref().unwrap().notices;
        notices.shown(now).map(|(notice, _)| notice).collect()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_new_item_in_the_data_can_be_found_in_the_menu_crafted_and_placed() {
        let folder = tempfile::TempDir::new().unwrap();
        let world = folder.path().join("test.world");
        let (address, stop) = start_saving_server(&world).await;
        let mut session = join(address, "maker");
        play_until(&mut session, "land", can_walk).await;
        Walk::settle(&mut session).await;
        let game = session.game.as_ref().unwrap();
        let raw = game.catalog.items().iter().find(|item| item.raw).unwrap();
        let raw = raw.id.clone();
        let (icons, mut bar) = (Icons::not_drawn(&game.catalog), Bar::default());
        let mut pages = [PageKeys::Other, PageKeys::Inventory]
            .map(|keys| page::Page::new(keys, game, &icons, &bar));
        for page in &mut pages {
            match page {
                page::Page::Crafting(menu) => menu.search = "new thing".to_owned(),
                page::Page::Inventory(page) => page.search = "new thing".to_owned(),
                page::Page::Storage(_) | page::Page::Land(_) => {
                    unreachable!("it was not opened")
                }
            }
        }
        drop(session);
        stop().await;

        // Only the data changes. The world and the client stay the same.
        let file = rusqlite::Connection::open(&world).unwrap();
        let give = "INSERT INTO inventories SELECT 'maker', number, 7 FROM items WHERE id = ?";
        assert_eq!(file.execute(give, [&raw]).unwrap(), 1);
        file.close().unwrap();
        let mut items = built_in_items();
        let text = format!(
            "name = \"Brand new thing\"\ncategory = \"surprises\"\n\
             block = {{ solid = true, dig = {{ seconds = 0.5 }} }}\n\
             [[recipe]]\ncount = 3\ninputs = {{ {raw} = 2 }}"
        );
        items.push(("brand_new".to_owned(), text));
        let file = WorldFile::open_with_items(&world, None, items).unwrap();
        let (address, stop) = start_server_with(file).await;
        let mut session = join(address, "maker");
        play_until(&mut session, "land", can_walk).await;
        Walk::settle(&mut session).await;

        // The pages that were open show the new game, with the same search.
        let game = session.game.as_mut().unwrap();
        let icons = Icons::not_drawn(&game.catalog);
        let [mut crafting, mut inventory] = pages.map(|mut page| {
            page.restart(game, &icons, &bar);
            Page::of(page)
        });
        assert!(crafting.has("Brand new thing"));
        assert!(inventory.has("No matches"));
        // What was chosen in the game before does not happen in the new one.
        crafting.click("Craft 3");
        crafting.page.restart(game, &icons, &bar);
        let mut hands = Hands::default();
        crafting.page.choose(&mut hands);
        assert_eq!(hands, Hands::default());
        let page::Page::Inventory(page) = &mut inventory.page else {
            unreachable!("it was one before");
        };
        page.press(4);
        inventory.page.restart(game, &icons, &bar);
        let mut page = Some(inventory.page);
        let mut follow = |page: &mut _| {
            page::follow(page, game, &icons, &mut bar, &mut Controls::default());
            bar.chosen()
        };
        assert_eq!(follow(&mut page), 0);
        if let Some(page::Page::Inventory(page)) = &mut page {
            page.press(4);
        }
        assert_eq!(follow(&mut page), 4);

        let choose = |session: &Session, button: &str| {
            let game = session.game.as_ref().unwrap();
            let mut page = Page::new(&game.catalog, &game.inventory, "new thing");
            let texts = page.texts();
            for text in ["Surprises", "Brand new thing"] {
                assert!(texts.iter().any(|(shown, _)| shown == text), "{texts:?}");
            }
            page.click(button);
            let mut hands = Hands::default();
            page.page.choose(&mut hands);
            hands
        };
        let counts = |session: &Session| {
            let inventory = &session.game.as_ref().unwrap().inventory;
            [&raw, "brand_new"].map(|id| inventory.count(id))
        };
        assert_eq!(counts(&session), [7, 0]);
        session.game_mut().unwrap().take_noises();
        // One click counts once, even if several ticks are due.
        let hands = choose(&session, "Craft 3");
        sleep(Duration::from_millis(200)).await;
        assert!(session.tick(Instant::now(), Input::default(), hands));
        Walk::settle(&mut session).await;
        assert_eq!(counts(&session), [5, 3]);

        let hands = choose(&session, "Craft 6");
        let is_done = |session: &Session| counts(session) != [5, 3];
        hold(&mut session, Input::default(), hands, is_done).await;
        assert_eq!(counts(&session), [1, 9]);
        Walk::settle(&mut session).await;
        // Each time there is one sound, and no message, because the menu shows it.
        let sound = Noise::own(Sound::PickUp);
        let game = session.game_mut().unwrap();
        assert_eq!(game.take_noises(), [sound, sound]);
        assert_eq!(notices(&session, Instant::now()), []);
        let game = session.game.as_ref().unwrap();
        // From now on, picking it up is told.
        assert!(game.expected.is_empty());

        let ahead = Input {
            pitch: -0.5,
            ..Input::default()
        };
        let eye = game.movement.eye(game.prediction.body().position);
        let target = game.target(eye.into(), ahead.yaw, ahead.pitch);
        let place = target.and_then(|target| target.in_front()).unwrap();
        let number = game.numbers.number("brand_new");
        let hands = Hands {
            place: number,
            ..Hands::default()
        };
        let placed = |session: &Session| {
            let terrain = &session.game.as_ref().unwrap().terrain;
            terrain.block(place) == number && counts(session) == [1, 8]
        };
        hold(&mut session, ahead, hands, placed).await;
        drop(session);
        stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_solo_player_builds_with_everything() {
        let folder = tempfile::TempDir::new().unwrap();
        let page = StartPage::new(folder.path().to_owned());
        let mut alone = page.play_alone().unwrap();
        let session = &mut alone.session;
        play_until(session, "land", can_walk).await;
        Walk::settle(session).await;
        let down = Input {
            pitch: -1.5,
            ..Input::default()
        };
        let game = session.game.as_mut().unwrap();
        assert!(game.inventory.is_endless());
        // It can be heard, although nothing changes.
        game.take_noises();
        let craft = Some(Craft {
            recipe: 0,
            times: 1,
        });
        let hands = Hands {
            craft,
            ..Hands::default()
        };
        game.tick(true, down, hands);
        let heard = game.take_noises();
        assert!(heard.contains(&Noise::own(Sound::PickUp)));

        let eye = session.eyes(Instant::now()).unwrap().as_dvec3();
        let game = session.game.as_ref().unwrap();
        let ahead = Input {
            pitch: -0.5,
            ..down
        };
        let target = game.target(eye, ahead.yaw, ahead.pitch).unwrap();
        let there = target.in_front().unwrap();
        let is = |id: Option<&str>| {
            let block = id.map_or(AIR, |id| game.numbers.number(id).unwrap());
            move |session: &Session| {
                session.game.as_ref().unwrap().terrain.block(there) == Some(block)
            }
        };
        let (is_gone, is_placed) = (is(None), is(Some("glass")));
        let place = Hands {
            place: game.numbers.number("glass"),
            ..Hands::default()
        };
        hold(session, ahead, place, is_placed).await;
        hold(session, ahead, DIG, is_gone).await;
        assert!(session.game.as_ref().unwrap().inventory.is_endless());
    }

    /// Joins a solo world, with the usual delay in between.
    async fn join_solo() -> (Solo, Session) {
        let solo = Solo::start(None, None, ClockOptions::default(), false).unwrap();
        let server = solo.url.strip_prefix("ws://").unwrap();
        let server = server.strip_suffix("/play").unwrap().parse().unwrap();
        let (listener, address) = listen().await;
        start_relay(listener, server, Duration::from_millis(10));
        let mut session = join(address, "flyer");
        play_until(&mut session, "land", can_walk).await;
        Walk::settle(&mut session).await;
        (solo, session)
    }

    const DIG: Hands = Hands {
        dig: true,
        place: None,
        craft: None,
        storage: None,
        door: None,
        land: None,
    };

    #[tokio::test(flavor = "multi_thread")]
    async fn a_flight_needs_no_corrections_and_waits_for_land() {
        let (_solo, mut session) = join_solo().await;
        let start = session.eyes(Instant::now()).unwrap();
        let fly = |forward, up| Input {
            forward,
            yaw: std::f64::consts::FRAC_PI_2,
            fly: Some(movement::Flight { up, fast: true }),
            ..Input::default()
        };
        session.game_mut().unwrap().take_noises();
        let mut flight = Walk::default();
        (flight.go(&mut session, fly(0.0, 1.0), Duration::from_secs(2))).await;

        // The server hears nothing for longer than it lets a player on foot wait.
        let game = session.game.as_mut().unwrap();
        let position = DVec3::from(game.prediction.body().position).as_vec3();
        let column = (position / CHUNK_SIZE as f32).floor().as_ivec3();
        let column = glam::IVec2::new(column.x, column.z);
        let chunks = (0..WORLD_HEIGHT / CHUNK_SIZE).map(|_| Chunk::filled(AIR));
        let chunks: Vec<_> = chunks.collect();
        game.terrain.remove(column);
        let number = game.prediction.last_number();
        (flight.go(&mut session, fly(1.0, 0.0), Duration::from_secs(1))).await;
        let game = session.game.as_mut().unwrap();
        assert_eq!(game.prediction.last_number(), number);
        game.terrain.insert(column, chunks);

        let deadline = Instant::now() + Duration::from_secs(20);
        while session.eyes(Instant::now()).unwrap().x < start.x + 100.0 {
            assert!(Instant::now() < deadline, "{flight:?}");
            (flight.go(&mut session, fly(1.0, 0.0), Duration::from_millis(500))).await;
        }
        // Down to the ground, and against it.
        (flight.go(&mut session, fly(1.0, -1.0), Duration::from_secs(4))).await;
        assert!(flight.corrections.len() > 40);
        assert_eq!(flight.largest_correction(), 0.0, "{flight:?}");
        assert_eq!(session.game_mut().unwrap().take_noises(), []);
    }

    /// A server that saves the world, and what stops it and waits until it is saved.
    async fn start_saving_server(world: &Path) -> (SocketAddr, impl AsyncFnOnce()) {
        start_server_with(WorldFile::open(world, None).unwrap()).await
    }

    async fn start_server_with(world: WorldFile) -> (SocketAddr, impl AsyncFnOnce()) {
        let (listener, address) = listen().await;
        let config = Config {
            world: Some(world),
            ..Config::default()
        };
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(async {
            let stopped = async { drop(stopped.await) };
            game_server::serve_until(listener, config, stopped).await
        });
        (address, async move || {
            stop.send(()).unwrap();
            server.await.unwrap().unwrap();
        })
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_dig_that_the_server_refuses_starts_again() {
        let folder = tempfile::TempDir::new().unwrap();
        let world = folder.path().join("test.world");
        let (address, stop) = start_saving_server(&world).await;
        let mut session = join(address, "full");
        play_until(&mut session, "land", can_walk).await;
        Walk::settle(&mut session).await;
        drop(session);
        stop().await;

        // From now on, the player has no room for anything.
        let settings = game_core::building::Settings::parse(BUILDING).unwrap();
        let file = rusqlite::Connection::open(&world).unwrap();
        let fill = "INSERT INTO inventories SELECT 'full', min(number), ? FROM items";
        file.execute(fill, [settings.carry_limit()]).unwrap();
        file.close().unwrap();
        // Everything takes so long to dig that a message for each time would fade in between.
        let mut items = built_in_items();
        for seconds in ["0.5", "2.5", "3.0"] {
            let slow = "seconds = 2.6";
            let before = format!("seconds = {seconds}");
            for (_, text) in &mut items {
                *text = text.replace(&before, slow);
            }
        }
        let file = WorldFile::open_with_items(&world, None, items).unwrap();
        let (address, stop) = start_server_with(file).await;
        let mut session = join(address, "full");
        play_until(&mut session, "land", can_walk).await;
        Walk::settle(&mut session).await;

        let down = Input {
            pitch: -1.5,
            ..Input::default()
        };
        let game = session.game.as_ref().unwrap();
        assert_eq!(game.inventory.total(), settings.carry_limit());
        let eye = game.movement.eye(game.prediction.body().position);
        let target = game.target(eye.into(), down.yaw, down.pitch);
        let ground = target.unwrap().block;
        let kind = game.terrain.block(ground);
        assert_eq!(game.dig_steps(ground), Some(52));

        let dig = Hands {
            dig: true,
            ..Hands::default()
        };
        let part = |session: &Session| {
            let digging = session.digging(Instant::now());
            digging.map_or(0.0, |(block, part)| {
                assert_eq!(block, Work::Dig(ground));
                part
            })
        };
        // The player holds the button all the time.
        for round in 0..2 {
            hold(&mut session, down, dig, |session| {
                // From the first time on, it is there without a break.
                let notices = &session.game.as_ref().unwrap().notices;
                let shown: Vec<_> = notices.shown(Instant::now()).collect();
                let full = [(Notice::Refused(Refusal::InventoryFull), 1.0)];
                assert_eq!(shown, full[..round], "{round}");
                part(session) > 0.8
            })
            .await;
            hold(&mut session, down, dig, |session| part(session) < 0.5).await;
            assert!(session.game.as_ref().unwrap().digging.is_some());
        }
        // It is not told again for a new try that was not refused yet.
        hold(&mut session, down, Hands::default(), |session| {
            session.game.as_ref().unwrap().digging.is_none()
        })
        .await;
        Walk::settle(&mut session).await;
        session.game_mut().unwrap().notices = Notices::default();
        let digs = |session: &Session| session.game.as_ref().unwrap().digging.is_some();
        hold(&mut session, down, dig, digs).await;
        // Something from before the player started to dig is refused late, such as a door. It is
        // told once and does not stay.
        let game = session.game_mut().unwrap();
        let before = game.digging.as_ref().unwrap().first - 1;
        game.receive(Event::Refused(before, Refusal::DoorwayNotClear));
        let late = Notice::Refused(Refusal::DoorwayNotClear);
        assert_eq!(notices(&session, Instant::now()), [late]);
        session.game_mut().unwrap().notices = Notices::default();
        hold(&mut session, down, dig, |session| part(session) > 0.8).await;
        assert_eq!(notices(&session, Instant::now()), []);
        let game = session.game.as_ref().unwrap();
        assert_eq!(game.terrain.block(ground), kind);
        assert_eq!(game.inventory.total(), settings.carry_limit());
        drop(session);
        stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn land_of_someone_else_is_not_dug_until_they_allow_it() {
        let folder = tempfile::TempDir::new().unwrap();
        let world = folder.path().join("test.world");
        drop(WorldFile::open(&world, None).unwrap());
        // Ann owns everything in the middle of the world.
        let file = rusqlite::Connection::open(&world).unwrap();
        for (x, z) in (28..36).flat_map(|x| (28..36).map(move |z| (x, z))) {
            let sql = "INSERT INTO plots VALUES (?, ?, 'Ann', ?)";
            file.execute(sql, (x, z, (x, z) == (28, 28))).unwrap();
        }
        file.close().unwrap();
        let (address, stop) = start_saving_server(&world).await;
        let (mut ann, mut ben) = (join(address, "Ann"), join(address, "Ben"));
        for session in [&mut ann, &mut ben] {
            play_until(session, "land", can_walk).await;
            Walk::settle(session).await;
        }

        let down = Input {
            pitch: -1.5,
            ..Input::default()
        };
        let dig = Hands {
            dig: true,
            ..Hands::default()
        };
        let not_yours = [Notice::Refused(Refusal::NotYourLand)];
        ben.game_mut().unwrap().take_noises();
        let told = |session: &Session| notices(session, Instant::now()) == not_yours;
        hold(&mut ben, down, dig, told).await;
        // Neither the ring nor the sounds pretend that it works.
        let end = Instant::now() + Duration::from_millis(300);
        hold(&mut ben, down, dig, |session| {
            assert_eq!(session.digging(Instant::now()), None);
            Instant::now() > end
        })
        .await;
        assert_eq!(ben.game_mut().unwrap().take_noises(), []);

        let allow = AllowPlayer {
            name: "Ben".to_owned(),
            allowed: true,
        };
        let allow = client_message::Message::AllowPlayer(allow);
        ann.game.as_ref().unwrap().outbound.send(allow).unwrap();
        let has_dug = |session: &Session| session.game.as_ref().unwrap().inventory.total() > 0;
        hold(&mut ben, down, dig, has_dug).await;
        drop((ann, ben));
        stop().await;
    }

    /// On a real server, with animals that walk around.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_player_shears_an_animal_and_everyone_sees_it() {
        let folder = tempfile::TempDir::new().unwrap();
        let world = folder.path().join("test.world");
        drop(WorldFile::open(&world, None).unwrap());
        let catalog = Catalog::parse(&ITEMS).unwrap();
        let mut numbers = ItemNumbers::default();
        numbers.extend(&catalog).unwrap();
        let settings = include_str!("../../../../data/worldgen.toml");
        let settings = worldgen::Settings::parse(settings, &catalog).unwrap();
        let generator = WorldGenerator::new(1, &settings, &numbers).unwrap();
        let herd = generator.herds()[0];
        let [x, z] = [herd.x(), herd.z()].map(|plot| plot * PLOT_SIZE + PLOT_SIZE / 2);
        let file = rusqlite::Connection::open(&world).unwrap();
        for name in ["Ann", "Ben"] {
            let sql = "INSERT INTO players VALUES (?, ?, ?, ?, 0, 0)";
            let place = (f64::from(x) + 0.5, generator.ground(x, z) + 1, z);
            (file.execute(sql, (name, place.0, f64::from(place.1), f64::from(place.2)))).unwrap();
        }
        file.close().unwrap();
        let (address, stop) = start_saving_server(&world).await;
        let (mut ann, mut ben) = (join(address, "Ann"), join(address, "Ben"));
        for session in [&mut ann, &mut ben] {
            play_until(session, "land", can_walk).await;
            play_until(session, "the herd", |session| {
                let game = session.game.as_ref().unwrap();
                game.herds().contains(&herd)
            })
            .await;
        }
        let game = ann.game.as_ref().unwrap();
        let spawn = generator.spawn();
        assert_eq!(game.start, noise::middle(spawn));
        assert_eq!(game.identity, ben.game.as_ref().unwrap().identity);

        // Goes to the nearest one and holds the button, as the window does.
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut has_seen_progress = false;
        while ann.game.as_ref().unwrap().inventory.total() == 0 {
            let now = Instant::now();
            assert!(now < deadline, "nothing was shorn");
            ann.receive();
            ben.receive();
            let eyes = ann.eyes(now).unwrap().as_dvec3();
            let game = ann.game.as_ref().unwrap();
            let away = game.animals.stands(now).map(|(id, stand)| {
                let middle = DVec3::from(stand.position) + 0.6 * DVec3::Y;
                (id, middle - eyes)
            });
            let nearest =
                away.min_by(|(_, one), (_, other)| one.length().total_cmp(&other.length()));
            let (id, away) = nearest.unwrap();
            let is_far = away.length() > 2.5;
            let input = Input {
                yaw: away.x.atan2(-away.z),
                pitch: away.normalize().y.asin(),
                forward: f64::from(u8::from(is_far)),
                jump: is_far,
                ..Input::default()
            };
            if !is_far {
                assert_eq!(game.target_animal(eyes, input.yaw, input.pitch), Some(id));
            }
            let hands = Hands {
                dig: !is_far,
                ..Hands::default()
            };
            ann.tick(now, input, hands);
            if let Some((work, part)) = ann.digging(now) {
                assert_eq!(work, Work::Shear(id));
                has_seen_progress |= part > 0.5;
            }
            sleep(Duration::from_millis(5)).await;
        }
        assert!(has_seen_progress);
        assert_eq!(ann.game.as_ref().unwrap().inventory.count("fiber"), 4);
        for session in [&mut ann, &mut ben] {
            play_until(session, "the news", |session| {
                let animals = &session.game.as_ref().unwrap().animals;
                let mut ids = animals.stands(Instant::now()).map(|(id, _)| id);
                ids.any(|id| animals.with_wool(id, Instant::now()).is_none())
            })
            .await;
        }
        assert!(ann.digging(Instant::now()).is_none());
        drop((ann, ben));
        stop().await;
    }

    /// The parts of the window that decide what a player does, without a window.
    struct Front {
        session: Session,
        icons: Icons,
        camera: Camera,
        controls: Controls,
        page: Option<page::Page>,
        map: Map,
        /// Whether the page of a storage opened and closed since the last look.
        changes: Vec<Change>,
    }

    impl Front {
        async fn join(address: SocketAddr, name: &str, camera: Camera) -> Self {
            let mut session = join(address, name);
            play_until(&mut session, "land", can_walk).await;
            Walk::settle(&mut session).await;
            let game = session.game.as_ref().unwrap();
            let icons = Icons::not_drawn(&game.catalog);
            let mut map = Map::new(None);
            map.start(&game.catalog, &game.numbers);
            Self {
                session,
                icons,
                camera,
                controls: Controls::default(),
                page: None,
                map,
                changes: Vec::new(),
            }
        }

        fn game(&mut self) -> &mut Game {
            self.session.game_mut().unwrap()
        }

        /// The storage that the player looks at.
        fn target(&mut self) -> Option<BlockPos> {
            let (yaw, pitch) = (self.camera.yaw.into(), self.camera.pitch.into());
            let game = self.game();
            let eye = game.movement.eye(game.prediction.body().position);
            game.target_storage(eye.into(), yaw, pitch)
        }

        fn step(&mut self) {
            let now = Instant::now();
            self.session.receive();
            if let Some(game) = self.session.game_mut() {
                let change = page::follow(
                    &mut self.page,
                    game,
                    &self.icons,
                    &mut Bar::default(),
                    &mut self.controls,
                );
                if change != Change::Nothing {
                    self.changes.push(change);
                }
                self.map.explore(game.place().0.xz(), now);
                let (terrain, owners) = (&game.terrain, game.owners());
                (self.map).show(terrain, owners, self.camera.yaw, Vec::new(), usize::MAX);
            }
            self.controls.choose(self.page.as_mut());
            let input = self.controls.input(&self.camera);
            if self.session.tick(now, input, self.controls.hands(None)) {
                self.controls.forget_taps();
            }
        }

        async fn until(&mut self, what: &str, done: impl Fn(&mut Self) -> bool) {
            let deadline = Instant::now() + Duration::from_secs(20);
            while !done(self) {
                assert!(Instant::now() < deadline, "not in time: {what}");
                self.step();
                sleep(Duration::from_millis(5)).await;
            }
        }

        /// Until everything so far was answered, also what the next input does, and the player
        /// has landed.
        async fn settle(&mut self) {
            let sent = self.game().prediction.last_number();
            let answered = |front: &mut Self| {
                let prediction = &front.game().prediction;
                prediction.last_handled() > sent && prediction.body().on_ground
            };
            self.until("the answers", answered).await;
        }

        /// What E does if no page is open. Returns whether it is not the crafting menu.
        fn press_e(&mut self) -> bool {
            let game = self.session.game_mut().unwrap();
            let eye = game.movement.eye(game.prediction.body().position);
            self.camera.position = DVec3::from(eye).as_vec3();
            self.controls.use_target(game, &self.camera)
        }

        async fn open(&mut self, block: BlockPos) {
            self.controls.captured = true;
            self.controls.open_storage(block);
            self.until("the storage", |front| front.page.is_some())
                .await;
            assert_eq!(std::mem::take(&mut self.changes), [Change::Opened]);
        }

        fn click(&mut self, put_in: bool, item: &str, button: &str) {
            let mut shown = Page::of(self.page.take().unwrap());
            storage::tests::click(&mut shown, put_in, item, button);
            self.page = Some(shown.page);
        }

        /// As the window does it.
        fn close(&mut self) {
            self.page = None;
            self.game().close_storage();
        }

        /// How much the player carries, and how much is in the open storage.
        fn counts(&mut self, item: &str) -> (u32, Option<u32>) {
            let game = self.game();
            let stored = game.storage().map(|(.., contents)| contents.count(item));
            (game.inventory.count(item), stored)
        }

        /// Whether a storage is open or was asked for.
        fn waits(&mut self) -> bool {
            self.game().storage.is_some()
        }
    }

    /// Joins and opens the page for land.
    async fn join_with_map(address: SocketAddr, name: &str) -> Front {
        let mut front = Front::join(address, name, Camera::new(Vec3::ZERO, 0.0, 0.0)).await;
        let game = front.session.game_mut().unwrap();
        let bar = Bar::default();
        front.page = Some(page::Page::new(PageKeys::Land, game, &front.icons, &bar));
        front.step();
        front
    }

    /// Uses the page for land as if it was drawn: chooses a plot, counted from the one of the
    /// player, or stays at the last one with 0, and then clicks the buttons.
    fn click(front: &mut Front, x: i32, buttons: &[&str]) {
        let yaw = front.camera.yaw;
        with_page(front, |shown| {
            if x != 0 {
                land::tests::click_plot(shown, yaw, x, 0);
            }
            buttons.iter().for_each(|button| shown.click(button));
        });
    }

    fn shows(front: &mut Front, text: &str) -> bool {
        with_page(front, |shown| shown.has(text))
    }

    /// Draws the open page with the map.
    fn with_page<R>(front: &mut Front, act: impl FnOnce(&mut Page) -> R) -> R {
        let mut shown = Page::of(front.page.take().unwrap());
        std::mem::swap(&mut shown.map, &mut front.map);
        let result = act(&mut shown);
        std::mem::swap(&mut shown.map, &mut front.map);
        front.page = Some(shown.page);
        result
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn land_is_claimed_and_given_up_on_its_page() {
        let address = start_server().await;
        let mut ann = join_with_map(address, "Ann").await;
        let mut ben = join_with_map(address, "Ben").await;

        // Here is where new players start.
        click(&mut ann, 0, &["Claim"]);
        let why = "The land around the start stays open to all";
        ann.until("the refusal", |ann| shows(ann, why)).await;
        assert!(ann.game().owners().is_empty());

        click(&mut ann, 2, &["Claim"]);
        ann.until("her land", |ann| shows(ann, "Your land")).await;
        click(&mut ben, 2, &[]);
        ben.until("the land of Ann", |ben| shows(ben, "Land of Ann"))
            .await;
        // Not beside her land.
        click(&mut ann, -2, &["Claim"]);
        ann.until("the refusal", |ann| {
            shows(ann, "New land must touch your own")
        })
        .await;

        click(&mut ann, 2, &["Give up"]);
        ann.settle().await;
        assert_eq!(ann.game().owners().len(), 1);
        click(&mut ann, 0, &["Give up"]);
        ann.until("open land", |ann| shows(ann, "Open land")).await;
        ben.until("open land", |ben| shows(ben, "Open land")).await;

        // The same again, because the first time was answered.
        click(&mut ann, 0, &["Claim"]);
        ann.until("her land", |ann| shows(ann, "Your land")).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_refusal_is_about_one_claim() {
        const WHY: &str = "The land around the start stays open to all";
        let mut ann = join_with_map(start_server().await, "Ann").await;
        let refused = async |ann: &mut Front| {
            click(ann, 0, &["Claim"]);
            ann.until("the refusal", |ann| shows(ann, WHY)).await;
        };
        let is_over = |ann: &mut Front| {
            let at_once = !shows(ann, WHY);
            ann.step();
            at_once && !shows(ann, WHY)
        };

        refused(&mut ann).await;
        // Another plot, and also not again on the way back.
        click(&mut ann, 1, &[]);
        assert!(is_over(&mut ann));
        click(&mut ann, -1, &[]);
        assert!(is_over(&mut ann));

        // A new choice for the same plot.
        refused(&mut ann).await;
        click(&mut ann, 0, &["Claim"]);
        assert!(!shows(&mut ann, WHY));
        ann.until("the next refusal", |ann| shows(ann, WHY)).await;

        // Something else that was refused.
        click(&mut ann, 1, &[]);
        ann.step();
        let game = ann.game();
        let number = game.prediction.last_number();
        game.receive(Event::Refused(number, Refusal::PlotNearSpawn));
        assert!(is_over(&mut ann));

        // The plot belongs to someone now.
        refused(&mut ann).await;
        let game = ann.game();
        let (plot, ..) = game.refused_land.unwrap();
        let mut estate = game_core::plots::Estate::default();
        estate.plots.push(plot);
        game.receive(Event::Estates(vec![("Ben".to_owned(), estate)]));
        ann.step();
        assert!(shows(&mut ann, "Land of Ben") && !shows(&mut ann, WHY));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_claim_is_sent_once_until_it_is_answered() {
        let mut ann = join_with_map(start_server().await, "Ann").await;
        // From now on, nothing arrives at the server, so there is no answer.
        let (outbound, mut sent) = tokio::sync::mpsc::unbounded_channel();
        let _to_server = std::mem::replace(&mut ann.game().outbound, outbound);
        let mut claims = async |ann: &mut Front| {
            // So long that several inputs are due at once.
            sleep(Duration::from_millis(100)).await;
            ann.step();
            let inputs = std::iter::from_fn(|| sent.try_recv().ok());
            let claims = inputs.filter_map(|message| match message {
                client_message::Message::Input(input) => {
                    matches!(input.action, Some(Action::ClaimPlot(_))).then_some(input.number)
                }
                _ => None,
            });
            claims.collect::<Vec<_>>()
        };
        click(&mut ann, 2, &["Claim"]);
        let first = claims(&mut ann).await;
        assert_eq!(first.len(), 1);
        click(&mut ann, 0, &["Claim"]);
        assert_eq!(claims(&mut ann).await, []);
        // Another plot does not have to wait, and the first one still does.
        click(&mut ann, 1, &["Claim"]);
        assert_eq!(claims(&mut ann).await.len(), 1);
        click(&mut ann, 2, &["Claim"]);
        assert_eq!(claims(&mut ann).await, []);

        let refused = Event::Refused(first[0], Refusal::PlotApart);
        ann.game().receive(refused);
        click(&mut ann, 0, &["Claim"]);
        assert_eq!(claims(&mut ann).await.len(), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_page_hides_the_sign_for_good() {
        let mut session = join(start_fake_server(vec![], None).await.0, "Ann");
        play_until(&mut session, "the welcome", |session| {
            session.game.is_some()
        })
        .await;
        let game = session.game.as_mut().unwrap();
        let plot = (game.place().0 / game_core::PLOT_SIZE as f32).as_ivec3();
        let mut sign = land::Sign::default();
        // The plot where the player stands changes hands, which is the same as walking.
        let mut shown = |owner: &str, has_page| {
            let mut estate = game_core::plots::Estate::default();
            estate.plots.push(PlotPos::new(plot.x, plot.z).unwrap());
            let nothing = |name: &str| (name.to_owned(), game_core::plots::Estate::default());
            game.receive(Event::Estates(["Ben", "Cleo"].map(nothing).into()));
            game.receive(Event::Estates(vec![(owner.to_owned(), estate)]));
            let now = Instant::now();
            sign.follow(game, has_page, now);
            sign.shown(now).map(|(text, _)| text.to_owned())
        };
        assert_eq!(shown("Ben", false), None);
        assert_eq!(shown("Cleo", true), None);
        // Closing the page does not bring it back.
        assert_eq!(shown("Cleo", false), None);
        assert_eq!(shown("Ben", false).as_deref(), Some("Land of Ben"));
        assert_eq!(shown("Ben", true), None);
        assert_eq!(shown("Ben", false), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn players_know_their_land_also_if_the_names_arrive_later() {
        let mut session = join(start_fake_server(vec![], None).await.0, "Ann");
        play_until(&mut session, "the welcome", |session| {
            session.game.is_some()
        })
        .await;
        let game = session.game.as_mut().unwrap();
        let estates = [("Ann", 5), ("Ben", 6)].map(|(name, x)| {
            let mut estate = game_core::plots::Estate::default();
            estate.plots.push(PlotPos::new(x, 5).unwrap());
            (name.to_owned(), estate)
        });
        game.receive(Event::Estates(estates.into()));
        let names = [(game.id, "Ann"), (game.id + 1, "Ben")];
        let names = names.map(|(id, name)| (id, name.to_owned()));
        game.receive(Event::PlayerList(names.into()));
        let land = |x| game.owners()[&IVec2::new(x, 5)].1;
        assert_eq!((land(5), land(6)), (Land::Own, Land::Other));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn players_store_items_in_a_block_and_take_them_out() {
        let folder = tempfile::TempDir::new().unwrap();
        let world = folder.path().join("test.world");
        let (address, stop) = start_saving_server(&world).await;
        // Not to the north, so that the block is turned.
        let ahead = || Camera::new(Vec3::ZERO, 1.5, -0.5);
        drop(Front::join(address, "Ann", ahead()).await);
        stop().await;
        let file = rusqlite::Connection::open(&world).unwrap();
        for (item, count) in [("storage", 1), ("wood", 30)] {
            let give = "INSERT INTO inventories SELECT 'Ann', number, ? FROM items WHERE id = ?";
            assert_eq!(file.execute(give, (count, item)).unwrap(), 1);
        }
        file.close().unwrap();
        let (server, stop) = start_saving_server(&world).await;
        let (listener, address) = listen().await;
        let relay = start_relay(listener, server, Duration::ZERO);
        let mut ann = Front::join(address, "Ann", ahead()).await;
        let mut ben = Front::join(server, "Ben", ahead()).await;

        assert_eq!(ann.target(), None);
        let hands = Hands {
            place: ann.game().numbers.number("storage"),
            ..Hands::default()
        };
        let look = ann.controls.input(&ann.camera);
        let is_placed =
            |session: &Session| session.game.as_ref().unwrap().inventory.count("storage") == 0;
        hold(&mut ann.session, look, hands, is_placed).await;
        ann.settle().await;
        ben.settle().await;
        let block = ann.target().unwrap();
        assert_eq!(ben.target(), Some(block));
        ann.game().take_noises();

        // E opens it, and the crafting menu for someone who looks at the sky.
        ann.camera.pitch = 1.5;
        assert!(!ann.press_e());
        assert_eq!(ann.controls.hands(None), Hands::default());
        ann.camera.pitch = -0.5;
        assert!(ann.press_e());
        let used = ann.controls.hands(None);
        assert_eq!(used.storage, Some(StorageUse::Open(block)));
        assert_eq!(used.door, None);

        // The mouse is free as soon as the page opens, and the player stops.
        ann.controls.captured = true;
        ann.controls.key(winit::keyboard::KeyCode::Space, true);
        ann.open(block).await;
        assert!(!ann.controls.captured);
        assert_eq!(ann.controls.input(&ann.camera), look);
        assert_eq!(ann.game().storage().unwrap().1, "Storage");
        assert_eq!(ann.counts("wood"), (30, Some(0)));
        ann.settle().await;
        ann.game().take_noises();

        ann.click(true, "Wood", "10");
        ann.until("the wood", |ann| ann.counts("wood") == (20, Some(10)))
            .await;
        ann.click(true, "Wood", "All");
        ann.until("all wood", |ann| ann.counts("wood") == (0, Some(30)))
            .await;
        ann.settle().await;
        assert_eq!(ann.game().take_noises(), []);
        ann.click(false, "Wood", "10");
        ann.until("ten back", |ann| ann.counts("wood") == (10, Some(20)))
            .await;
        ann.settle().await;
        // One sound and no message, because the page shows it.
        assert_eq!(ann.game().take_noises(), [Noise::own(Sound::PickUp)]);
        assert_eq!(notices(&ann.session, Instant::now()), []);
        assert!(ann.game().expected.is_empty());

        // Both see what the other one does.
        ben.open(block).await;
        assert_eq!(ben.counts("wood"), (0, Some(20)));
        ben.click(false, "Wood", "1");
        ben.until("one", |ben| ben.counts("wood") == (1, Some(19)))
            .await;
        ann.until("Ben's change", |ann| ann.counts("wood") == (10, Some(19)))
            .await;

        // What is chosen just before closing the page still happens. Then the page stays closed,
        // whatever happens to the storage.
        ann.click(true, "Wood", "1");
        ann.controls.choose(ann.page.as_mut());
        ann.close();
        // Several ticks are due at once, and still only one wood moves.
        std::thread::sleep(Duration::from_millis(200));
        ann.settle().await;
        assert_eq!(ann.counts("wood"), (9, None));
        ben.until("Ann's change", |ben| ben.counts("wood") == (1, Some(20)))
            .await;
        ben.click(false, "Wood", "1");
        ben.settle().await;
        ann.settle().await;
        assert!(ann.page.is_none() && ann.changes.is_empty() && !ann.waits());

        // The server knows that it is closed, and moves nothing more.
        let storage = Some(position(block));
        let item = ann.game().numbers.number("wood").unwrap().into();
        let hands = Hands {
            storage: Some(StorageUse::Move(MoveItems {
                storage,
                item,
                count: 1,
                put_in: true,
            })),
            ..Hands::default()
        };
        let end = Instant::now() + Duration::from_millis(300);
        hold(&mut ann.session, look, hands, |_| Instant::now() > end).await;
        ann.settle().await;
        assert_eq!(ann.counts("wood"), (9, None));

        // It cannot be dug now, and the player is told why.
        let dig = Hands {
            dig: true,
            ..Hands::default()
        };
        let says_why = |session: &Session| {
            notices(session, Instant::now()) == [Notice::Refused(Refusal::StorageNotEmpty)]
        };
        hold(&mut ann.session, look, dig, says_why).await;
        assert_eq!(ann.target(), Some(block));

        // Losing the connection closes the page, and the contents are still there.
        ann.open(block).await;
        relay.abort();
        let lost = |ann: &mut Front| title(&ann.session) == "Connection lost";
        ann.until("losing the connection", lost).await;
        let listener = TcpListener::bind(address).await.unwrap();
        start_relay(listener, server, Duration::ZERO);
        ann.until("joining again", |ann| ann.page.is_none()).await;
        assert_eq!(std::mem::take(&mut ann.changes), [Change::Closed]);
        play_until(&mut ann.session, "land", can_walk).await;
        ann.settle().await;
        ann.open(block).await;
        assert_eq!(ann.counts("wood"), (9, Some(19)));

        // Once it is empty, Ben digs it, and the page closes.
        ben.click(false, "Wood", "All");
        ben.until("the rest", |ben| ben.counts("wood") == (21, Some(0)))
            .await;
        let is_gone = |session: &Session| {
            let game = session.game.as_ref().unwrap();
            game.inventory.count("storage") == 1
        };
        hold(&mut ben.session, look, dig, is_gone).await;
        ben.until("closing", |ben| ben.page.is_none()).await;
        ann.until("closing", |ann| ann.page.is_none()).await;
        assert_eq!(ann.changes, [Change::Closed]);
        assert_eq!(ann.target(), None);
        drop((ann, ben));
        stop().await;
    }

    /// Clears the land around the player "Ann" of a saved world and builds there. `item` gets how
    /// far to the right of the player, up and back a block is. Returns where the player stands.
    async fn build_around_ann(
        world: &Path,
        item: impl Fn(i32, i32, i32) -> Option<&'static str>,
    ) -> BlockPos {
        let (address, stop) = start_saving_server(world).await;
        let ahead = Camera::new(Vec3::ZERO, 0.0, 0.0);
        let mut ann = Front::join(address, "Ann", ahead).await;
        let game = ann.game();
        let [x, y, z] = (game.prediction.body().position).map(|value| value.floor() as i32);
        let mut chunks = HashMap::new();
        let places = (-3..=3).flat_map(|x| (-12..=3).map(move |z| (x, z)));
        for (right, back) in places {
            for up in -1..8 {
                let block = item(right, up, back);
                let block = block.map_or(AIR, |id| game.numbers.number(id).unwrap());
                let pos = BlockPos::new(x + right, y + up, z + back).unwrap();
                let chunk = pos.chunk();
                let chunk = chunks.entry(chunk).or_insert_with(|| {
                    let mut copy = Chunk::default();
                    let size = CHUNK_SIZE;
                    for index in 0..size.pow(3) {
                        let at = [index % size, index / size % size, index / size / size];
                        let [x, y, z] = at.map(|value| value as i32);
                        let place = BlockPos::new(
                            (chunk.x() * size) as i32 + x,
                            (chunk.y() * size) as i32 + y,
                            (chunk.z() * size) as i32 + z,
                        );
                        let block = game.terrain.block(place.unwrap()).unwrap();
                        copy.set(LocalPos::new(x, y, z).unwrap(), block);
                    }
                    copy
                });
                chunk.set(pos.local(), block);
            }
        }
        drop(ann);
        stop().await;
        let file = rusqlite::Connection::open(world).unwrap();
        for (pos, chunk) in chunks {
            let save = "INSERT OR REPLACE INTO chunks (x, z, y, blocks) VALUES (?, ?, ?, ?)";
            let row = (pos.x(), pos.z(), pos.y(), chunk.encode());
            assert_eq!(file.execute(save, row).unwrap(), 1);
        }
        let place = "UPDATE players SET x = ?, y = ?, z = ?, yaw = 0, pitch = 0";
        let feet = (f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5);
        assert_eq!(file.execute(place, feet).unwrap(), 1);
        file.close().unwrap();
        BlockPos::new(x, y, z).unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn doors_and_ladders_need_no_corrections() {
        let folder = tempfile::TempDir::new().unwrap();
        let world = folder.path().join("test.world");
        // A wall with a door, and behind it one that is 4 blocks high with a ladder.
        let start = build_around_ann(&world, |right, up, back| match (right, up, back) {
            (_, -1, _) => Some("stone"),
            (0, 0 | 1, -3) => Some("door"),
            (_, 0..=3, -3) => Some("stone"),
            (_, 0..=3, -9..=-7) => Some("stone"),
            (0, 0..=3, -6) => Some("ladder"),
            _ => None,
        })
        .await;
        let [x, y, z] = [start.x(), start.y(), start.z()].map(|at| at as i32);
        let door = BlockPos::new(x, y + 1, z - 3).unwrap();
        let (server, stop) = start_saving_server(&world).await;
        let (listener, address) = listen().await;
        start_relay(listener, server, Duration::ZERO);
        let mut ann = Front::join(address, "Ann", Camera::new(Vec3::ZERO, 0.0, 0.0)).await;
        let feet = |ann: &mut Front| ann.game().prediction.body().position;
        let from_start = |ann: &mut Front| {
            let [_, y, z] = feet(ann);
            (y - f64::from(start.y()), z - f64::from(start.z()) - 0.5)
        };
        let (floor, floor_z) = from_start(&mut ann);
        assert!(
            floor.abs() < 1e-6 && floor_z.abs() < 1e-6,
            "{floor} {floor_z}"
        );
        let is_open = move |ann: &mut Front| {
            let game = ann.game();
            [door.y(), door.y() - 1].map(|y| {
                let part = BlockPos::new(door.x() as i32, y as i32, door.z() as i32).unwrap();
                game.rules
                    .is_open(game.terrain.block(part).unwrap())
                    .unwrap()
            })
        };
        // What the key does.
        let turn = |ann: &mut Front| {
            assert!(ann.press_e());
            let turned = ann.controls.door.unwrap();
            assert_eq!(turned.position, Some(position(door)));
            assert_eq!(ann.controls.hands(None).storage, None);
        };
        let mut walk = Walk::default();
        let north = Input {
            forward: 1.0,
            ..Input::default()
        };
        let seconds = Duration::from_secs_f64;

        // Closed, it stops the player.
        walk.go(&mut ann.session, north, seconds(1.0)).await;
        let (_, z) = from_start(&mut ann);
        assert!((-2.21..-2.19).contains(&z), "{z}");
        let still = Input::default();
        walk.go(&mut ann.session, still, seconds(0.5)).await;

        ann.game().take_noises();
        turn(&mut ann);
        // It is sent, but does not open before the server says so.
        while ann.controls.door.is_some() {
            ann.step();
            assert_eq!(is_open(&mut ann), [false; 2]);
        }
        ann.until("the door", |ann| is_open(ann) == [true; 2]).await;
        ann.settle().await;
        assert_eq!(is_open(&mut ann), [true; 2]);
        assert_eq!(ann.game().take_noises().len(), 1);

        // Through the door and up the ladder, to the ledge above.
        walk.go(&mut ann.session, north, seconds(0.9)).await;
        assert!(from_start(&mut ann).1 < -4.0);
        let climb = Input {
            jump: true,
            ..north
        };
        walk.go(&mut ann.session, climb, seconds(1.0)).await;
        let (height, _) = from_start(&mut ann);
        assert!((0.8..3.9).contains(&height), "{height}");
        // Slowly down again.
        walk.go(&mut ann.session, north, seconds(0.2)).await;
        let (lower, _) = from_start(&mut ann);
        assert!(lower < height && lower > height - 1.0, "{height} {lower}");
        let deadline = Instant::now() + seconds(10.0);
        while from_start(&mut ann).1 > -6.8 && Instant::now() < deadline {
            walk.go(&mut ann.session, climb, seconds(0.05)).await;
        }
        walk.go(&mut ann.session, still, seconds(0.8)).await;
        let (height, z) = from_start(&mut ann);
        assert!((height - 4.0).abs() < 1e-6 && z < -6.5, "{height} {z}");

        assert!(walk.largest_correction() < 0.001, "{walk:?}");
        drop(ann);
        stop().await;
    }

    /// The world is built with the shapes of old worlds, which know nothing of slopes.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_roof_needs_no_corrections_and_gives_back_what_it_is_made_of() {
        let folder = tempfile::TempDir::new().unwrap();
        let world = folder.path().join("test.world");
        // Four steps up to a ridge 6 blocks to the north, and three down again.
        let start = build_around_ann(&world, |_, up, back| match (up, back) {
            (-1, _) => Some("stone"),
            (up, -9..=-3) if up == 3 - (back + 6).abs() => Some("roof_tile"),
            _ => None,
        })
        .await;
        let (server, stop) = start_saving_server(&world).await;
        let (listener, address) = listen().await;
        start_relay(listener, server, Duration::ZERO);
        let mut ann = Front::join(address, "Ann", Camera::new(Vec3::ZERO, 0.0, 0.0)).await;
        let from_start = |ann: &mut Front| {
            let [_, y, z] = ann.game().prediction.body().position;
            (y - f64::from(start.y()), z - f64::from(start.z()) - 0.5)
        };
        let seconds = Duration::from_secs_f64;
        let still = Input::default();
        let north = Input {
            forward: 1.0,
            ..still
        };
        let south = Input {
            forward: -1.0,
            ..still
        };

        // Over the roof and back, always with the feet on it.
        let mut walk = Walk::default();
        for (input, is_there) in [
            (north, (|z| z < -10.0) as fn(f64) -> bool),
            (south, |z| z > -0.5),
        ] {
            let deadline = Instant::now() + seconds(10.0);
            let mut top = 0.0_f64;
            while !is_there(from_start(&mut ann).1) {
                assert!(Instant::now() < deadline, "{:?}", from_start(&mut ann));
                walk.go(&mut ann.session, input, seconds(0.05)).await;
                top = top.max(from_start(&mut ann).0);
            }
            assert!((3.3..3.51).contains(&top), "{top}");
            walk.go(&mut ann.session, still, seconds(0.5)).await;
            assert!(from_start(&mut ann).0.abs() < 1e-6);
        }
        assert_eq!(walk.ticks_in_air, 0, "{walk:?}");

        // Digs the step under the feet, goes into the hole and stands still.
        while from_start(&mut ann).1 > -4.7 {
            walk.go(&mut ann.session, north, seconds(0.05)).await;
        }
        walk.go(&mut ann.session, still, seconds(0.5)).await;
        assert!(from_start(&mut ann).0 > 1.0);
        assert!(walk.largest_correction() < 0.001, "{walk:?}");
        let down = Input {
            pitch: -1.5,
            ..still
        };
        let game = ann.game();
        let tiles = |game: &Game| game.inventory.count("roof_tile");
        let before = tiles(game);
        let eye = game.movement.eye(game.prediction.body().position);
        let below = game.target(eye.into(), down.yaw, down.pitch).unwrap().block;
        assert!(below.y() > start.y());
        let is_gone =
            |session: &Session| session.game.as_ref().unwrap().terrain.block(below) == Some(AIR);
        hold(&mut ann.session, down, DIG, is_gone).await;
        while from_start(&mut ann).0 > 0.5 {
            walk.go(&mut ann.session, north, seconds(0.05)).await;
        }
        walk.go(&mut ann.session, still, seconds(1.0)).await;
        assert_eq!(tiles(ann.game()), before + 1);

        // The fall came as a surprise, but both sides agree again.
        assert!(walk.corrections.ends_with(&[0.0; 3]), "{walk:?}");

        // Under the roof, against its underside on the other side of the ridge, also with a jump,
        // and back to the hole.
        let mut walk = Walk::default();
        let jumping = Input {
            jump: true,
            ..north
        };
        for (input, stops) in [(north, -6.7), (jumping, -6.7), (south, -4.8)] {
            walk.go(&mut ann.session, input, seconds(1.0)).await;
            let (y, z) = from_start(&mut ann);
            assert!(y.abs() < 0.1 && (z - stops).abs() < 0.4, "{y} {z}");
        }
        assert!(walk.largest_correction() < 0.001, "{walk:?}");
        drop(ann);
        stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_storage_that_the_server_does_not_open_is_not_waited_for() {
        let camera = Camera::new(Vec3::ZERO, 0.0, -0.5);
        let mut ann = Front::join(start_server().await, "Ann", camera).await;
        let [x, y, z] = ann.game().prediction.body().position;
        let ground = BlockPos::new(x as i32, y as i32 - 1, z as i32).unwrap();

        ann.controls.open_storage(ground);
        ann.until("asking", Front::waits).await;
        ann.until("the end of waiting", |ann| !ann.waits()).await;

        assert!(ann.page.is_none() && ann.changes.is_empty());
        // Contents that come later open nothing.
        let contents = || Event::StorageContents(ground, Inventory::new(0));
        ann.game().receive(contents());
        ann.step();
        assert!(ann.page.is_none());

        // Another page is not replaced either.
        ann.controls.open_storage(ground);
        ann.until("asking again", Front::waits).await;
        // These are of one that was open before.
        let before = BlockPos::new(x as i32 + 1, y as i32 - 1, z as i32).unwrap();
        let old = Event::StorageContents(before, Inventory::new(0));
        ann.game().receive(old);
        let asked = ann.game().storage.as_ref().unwrap();
        assert!(asked.contents.is_none());
        let game = ann.session.game.as_ref().unwrap();
        let menu = Menu::new(&ann.icons, &game.catalog, &game.inventory, String::new());
        page::open(&mut ann.page, page::Page::Crafting(menu), &mut ann.controls);
        ann.game().receive(contents());
        ann.step();
        assert!(matches!(ann.page, Some(page::Page::Crafting(_))));
        assert!(!ann.waits());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_first_look_is_the_saved_one_and_is_given_once() {
        let mut session = join(start_fake_server(vec![], None).await.0, "looker");
        assert_eq!(session.take_first_look(), None);
        play_until(&mut session, "the welcome", |session| {
            session.game.is_some()
        })
        .await;

        let look = session.take_first_look().unwrap();
        assert_eq!((look.yaw, look.pitch), (1.0, 0.5));
        assert_eq!(session.take_first_look(), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_flood_of_positions_does_not_stop_the_window() {
        let (address, _) = start_fake_server(land(), Some(positions(0))).await;
        let mut session = join(address, "flooded");
        play_until(&mut session, "land", can_walk).await;
        // As many as the client keeps. The server never handles them.
        let game = session.game.as_mut().unwrap();
        let walk = Input {
            right: 0.5,
            forward: 1.0,
            jump: true,
            ..Input::default()
        };
        (0..200).for_each(|_| game.tick(true, walk, Hands::default()));
        game.corrections.clear();

        let mut times = Vec::new();
        let end = Instant::now() + Duration::from_secs(1);
        while Instant::now() < end {
            // Lets the queue fill up.
            sleep(Duration::from_millis(10)).await;
            let start = Instant::now();
            session.receive();
            times.push(start.elapsed());
            // Replaying the inputs is slow, so it must not happen for every update.
            let corrections = &mut session.game.as_mut().unwrap().corrections;
            assert!(corrections.len() <= 1, "{}", corrections.len());
            corrections.clear();
        }

        assert_eq!(title(&session), "");
        times.sort_unstable();
        // The median, because a busy computer can stop any single call.
        let median = times[times.len() / 2];
        println!("median {median:?}, slowest {:?}", times[times.len() - 1]);
        assert!(median < MAX_RECEIVE_TIME, "{median:?}");
    }

    #[tokio::test]
    async fn one_call_takes_a_limited_number_of_events() {
        let (address, _) = start_fake_server(vec![], None).await;
        let mut session = join(address, "flooded");
        // Stands for a server that sends as fast as the client reads.
        let (events, queue) = tokio::sync::mpsc::channel(3 * EVENT_QUEUE);
        session.events = queue;
        while events.try_send(Event::PlayerList(HashMap::new())).is_ok() {}

        session.receive();

        assert_eq!(session.events.len(), 2 * EVENT_QUEUE);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_flood_without_positions_counts_as_lost() {
        let list = server_message::Message::PlayerList(Default::default());
        let (address, _) = start_fake_server(vec![], Some(list)).await;
        let mut session = join(address, "flooded");

        // The queue is full all this time.
        sleep(Duration::from_millis(5500)).await;

        let lost = |session: &Session| title(session) == "Connection lost";
        play_until(&mut session, "losing the connection", lost).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn closing_the_window_ends_the_connection_while_the_queue_is_full() {
        let (address, server) = start_fake_server(vec![], Some(positions(0))).await;
        let session = join(address, "leaver");
        sleep(Duration::from_millis(500)).await;
        assert_eq!(session.events.len(), EVENT_QUEUE);

        drop(session);

        let ended = timeout(Duration::from_secs(4), server).await;
        assert!(ended.is_ok(), "still connected");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn replies_to_a_server_that_does_not_read_are_limited() {
        // The replies need about 20 MB, so even keeping all of them is harmless.
        const PINGS: usize = 160_000;
        let (listener, address) = listen().await;
        let (start_reading, may_read) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (mut to_player, mut from_player) = accept_async(stream).await.unwrap().split();
            to_player.send(frame(welcome())).await.unwrap();
            for ping in 0..PINGS {
                // The longest that is allowed.
                let ping_frame = Frame::Ping(vec![0; 125].into());
                to_player.feed(ping_frame).await.unwrap();
                if ping % 1000 == 0 {
                    to_player.feed(frame(positions(0))).await.unwrap();
                }
            }
            let last = server_message::Message::PlayerList(PlayerList {
                players: vec![Default::default()],
            });
            to_player.send(frame(last)).await.unwrap();
            may_read.await.unwrap();

            // The client sends what it kept whenever something arrives.
            tokio::spawn(async move {
                while to_player.send(frame(positions(0))).await.is_ok() {
                    sleep(Duration::from_millis(5)).await;
                }
            });
            let mut replies = 0;
            while let Ok(Some(Ok(message))) =
                timeout(Duration::from_secs(1), from_player.next()).await
            {
                replies += usize::from(message.is_pong());
            }
            replies
        });
        let mut session = join(address, "polite");
        let has_list =
            |session: &Session| (session.game.as_ref()).is_some_and(|game| !game.names.is_empty());
        play_until(&mut session, "the end of the pings", has_list).await;

        start_reading.send(()).unwrap();
        while !server.is_finished() {
            session.receive();
            sleep(Duration::from_millis(5)).await;
        }

        // The operating system keeps some too.
        let replies = server.await.unwrap();
        println!("{replies} replies");
        assert!((1..PINGS / 2).contains(&replies), "{replies}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn too_many_players_end_the_connection() {
        let (address, _) = start_fake_server(vec![positions(100_000)], None).await;
        let mut session = join(address, "crowded");

        let lost = |session: &Session| title(session) == "Connection lost";
        play_until(&mut session, "losing the connection", lost).await;

        let lines = (session.message(Instant::now()).unwrap().lines).join("\n");
        assert!(lines.contains("100000 players"), "{lines}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn long_errors_from_the_server_are_cut() {
        let (listener, address) = listen().await;
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut player = accept_async(stream).await.unwrap();
            let bad = server_message::Message::Welcome(Welcome {
                items: vec![ItemFile {
                    id: "wrong".to_owned(),
                    text: "wrong ".repeat(500_000),
                }],
                ..Default::default()
            });
            player.send(frame(bad)).await.unwrap();
            while let Some(Ok(_)) = player.next().await {}
        });
        let mut session = join(address, "reader");

        let lost = |session: &Session| title(session) == "Connection lost";
        play_until(&mut session, "losing the connection", lost).await;

        let details = &session.message(Instant::now()).unwrap().lines[0];
        assert!(details.contains("wrong.toml, line 1"), "{details}");
        assert!(details.chars().count() < 320, "{}", details.len());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn bad_data_ends_the_connection() {
        let pong = server_message::Message::Pong(Pong { id: 1 });
        let mut session = join(start_fake_server(vec![pong], None).await.0, "victim");

        let lost = |session: &Session| title(session) == "Connection lost";
        play_until(&mut session, "losing the connection", lost).await;

        let lines = (session.message(Instant::now()).unwrap().lines).join("\n");
        assert!(lines.contains("does not understand"), "{lines}");
    }
}
