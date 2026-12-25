//! Where to draw the other players. They are shown a little in the past, so that there is
//! almost always a later position to move toward.

use std::collections::{HashMap, VecDeque};
use std::f32::consts::{PI, TAU};
use std::time::{Duration, Instant};

use glam::Vec3;

use crate::network::OtherPlayer;
use crate::pose::Walk;

/// How far in the past to show others. Updates come every 100 ms, and some a little late.
const DELAY: Duration = Duration::from_millis(150);

/// What the server said about the others lately.
#[derive(Default)]
pub struct Players {
    /// By ID.
    tracks: HashMap<u32, Track>,
}

#[derive(Default)]
struct Track {
    /// When each position arrived, oldest first. Never empty.
    positions: VecDeque<(Instant, OtherPlayer)>,
    walk: Walk,
}

impl Players {
    /// Takes in an update. Who is not in it is out of sight.
    pub fn update(&mut self, received: Instant, others: &[OtherPlayer]) {
        let mut before = std::mem::take(&mut self.tracks);
        for other in others {
            let mut track = before.remove(&other.id).unwrap_or_default();
            // Of the positions that are already in the past, only the last is still needed.
            let positions = &mut track.positions;
            while (positions.get(1)).is_some_and(|(at, _)| *at + DELAY <= received) {
                positions.pop_front();
            }
            positions.push_back((received, *other));
            self.tracks.insert(other.id, track);
        }
    }

    /// Moves everyone's legs on for a new frame. `in_air` tells whether there is no ground
    /// under someone's feet.
    pub fn walk(&mut self, now: Instant, in_air: impl Fn(Vec3) -> bool) {
        for track in self.tracks.values_mut() {
            let OtherPlayer { position, yaw, .. } = position_at(&track.positions, now);
            track.walk.advance(now, position, yaw, in_air(position));
        }
    }

    /// Where the others are to be drawn now and how they walk, in no particular order.
    pub fn at(&self, now: Instant) -> impl Iterator<Item = (OtherPlayer, &Walk)> {
        (self.tracks.values()).map(move |track| (position_at(&track.positions, now), &track.walk))
    }
}

fn position_at(positions: &VecDeque<(Instant, OtherPlayer)>, now: Instant) -> OtherPlayer {
    match positions.iter().position(|(at, _)| *at + DELAY > now) {
        // Nothing newer has arrived, so stay at the last position.
        None => positions[positions.len() - 1].1,
        Some(0) => positions[0].1,
        Some(next) => {
            let (from, to) = (positions[next - 1], positions[next]);
            let passed = now.saturating_duration_since(from.0 + DELAY);
            between(from.1, to.1, passed.div_duration_f32(to.0 - from.0))
        }
    }
}

fn between(from: OtherPlayer, to: OtherPlayer, part: f32) -> OtherPlayer {
    // The short way round, from half a turn left to half a turn right.
    let turn = (to.yaw - from.yaw + PI).rem_euclid(TAU) - PI;
    OtherPlayer {
        id: to.id,
        position: from.position.lerp(to.position, part),
        yaw: from.yaw + turn * part,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UPDATE: Duration = Duration::from_millis(100);

    fn player(id: u32, x: f32, yaw: f32) -> OtherPlayer {
        OtherPlayer {
            id,
            position: Vec3::new(x, 0.0, 0.0),
            yaw,
        }
    }

    #[test]
    fn others_move_evenly_between_updates() {
        let start = Instant::now();
        let mut players = Players::default();
        let mut last = 0.0;
        for step in 0..100_u32 {
            let now = start + Duration::from_millis(10) * step;
            if step.is_multiple_of(10) {
                players.update(now, &[player(1, step as f32 / 10.0, 0.0)]);
            }
            let x = players.at(now).next().unwrap().0.position.x;
            if step > 15 {
                assert!((x - last - 0.1).abs() < 0.001, "{last} to {x} at {step}");
            }
            last = x;
        }
        // Without updates, they stop at the last position.
        let later = players.at(start + UPDATE * 50).next().unwrap().0;
        assert_eq!(later.position.x, 9.0);
    }

    #[test]
    fn others_turn_the_short_way_round() {
        let start = Instant::now();
        for (from, to) in [(0.1, TAU - 0.1), (TAU - 0.1, 0.1)] {
            let mut players = Players::default();
            players.update(start, &[player(1, 0.0, from)]);
            players.update(start + UPDATE, &[player(1, 0.0, to)]);

            let halfway = start + DELAY + UPDATE / 2;
            let halfway = players.at(halfway).next().unwrap().0;
            assert!(halfway.yaw.sin().abs() < 0.001, "{}", halfway.yaw);
            assert!(halfway.yaw.cos() > 0.0);
        }
    }

    #[test]
    fn who_is_missing_from_an_update_disappears() {
        let start = Instant::now();
        let mut players = Players::default();
        players.update(start, &[player(1, 0.0, 0.0), player(2, 0.0, 0.0)]);
        players.update(start + UPDATE, &[player(2, 0.0, 0.0)]);

        let seen = players.at(start + UPDATE);
        let seen: Vec<_> = seen.map(|(other, _)| other.id).collect();
        assert_eq!(seen, [2]);
    }
}
