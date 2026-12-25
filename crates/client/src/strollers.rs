//! People who stroll around near the player in a solo game, for looking at graphics. They join
//! like any other player.

use std::error::Error;
use std::f64::consts::{PI, TAU};
use std::time::Duration;

use futures_util::future::join_all;
use game_proto::{Input, client_message, server_message};
use glam::DVec2;
use tokio::time::{MissedTickBehavior, interval, sleep};

use crate::network::{self, Problem};
use crate::random::Random;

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
/// Someone who stays within this many meters for this many seconds cannot get out.
const TRAP_SIZE: f64 = 3.0;
const TRAP_TIME: f32 = 60.0;

/// Lets people join the world at `url`, on one thread that runs until the program ends.
pub fn start(url: String, player: &str, count: u8) -> Result<(), Box<dyn Error>> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    // The server trims names too.
    let player = player.trim().to_owned();
    std::thread::Builder::new()
        .name("strollers".to_owned())
        .spawn(move || {
            let people = names(&player, count).zip(0..);
            runtime.block_on(join_all(people.map(|(name, number)| {
                let (url, player) = (&url, &player);
                async move {
                    sleep(JOIN_DELAY * number).await;
                    let mut stroller = Stroller::new(name);
                    loop {
                        // Whatever the problem is, the game goes on without this person.
                        let _ = stroll(url, name, player, &mut stroller).await;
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
    player: &str,
    stroller: &mut Stroller,
) -> Result<(), Problem> {
    use server_message::Message;

    let (mut connection, _) = network::connect(url, name).await?;
    stroller.arrive();
    let mut player_id = None;
    let mut last_number = 0;
    let mut steps = interval(STEP);
    steps.set_missed_tick_behavior(MissedTickBehavior::Skip);
    while !stroller.is_trapped() {
        tokio::select! {
            message = network::next_message(&mut connection) => match message? {
                Message::PlayerList(list) => {
                    let found = list.players.iter().find(|other| other.name == player);
                    player_id = found.map(|other| other.id);
                }
                Message::Positions(positions) => {
                    let seen = (positions.others.iter())
                        .find(|other| Some(other.id) == player_id)
                        .map(|other| DVec2::new(other.x.into(), other.z.into()));
                    if let Some(own) = positions.position {
                        stroller.update(DVec2::new(own.x, own.z), seen);
                    }
                }
                // The land shows only in where the person gets.
                _ => {}
            },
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
    /// Where the player was last seen, or where this person started.
    center: Option<DVec2>,
    /// Position updates in a row without getting anywhere.
    blocked: u32,
    /// A place that this person was at, and the position updates spent close to it since.
    landmark: DVec2,
    lingered: u32,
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
            yaw: f64::from(random.next()) * TAU,
            random,
            doing: Doing::Standing { left: 0 },
            position: None,
            center: None,
            blocked: 0,
            landmark: DVec2::ZERO,
            lingered: 0,
        }
    }

    /// Starts in a new place, but still knows where the player was.
    fn arrive(&mut self) {
        self.doing = Doing::Standing { left: 0 };
        self.position = None;
        self.blocked = 0;
        self.lingered = 0;
    }

    fn is_trapped(&self) -> bool {
        self.lingered > (TRAP_TIME * RATE) as u32
    }

    /// Takes in a position update. `player` is `None` if the player is out of sight.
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
                    if is_far || self.random.next() < 0.3 {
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
                    self.blocked = 0;
                    let side = self.random.pick(&[-1.0, 1.0]);
                    let turn = side * f64::from(1.5 + self.random.next());
                    let more = self.random.next() * (LONGEST_DETOUR - SHORTEST_DETOUR);
                    let distance = f64::from(SHORTEST_DETOUR + more);
                    let to = position + direction(self.yaw + turn) * distance;
                    self.walk(to, is_far, true);
                }
            }
        }
    }

    /// Walks to some place around the player.
    fn walk_near(&mut self, center: DVec2, hurry: bool) {
        let angle = f64::from(self.random.next()) * TAU;
        // Every spot in the ring is equally likely.
        let (near, far) = (NEAREST * NEAREST, FARTHEST * FARTHEST);
        let distance = (near + self.random.next() * (far - near)).sqrt();
        let to = center + direction(angle) * f64::from(distance);
        self.walk(to, hurry, false);
    }

    fn walk(&mut self, to: DVec2, hurry: bool, detour: bool) {
        let pace = 0.35 + 0.25 * f64::from(self.random.next());
        self.doing = Doing::Walking {
            to,
            pace: if hurry { 1.0 } else { pace },
            left: (LONGEST_WALK * RATE) as u32,
            detour,
        };
    }

    /// A random number of position updates that take from `min` to `max` seconds.
    fn updates(&mut self, min: f32, max: f32) -> u32 {
        ((min + self.random.next() * (max - min)) * RATE) as u32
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
    use std::collections::HashSet;

    use game_core::movement::{self, Player, Settings};
    use game_core::position::BlockPos;

    use super::*;
    use crate::people::PEOPLE;
    use crate::world::tests::MOVEMENT;

    const START: DVec2 = DVec2::new(1000.5, 1000.5);
    const GROUND: u32 = 60;

    /// Lets someone stroll on flat ground with walls, and returns the position in every update.
    fn walk(
        stroller: &mut Stroller,
        seconds: u32,
        player: impl Fn(u32) -> Option<DVec2>,
        is_wall: impl Fn(u32, u32) -> bool,
    ) -> Vec<DVec2> {
        let settings = Settings::parse(MOVEMENT).unwrap();
        let mut body = Player {
            position: [START.x, f64::from(GROUND), START.y],
            velocity: [0.0; 3],
            on_ground: true,
        };
        let is_solid =
            |pos: BlockPos| pos.y() < GROUND || (pos.y() < GROUND + 2 && is_wall(pos.x(), pos.z()));
        let updates = seconds * RATE as u32;
        (0..updates)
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
                    };
                    body = movement::step(&settings, body, input, is_solid);
                }
                position
            })
            .collect()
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
        // In sight only for a moment, then too far away.
        let player = |update| (update < 20).then_some(there);
        for name in NAMES {
            let path = walk(&mut Stroller::new(name), 90, player, |_, _| false);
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
