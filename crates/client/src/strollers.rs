//! People who stroll around near the player in a solo game, for looking at graphics. They join
//! like any other player.

use std::error::Error;
use std::f64::consts::{PI, TAU};
use std::time::Duration;

use futures_util::future::join_all;
use game_core::random::Random;
use game_proto::{Input, client_message, server_message};
use glam::DVec2;
use tokio::sync::watch;
use tokio::time::{MissedTickBehavior, interval, sleep};

use crate::login::Login;
use crate::network::{self, Problem};

/// Most people who can join.
pub const MAX_COUNT: u8 = 20;
/// One more than can join, because the player may have one of these names.
const NAMES: [&str; MAX_COUNT as usize + 1] = [
    "Alder", "Bryn", "Clover", "Dara", "Elowen", "Fern", "Greta", "Hollis", "Isla", "Juniper",
    "Kit", "Linnea", "Maren", "Nils", "Oona", "Perrin", "Quill", "Rowan", "Sorrel", "Tamsin",
    "Wren",
];

/// Time between inputs. The server runs 20 steps a second.
const STEP: Duration = Duration::from_millis(50);
/// Time between two people who join, because all start at the same place.
const JOIN_DELAY: Duration = Duration::from_millis(700);
/// Wait before joining again.
const RETRY_DELAY: Duration = Duration::from_secs(3);

/// Position updates in a second.
const RATE: f32 = 10.0;
/// People choose places this far from the player, in meters.
const NEAREST: f32 = 4.0;
const FARTHEST: f32 = 20.0;
/// Farther from the player than this, people hurry back.
const TOO_FAR: f64 = 30.0;
/// This close to a place counts as being there.
const ARRIVED: f64 = 2.0;
/// Seconds after which someone gives up on a place.
const LONGEST_WALK: f32 = 15.0;
/// Less movement than this between two position updates means something is in the way. A slow
/// stroll covers about 0.16.
const BLOCKED: f64 = 0.05;
/// Position updates to keep trying to jump over something.
const PATIENCE: u32 = 10;
/// How far to walk away from something that is too high. Varied, to get around small and large
/// things.
const SHORTEST_DETOUR: f32 = 4.0;
const LONGEST_DETOUR: f32 = 20.0;
/// Radians that someone can turn in one step.
const TURN: f64 = 0.2;
/// Someone far away who gets less than this many meters closer to the player in so many seconds
/// takes a long detour of up to so many meters, for example around a wide wall.
const PROGRESS: f64 = 5.0;
const PROGRESS_TIME: f32 = 20.0;
const LONG_DETOUR: f32 = 60.0;
/// Someone who stays within this many meters for this many seconds cannot get out.
const TRAP_SIZE: f64 = 3.0;
const TRAP_TIME: f32 = 60.0;

/// Lets people join the world at `url`, on one thread that runs until the program ends.
/// `player` holds where the player is, because the server tells nobody about someone far away.
pub fn start(
    url: String,
    player: watch::Receiver<Option<DVec2>>,
    player_name: &str,
    count: u8,
) -> Result<(), Box<dyn Error>> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    // The server trims names too.
    let player_name = player_name.trim().to_owned();
    std::thread::Builder::new()
        .name("strollers".to_owned())
        .spawn(move || {
            let people = names(&player_name, count).zip(0..);
            runtime.block_on(join_all(people.map(|(name, number)| {
                let (url, player) = (&url, &player);
                async move {
                    sleep(JOIN_DELAY * number).await;
                    let mut stroller = Stroller::new(name);
                    let mut join_name = name.to_owned();
                    let mut traps = 0;
                    loop {
                        // Whatever the problem is, the game goes on without this person.
                        let end = stroll(url, &join_name, player, &mut stroller).await;
                        if end.is_ok() {
                            // The server would put the same name back into the trap.
                            traps += 1;
                            join_name = format!("{name} {}", traps + 1);
                        }
                        sleep(RETRY_DELAY).await;
                    }
                }
            })));
        })?;
    Ok(())
}

fn names(player: &str, count: u8) -> impl Iterator<Item = &'static str> {
    let free = NAMES.into_iter().filter(move |name| *name != player);
    free.take(count.into())
}

/// Joins and walks around until the connection is lost or the person is trapped.
async fn stroll(
    url: &str,
    name: &str,
    player: &watch::Receiver<Option<DVec2>>,
    stroller: &mut Stroller,
) -> Result<(), Problem> {
    use server_message::Message;

    let (mut connection, _) = network::connect(url, name, &Login::None).await?;
    stroller.arrive();
    let mut last_number = 0;
    let mut steps = interval(STEP);
    steps.set_missed_tick_behavior(MissedTickBehavior::Skip);
    while !stroller.is_trapped() {
        tokio::select! {
            // The land shows only in where the person gets.
            message = network::next_message(&mut connection) => {
                if let Message::Positions(positions) = message?
                    && let Some(own) = positions.position
                {
                    let player = *player.borrow();
                    stroller.update(DVec2::new(own.x, own.z), player);
                }
            }
            _ = steps.tick() => {
                last_number += 1;
                let input = Input { number: last_number, ..stroller.step() };
                // If this fails, reading tells why.
                let _ = network::send(&mut connection, client_message::Message::Input(input)).await;
            }
        }
    }
    Ok(())
}

/// Decides where one person walks. Positions are along x and z.
struct Stroller {
    random: Random,
    yaw: f64,
    doing: Doing,
    position: Option<DVec2>,
    /// Where the player is, or where this person started while that is not known.
    center: Option<DVec2>,
    /// Position updates in a row without getting anywhere.
    blocked: u32,
    /// A place that this person was at, and the position updates spent close to it since.
    landmark: DVec2,
    lingered: u32,
    /// Position updates since this person was near the player or last checked for progress, and
    /// the position then.
    hurried: u32,
    checkpoint: DVec2,
}

#[derive(Clone, Copy)]
enum Doing {
    Standing {
        /// Position updates until walking on.
        left: u32,
    },
    Walking {
        to: DVec2,
        /// Part of full speed.
        pace: f64,
        /// Position updates until giving up.
        left: u32,
        /// Around something, so it may lead away from the player.
        detour: bool,
    },
}

impl Stroller {
    /// People with different names walk differently.
    fn new(name: &str) -> Self {
        let mut random = Random::from_text(name);
        Self {
            yaw: f64::from(random.fraction()) * TAU,
            random,
            doing: Doing::Standing { left: 0 },
            position: None,
            center: None,
            blocked: 0,
            landmark: DVec2::ZERO,
            lingered: 0,
            hurried: 0,
            checkpoint: DVec2::ZERO,
        }
    }

    /// Starts in a new place.
    fn arrive(&mut self) {
        self.doing = Doing::Standing { left: 0 };
        self.position = None;
        self.blocked = 0;
        self.lingered = 0;
        self.hurried = 0;
    }

    fn is_trapped(&self) -> bool {
        self.lingered > (TRAP_TIME * RATE) as u32
    }

    /// Takes in a position update. `player` is `None` before the player has joined.
    fn update(&mut self, position: DVec2, player: Option<DVec2>) {
        let last = self.position.replace(position).unwrap_or(position);
        let center = player.or(self.center).unwrap_or(position);
        self.center = Some(center);
        if position.distance(self.landmark) > TRAP_SIZE {
            self.landmark = position;
            self.lingered = 0;
        }
        self.lingered += 1;

        let is_far = position.distance(center) > TOO_FAR;
        if !is_far || self.hurried == 0 {
            self.checkpoint = position;
        }
        self.hurried = if is_far { self.hurried + 1 } else { 0 };
        if self.hurried > (PROGRESS_TIME * RATE) as u32 {
            self.hurried = 0;
            // Both to where the player is now, so that it does not matter if the player walks.
            let closer = self.checkpoint.distance(center) - position.distance(center);
            if closer < PROGRESS {
                // To one side of the way to the player.
                let way = center - position;
                let turn = way.x.atan2(-way.y) - self.yaw + self.random.pick(&[-1.5, 1.5]);
                self.detour(position, turn, LONG_DETOUR, true);
                return;
            }
        }
        match &mut self.doing {
            Doing::Standing { left } => {
                if *left == 0 || is_far {
                    self.walk_near(center, is_far);
                } else {
                    *left -= 1;
                }
            }
            Doing::Walking {
                to, left, detour, ..
            } => {
                let is_outdated = !*detour && to.distance(center) > TOO_FAR;
                if *left == 0 || is_outdated || position.distance(*to) < ARRIVED {
                    if is_far || self.random.fraction() < 0.3 {
                        self.walk_near(center, is_far);
                    } else {
                        let left = self.updates(2.0, 7.0);
                        self.doing = Doing::Standing { left };
                    }
                    self.blocked = 0;
                    return;
                }
                *left -= 1;
                if position.distance(last) > BLOCKED {
                    self.blocked = 0;
                    return;
                }
                self.blocked += 1;
                if self.blocked > PATIENCE {
                    let side = self.random.pick(&[-1.0, 1.0]);
                    let turn = side * f64::from(1.5 + self.random.fraction());
                    self.detour(position, turn, LONGEST_DETOUR, is_far);
                }
            }
        }
    }

    /// Walks to some place around the player.
    fn walk_near(&mut self, center: DVec2, hurry: bool) {
        let angle = f64::from(self.random.fraction()) * TAU;
        // Every spot in the ring is equally likely.
        let (near, far) = (NEAREST * NEAREST, FARTHEST * FARTHEST);
        let distance = (near + self.random.fraction() * (far - near)).sqrt();
        let to = center + direction(angle) * f64::from(distance);
        self.walk(to, hurry, false);
    }

    /// Walks away for some distance, turned from where this person looks.
    fn detour(&mut self, position: DVec2, turn: f64, longest: f32, hurry: bool) {
        let distance = SHORTEST_DETOUR + self.random.fraction() * (longest - SHORTEST_DETOUR);
        let to = position + direction(self.yaw + turn) * f64::from(distance);
        self.blocked = 0;
        self.walk(to, hurry, true);
    }

    fn walk(&mut self, to: DVec2, hurry: bool, detour: bool) {
        let pace = 0.35 + 0.25 * f64::from(self.random.fraction());
        self.doing = Doing::Walking {
            to,
            pace: if hurry { 1.0 } else { pace },
            left: (LONGEST_WALK * RATE) as u32,
            detour,
        };
    }

    /// A random number of position updates that take from `min` to `max` seconds.
    fn updates(&mut self, min: f32, max: f32) -> u32 {
        ((min + self.random.fraction() * (max - min)) * RATE) as u32
    }

    /// The input for the next step, without its number.
    fn step(&mut self) -> Input {
        let mut input = Input::default();
        if let (Doing::Walking { to, pace, .. }, Some(position)) = (self.doing, self.position) {
            let way = to - position;
            let turn = (way.x.atan2(-way.y) - self.yaw + PI).rem_euclid(TAU) - PI;
            self.yaw += turn.clamp(-TURN, TURN);
            input.forward = pace;
            // Updates can come unevenly, so one without movement means nothing.
            input.jump = self.blocked > 1;
        }
        input.yaw = self.yaw;
        input
    }
}

/// Where someone with this yaw looks.
fn direction(yaw: f64) -> DVec2 {
    DVec2::new(yaw.sin(), -yaw.cos())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::{HashMap, HashSet};

    use game_core::catalog::{Catalog, ItemNumbers};
    use game_core::movement::{self, Player, Settings, Space, Spaces};
    use game_core::position::BlockPos;
    use game_core::worldgen::{self, WorldGenerator};
    use game_draw::PEOPLE;

    use super::*;
    use crate::world::tests::{ITEMS, MOVEMENT, RECIPES};

    const WORLDGEN: &str = include_str!("../../../data/worldgen.toml");
    /// Blocks a second.
    const WALK_SPEED: f64 = 4.5;
    const START: DVec2 = DVec2::new(1000.5, 1000.5);
    const GROUND: u32 = 60;

    /// Lets someone stroll and returns the position in every update.
    fn go(
        stroller: &mut Stroller,
        mut body: Player,
        seconds: u32,
        player: impl Fn(u32) -> Option<DVec2>,
        is_solid: impl Fn(BlockPos) -> bool,
    ) -> Vec<DVec2> {
        let settings = Settings::parse(MOVEMENT).unwrap();
        let space = |pos| {
            if is_solid(pos) {
                Space::Solid
            } else {
                Space::Free
            }
        };
        (0..seconds * RATE as u32)
            .map(|update| {
                let position = DVec2::new(body.position[0], body.position[2]);
                stroller.update(position, player(update));
                for _ in 0..2 {
                    let input = stroller.step();
                    let input = movement::Input {
                        right: input.right,
                        forward: input.forward,
                        jump: input.jump,
                        yaw: input.yaw,
                        pitch: input.pitch,
                        fly: None,
                    };
                    body = movement::step(&settings, body, input, space);
                }
                position
            })
            .collect()
    }

    /// Lets someone stroll on flat ground with walls, and returns the position in every update.
    fn walk(
        stroller: &mut Stroller,
        seconds: u32,
        player: impl Fn(u32) -> Option<DVec2>,
        is_wall: impl Fn(u32, u32) -> bool,
    ) -> Vec<DVec2> {
        let body = Player {
            position: [START.x, f64::from(GROUND), START.y],
            velocity: [0.0; 3],
            on_ground: true,
        };
        go(stroller, body, seconds, player, |pos| {
            pos.y() < GROUND || (pos.y() < GROUND + 2 && is_wall(pos.x(), pos.z()))
        })
    }

    /// Lets people follow a player who walks straight on for `walk` seconds on generated land
    /// and then stands still for `wait` seconds. Returns how long each of them then took to be
    /// back for good.
    fn come_back(seed: u64, angle: f64, walk: u32, wait: u32) -> Vec<f64> {
        let catalog = Catalog::parse(ITEMS, RECIPES).unwrap();
        let mut numbers = ItemNumbers::default();
        numbers.extend(&catalog).unwrap();
        let settings = worldgen::Settings::parse(WORLDGEN, &catalog).unwrap();
        let generator = WorldGenerator::new(seed, &settings, &numbers).unwrap();
        let spaces = Spaces::new(&catalog, &numbers);
        let chunks = RefCell::new(HashMap::new());
        let is_solid = |pos: BlockPos| {
            let mut chunks = chunks.borrow_mut();
            let chunk = (chunks.entry(pos.chunk())).or_insert_with(|| generator.chunk(pos.chunk()));
            spaces.is_solid(Some(chunk.get(pos.local())))
        };
        let spawn = generator.spawn();
        let start = DVec2::new(f64::from(spawn.x()) + 0.5, f64::from(spawn.z()) + 0.5);
        let body = Player {
            position: [start.x, f64::from(spawn.y()), start.y],
            velocity: [0.0; 3],
            on_ground: true,
        };
        let player = |update: u32| {
            let seconds = f64::from(update.min(walk * RATE as u32)) / f64::from(RATE);
            start + direction(angle) * WALK_SPEED * seconds
        };
        let end = player(u32::MAX);
        let come_back = |name| {
            let known = |update| Some(player(update));
            let path = go(&mut Stroller::new(name), body, walk + wait, known, is_solid);
            let away = path
                .iter()
                .rposition(|at| at.distance(end) > TOO_FAR + 10.0);
            away.map_or(0.0, |at| at as f64 / f64::from(RATE) - f64::from(walk))
        };
        NAMES.into_iter().map(come_back).collect()
    }

    #[test]
    fn everyone_comes_back_after_a_long_walk_out_of_sight() {
        for angle in [0.25, 0.75, 1.25] {
            let times = come_back(1, angle * PI, 300, 300);
            let slowest = times.into_iter().fold(0.0, f64::max);
            println!("the slowest took {slowest:.0} s");
            assert!(slowest < 240.0, "{slowest}");
        }
    }

    #[test]
    fn people_find_a_way_around_a_wide_wall() {
        let start = START.floor().as_ivec2();
        let is_wall = |x: u32, z: u32| z as i32 == start.y + 10 && (x as i32 - start.x).abs() <= 30;
        let player = START + DVec2::new(0.0, 60.0);
        for name in NAMES {
            let path = walk(&mut Stroller::new(name), 300, |_| Some(player), is_wall);
            let is_near = |at: &DVec2| at.distance(player) < TOO_FAR;
            assert!(path.iter().any(is_near), "{name}");
        }
    }

    #[test]
    fn people_stay_near_and_pause_and_differ() {
        let paths =
            NAMES.map(|name| walk(&mut Stroller::new(name), 300, |_| Some(START), |_, _| false));
        for (name, path) in NAMES.iter().zip(&paths) {
            let farthest = path.iter().map(|at| at.distance(START)).fold(0.0, f64::max);
            assert!((10.0..TOO_FAR).contains(&farthest), "{name}: {farthest}");
            let still = path.windows(2).filter(|pair| pair[0] == pair[1]).count();
            let still = still as f64 / path.len() as f64;
            assert!((0.1..0.7).contains(&still), "{name}: {still}");
        }
        // Everyone is somewhere else most of the time.
        for (index, path) in paths.iter().enumerate() {
            for other in &paths[..index] {
                let pairs = path.iter().zip(other);
                let close = pairs.filter(|(a, b)| a.distance(**b) < 2.0).count();
                assert!(close * 4 < path.len(), "{close}");
            }
        }
    }

    #[test]
    fn people_follow_a_player_who_moved_on() {
        let there = START + DVec2::new(100.0, 40.0);
        for name in NAMES {
            let path = walk(&mut Stroller::new(name), 90, |_| Some(there), |_, _| false);
            let distance = path[path.len() - 1].distance(there);
            assert!(distance < TOO_FAR, "{name}: {distance}");
        }
    }

    #[test]
    fn people_get_out_of_a_corner() {
        // Two walls that are too high to jump over, between the start and the player.
        let start = START.floor().as_ivec2();
        let is_wall = |x: u32, z: u32| {
            let (x, z) = (x as i32 - start.x, z as i32 - start.y);
            (x == 2 && (-6..=2).contains(&z)) || (z == 2 && (-6..=2).contains(&x))
        };
        let player = START + DVec2::splat(25.0);
        for name in NAMES {
            let path = walk(&mut Stroller::new(name), 120, |_| Some(player), is_wall);
            let is_past = |at: &DVec2| at.distance(player) < 20.0;
            assert!(path.iter().any(is_past), "{name}");
        }
    }

    #[test]
    fn only_someone_in_a_pit_is_trapped() {
        let start = START.floor().as_uvec2();
        for name in NAMES {
            let mut free = Stroller::new(name);
            walk(&mut free, 300, |_| Some(START), |_, _| false);
            assert!(!free.is_trapped(), "{name}");

            let mut trapped = Stroller::new(name);
            let is_wall = |x, z| (x, z) != (start.x, start.y);
            walk(&mut trapped, 70, |_| Some(START), is_wall);
            assert!(trapped.is_trapped(), "{name}");
            trapped.arrive();
            assert!(!trapped.is_trapped());
        }
    }

    #[test]
    fn everyone_has_a_name_and_look_of_their_own() {
        let mut looks = HashSet::new();
        for name in NAMES.into_iter().chain(["Player"]) {
            let look = PEOPLE.look_of(name);
            let visible = (look.top.color.0, look.hair, look.hair_color);
            assert!(looks.insert(visible), "{name} looks like someone else");
        }
        for player in ["Player", NAMES[0], NAMES[7]] {
            let names: HashSet<_> = names(player, MAX_COUNT).collect();
            assert_eq!(names.len(), usize::from(MAX_COUNT));
            assert!(!names.contains(player));
        }
    }
}
