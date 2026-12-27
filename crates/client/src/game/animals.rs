//! Where to draw the animals of herds, and how they hold themselves. The server says where each one
//! starts to walk to, and everything until the next time follows from that.

use std::collections::{HashMap, HashSet};
use std::f32::consts::{PI, TAU};
use std::time::{Duration, Instant};

use game_core::block::Facing;
use game_core::herds::Stand;
use game_core::position::{BlockPos, PlotPos};
use game_draw::{Bearing, Column, Figure};
use glam::{DVec3, Vec3};

use crate::network::Animal;

/// How long an animal takes to turn, and to lift its head.
const TURN: f32 = 0.4;
/// An animal that is this far from where it was has not walked there, so it does not glide.
const FARTHEST_GLIDE: f32 = 3.0;
/// How long an animal grazes, or looks around, before it does something else.
const MOOD: f32 = 5.0;
/// How often it grazes while it stands.
const GRAZES: f32 = 0.7;
/// How many flakes of wool fly when an animal is shorn, and how long.
const FLAKES: usize = 9;
const FLIGHT: Duration = Duration::from_millis(1400);
/// The steps get larger and smaller over so many blocks.
const START: f32 = 0.3;

/// The animals in the land that is here.
pub struct Animals {
    /// By ID.
    tracks: HashMap<u32, Track>,
    /// In blocks per second.
    speed: f64,
    /// Where and when animals were shorn just now.
    flakes: Vec<(Vec3, Instant)>,
    /// What an animal does while it stands depends on the time since then.
    since: Instant,
}

struct Track {
    animal: Animal,
    received: Instant,
    /// How it held itself then, and how far it was from where it should have been.
    before: Pose,
    glide: Vec3,
}

#[derive(Clone, Copy)]
struct Pose {
    feet: Vec3,
    yaw: f32,
    grazing: f32,
    turn: f32,
}

impl Animals {
    pub fn new(speed: f64) -> Self {
        Self {
            tracks: HashMap::new(),
            speed,
            flakes: Vec::new(),
            since: Instant::now(),
        }
    }

    /// Takes in news of an animal. Returns whether it was shorn just now.
    pub fn update(&mut self, animal: Animal) -> bool {
        let now = animal.received;
        let old = self.tracks.get(&animal.id);
        let had_wool = old.is_some_and(|old| old.animal.regrown.is_none());
        let is_new = had_wool && animal.regrown.is_some();
        let before = old.map(|old| self.pose(old, now));
        let id = animal.id;
        let mut track = Track {
            received: now,
            before: Pose {
                feet: Vec3::ZERO,
                yaw: yaw_of(animal.walk.at(0.0).facing),
                grazing: 0.0,
                turn: 0.0,
            },
            glide: Vec3::ZERO,
            animal,
        };
        if let Some(before) = before {
            let glide = before.feet - self.pose(&track, now).feet;
            if glide.length() < FARTHEST_GLIDE {
                track.glide = glide;
            }
            track.before = before;
        }
        if is_new {
            let at = track.middle(self.way(&track, now));
            self.flakes.retain(|(_, start)| now - *start < FLIGHT);
            self.flakes.push((at, now));
        }
        self.tracks.insert(id, track);
        is_new
    }

    /// The land of a column is gone, and its animals with it.
    pub fn drop_column(&mut self, column: Column) {
        (self.tracks).retain(|_, track| {
            let plot = track.animal.walk.end().plot();
            // A plot is as large as a column.
            Column::new(plot.x() as i32, plot.z() as i32) != column
        });
    }

    /// How many blocks of its way an animal has gone.
    fn way(&self, track: &Track, now: Instant) -> f64 {
        let seconds = now.saturating_duration_since(track.animal.started);
        seconds.as_secs_f64() * self.speed
    }

    fn pose(&self, track: &Track, now: Instant) -> Pose {
        let walk = &track.animal.walk;
        let way = self.way(track, now).min(walk.length());
        let since_news = now.saturating_duration_since(track.received).as_secs_f32();
        let news = smooth(since_news / TURN);
        let feet = DVec3::from(walk.at(way).position).as_vec3() + track.glide * (1.0 - news);

        // It turns to each part of its way at the start of that, and to the first when it is known.
        let step = way.floor();
        let (from, part) = if step == 0.0 {
            (track.before.yaw, news)
        } else {
            let since = now.saturating_duration_since(track.animal.started);
            let turning = since.as_secs_f64() - step / self.speed;
            let from = yaw_of(walk.at(step - 0.5).facing);
            (from, smooth(turning as f32 / TURN))
        };
        let to = yaw_of(walk.at(way).facing);
        let yaw = from + ((to - from + PI).rem_euclid(TAU) - PI) * part;

        let (grazing, turn) = self.mood(track, now);
        let blend = |from: f32, to: f32| from + (to - from) * news;
        Pose {
            feet,
            yaw,
            grazing: blend(track.before.grazing, grazing),
            turn: blend(track.before.turn, turn),
        }
    }

    /// How far the head is down, and where it is turned to. Every few seconds, an animal that stands
    /// chooses again.
    fn mood(&self, track: &Track, now: Instant) -> (f32, f32) {
        let Animal {
            id, started, walk, ..
        } = &track.animal;
        let walking = Duration::from_secs_f64(walk.length() / self.speed);
        let stands = now.saturating_duration_since(*started + walking);
        if stands.is_zero() {
            return (0.0, 0.0);
        }
        // Not all at the same time.
        let own = (*id as f32 * 0.618_034).fract();
        let time = now.saturating_duration_since(self.since).as_secs_f32() / MOOD + own;
        let chance = ((time.floor() * 0.754_878 + own) * 7.0).fract();
        // Down and up again within the same mood.
        let ends = time.fract().min(1.0 - time.fract()) * MOOD / 0.8;
        let part = smooth(ends).min(smooth(stands.as_secs_f32()));
        if chance < GRAZES {
            (part, 0.0)
        } else {
            let side = (chance - GRAZES) / (1.0 - GRAZES);
            (0.0, part * (2.0 * side - 1.0))
        }
    }

    /// Where every animal is now, by ID, for looks that meet them.
    pub fn stands(&self, now: Instant) -> impl Iterator<Item = (u32, Stand)> {
        (self.tracks.iter()).map(move |(id, track)| (*id, track.stand(self.way(track, now))))
    }

    /// Where the middle of an animal is, if it is here and has its wool.
    pub fn with_wool(&self, id: u32, now: Instant) -> Option<Vec3> {
        let track = self
            .tracks
            .get(&id)
            .filter(|track| track.animal.regrown.is_none())?;
        Some(track.middle(self.way(track, now)))
    }

    /// How long until an animal has its wool back, if it has none.
    pub fn regrows(&self, id: u32, now: Instant) -> Option<Duration> {
        let regrown = self.tracks.get(&id)?.animal.regrown?;
        Some(regrown.saturating_duration_since(now))
    }

    /// Where an animal stays after its walk.
    pub fn place(&self, id: u32) -> Option<BlockPos> {
        Some(self.tracks.get(&id)?.animal.walk.end())
    }

    /// The plots of all herds that are here.
    pub fn plots(&self) -> HashSet<PlotPos> {
        let tracks = self.tracks.values();
        tracks.map(|track| track.animal.walk.end().plot()).collect()
    }

    pub fn figures(&self, now: Instant) -> impl Iterator<Item = Figure> {
        let flakes = self.flakes.iter().flat_map(move |(at, start)| {
            let part = now
                .saturating_duration_since(*start)
                .div_duration_f32(FLIGHT);
            let count = if part < 1.0 { FLAKES } else { 0 };
            (0..count).map(move |index| flake(*at, index, part))
        });
        let animals = self.tracks.iter().map(move |(id, track)| {
            let Pose {
                feet,
                yaw,
                grazing,
                turn,
            } = self.pose(track, now);
            let length = track.animal.walk.length() as f32;
            let way = (self.way(track, now) as f32).min(length);
            let bearing = Bearing {
                // Some are a little smaller.
                size: 0.92 + 0.1 * (*id as f32 * 0.381_966).fract(),
                turn,
                grazing,
                // Two steps are as long as a block, so the feet do not slide.
                phase: way.fract(),
                pace: (way.min(length - way) / START).min(1.0),
            };
            Figure::animal(feet, yaw, &bearing)
        });
        animals.chain(flakes)
    }
}

impl Track {
    fn stand(&self, way: f64) -> Stand {
        self.animal.walk.at(way)
    }

    fn middle(&self, way: f64) -> Vec3 {
        DVec3::from(self.stand(way).position).as_vec3() + 0.6 * Vec3::Y
    }
}

/// One of the flakes that fly from here. They burst out, sink slowly and get smaller at the end.
/// `part` is how much of its flight is over.
pub fn flake(from: Vec3, index: usize, part: f32) -> Figure {
    let other = (index as f32 * 0.618_034).fract();
    let around = TAU * index as f32 / FLAKES as f32 + other;
    let out = 0.3 + (0.45 + 0.35 * other) * (1.0 - (1.0 - part).powi(3));
    let up = 0.15 + (0.9 + 0.5 * other) * part - 1.5 * part * part;
    let at = from + Vec3::new(around.cos() * out, up, around.sin() * out);
    let size = (0.09 + 0.07 * other) * ((1.0 - part) / 0.3).min(1.0);
    Figure::flake(at, size, around + 3.0 * part)
}

/// From 0 to 1, slowly at both ends.
fn smooth(part: f32) -> f32 {
    let part = part.clamp(0.0, 1.0);
    part * part * (3.0 - 2.0 * part)
}

/// In radians, growing to the right, and 0 along negative z.
fn yaw_of(facing: Facing) -> f32 {
    let [x, _, z] = facing.direction();
    (x as f32).atan2(-z as f32)
}

#[cfg(test)]
mod tests {
    use game_core::herds::Walk;

    use super::*;

    const SPEED: f64 = 1.0;

    fn place(x: i32, y: i32, z: i32) -> BlockPos {
        BlockPos::new(x, y, z).unwrap()
    }

    fn animal(walk: Walk, started: Instant, received: Instant) -> Animal {
        Animal {
            id: 1,
            regrown: None,
            walk,
            started,
            received,
        }
    }

    fn pose(animals: &Animals, now: Instant) -> Pose {
        animals.pose(&animals.tracks[&1], now)
    }

    #[test]
    fn an_animal_walks_and_turns_evenly_from_one_walk_to_the_next() {
        let start = Instant::now();
        let at = |seconds: f32| start + Duration::from_secs_f32(seconds);
        let mut animals = Animals::new(SPEED);
        // Up a step and around a corner, and later back, which it hears of a little late.
        let there = [(5, 7, 5), (6, 7, 5), (6, 8, 6), (6, 8, 7)];
        let there: Vec<_> = there.map(|(x, y, z)| place(x, y, z)).into();
        let back: Vec<_> = there.iter().copied().rev().collect();
        let news = [
            (0.0, 0.0, Walk::standing(there[0], Facing::North)),
            (1.0, 1.0, Walk::new(there, Facing::South).unwrap()),
            (5.0, 5.1, Walk::new(back.clone(), Facing::West).unwrap()),
            // It is stopped on its way.
            (
                5.0,
                6.6,
                Walk::new(back[..3].to_vec(), Facing::West).unwrap(),
            ),
        ];
        let mut news = news.into_iter().peekable();
        let mut last: Option<Pose> = None;
        for step in 0..1000 {
            let time = step as f32 / 100.0;
            if let Some((started, _, walk)) = news.next_if(|(_, received, _)| *received <= time) {
                animals.update(animal(walk, at(started), at(time)));
            }
            let now = pose(&animals, at(time));
            if let Some(last) = last {
                let moved = (now.feet - last.feet).length();
                assert!(moved < 0.06, "{time}: {moved}");
                let turned = (now.yaw - last.yaw + PI).rem_euclid(TAU) - PI;
                assert!(turned.abs() < 0.13, "{time}: {turned}");
                assert!((now.grazing - last.grazing).abs() < 0.05, "{time}");
                assert!((now.turn - last.turn).abs() < 0.05, "{time}");
            }
            last = Some(now);
        }
        let end = last.unwrap();
        assert_eq!(end.feet, Vec3::new(6.5, 7.0, 5.5));
    }

    #[test]
    fn an_animal_that_was_moved_far_is_there_at_once() {
        let now = Instant::now();
        let mut animals = Animals::new(SPEED);
        animals.update(animal(
            Walk::standing(place(5, 7, 5), Facing::East),
            now,
            now,
        ));
        animals.update(animal(
            Walk::standing(place(5, 27, 5), Facing::East),
            now,
            now,
        ));
        assert_eq!(pose(&animals, now).feet, Vec3::new(5.5, 27.0, 5.5));
        // It goes with its land.
        animals.drop_column(Column::new(1, 0));
        assert_eq!(animals.stands(now).count(), 1);
        animals.drop_column(Column::new(0, 0));
        assert_eq!(animals.stands(now).count(), 0);
    }

    #[test]
    fn flakes_fly_when_an_animal_is_shorn_and_its_wool_comes_back() {
        let start = Instant::now();
        let at = |seconds: f32| start + Duration::from_secs_f32(seconds);
        let standing = |time: f32, regrown| Animal {
            regrown,
            ..animal(
                Walk::standing(place(5, 7, 5), Facing::East),
                at(0.0),
                at(time),
            )
        };
        let mut animals = Animals::new(SPEED);
        // One that was shorn before the player came.
        assert!(!animals.update(standing(0.0, Some(at(60.0)))));
        assert_eq!(animals.figures(at(0.1)).count(), 1);
        assert!(!animals.update(standing(1.0, None)));
        assert_eq!(animals.regrows(1, at(1.0)), None);

        assert!(animals.update(standing(2.0, Some(at(62.0)))));
        assert_eq!(animals.figures(at(2.1)).count(), 1 + FLAKES);
        assert_eq!(animals.figures(at(4.0)).count(), 1);
        assert_eq!(animals.regrows(1, at(12.0)), Some(Duration::from_secs(50)));
        assert_eq!(animals.with_wool(1, at(12.0)), None);
        // Other news of it is not another shearing.
        assert!(!animals.update(standing(5.0, Some(at(62.0)))));
    }
}
