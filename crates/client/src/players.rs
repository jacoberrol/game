//! Where to draw the other players. They are shown a little in the past, so that there is
//! almost always a later position to move toward.

use std::collections::{HashMap, VecDeque};
use std::f32::consts::{PI, TAU};
use std::time::{Duration, Instant};

use crate::network::OtherPlayer;

/// How far in the past to show others. Updates come every 100 ms, and some a little late.
const DELAY: Duration = Duration::from_millis(150);

/// What the server said about the others lately.
#[derive(Default)]
pub struct Players {
    /// By ID: when each position arrived, oldest first. Never empty.
    tracks: HashMap<u32, VecDeque<(Instant, OtherPlayer)>>,
}

impl Players {
    /// Takes in an update. Who is not in it is out of sight.
    pub fn update(&mut self, received: Instant, others: &[OtherPlayer]) {
        let mut before = std::mem::take(&mut self.tracks);
        for other in others {
            let mut track = before.remove(&other.id).unwrap_or_default();
            // Of the positions that are already in the past, only the last is still needed.
            while (track.get(1)).is_some_and(|(at, _)| *at + DELAY <= received) {
                track.pop_front();
            }
            track.push_back((received, *other));
            self.tracks.insert(other.id, track);
        }
    }

    /// Where the others are to be drawn now, in no particular order.
    pub fn at(&self, now: Instant) -> impl Iterator<Item = OtherPlayer> {
        self.tracks.values().filter_map(move |track| {
            let next = track.iter().position(|(at, _)| *at + DELAY > now);
            match next {
                // Nothing newer has arrived, so stay at the last position.
                None => track.back().map(|(_, player)| *player),
                Some(0) => Some(track[0].1),
                Some(next) => {
                    let (from, to) = (track[next - 1], track[next]);
                    let passed = now.saturating_duration_since(from.0 + DELAY);
                    Some(between(
                        from.1,
                        to.1,
                        passed.div_duration_f32(to.0 - from.0),
                    ))
                }
            }
        })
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
    use glam::Vec3;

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
            let x = players.at(now).next().unwrap().position.x;
            if step > 15 {
                assert!((x - last - 0.1).abs() < 0.001, "{last} to {x} at {step}");
            }
            last = x;
        }
        // Without updates, they stop at the last position.
        let later = players.at(start + UPDATE * 50).next().unwrap();
        assert_eq!(later.position.x, 9.0);
    }

    #[test]
    fn others_turn_the_short_way_round() {
        let start = Instant::now();
        for (from, to) in [(0.1, TAU - 0.1), (TAU - 0.1, 0.1)] {
            let mut players = Players::default();
            players.update(start, &[player(1, 0.0, from)]);
            players.update(start + UPDATE, &[player(1, 0.0, to)]);

            let halfway = players.at(start + DELAY + UPDATE / 2).next().unwrap();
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

        let seen: Vec<_> = players.at(start + UPDATE).map(|other| other.id).collect();
        assert_eq!(seen, [2]);
    }
}
