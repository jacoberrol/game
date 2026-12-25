//! Decides where a bot walks.

use game_proto::{Input, Positions};

/// Less movement than this between two position updates, in meters, means something is in the
/// way. Walking covers about 0.45.
const BLOCKED: f64 = 0.05;
/// Position updates to keep trying to jump over something, about a second.
const PATIENCE: u32 = 10;
/// Radians to turn when jumping does not help.
const TURN: f64 = 2.0;

/// Walks straight ahead, jumps when something is in the way, and turns if that fails.
pub struct Walker {
    walking: bool,
    yaw: f64,
    last_number: u64,
    /// Along x and z.
    last_position: Option<(f64, f64)>,
    /// Position updates in a row without getting anywhere.
    blocked: u32,
    meters: f64,
}

impl Walker {
    /// Bots with different numbers walk in different directions.
    pub fn new(number: u32) -> Self {
        Self {
            walking: false,
            yaw: f64::from(number) * 2.4,
            last_number: 0,
            last_position: None,
            blocked: 0,
            meters: 0.0,
        }
    }

    pub fn start(&mut self) {
        self.walking = true;
    }

    /// Distance walked so far.
    pub fn meters(&self) -> f64 {
        self.meters
    }

    pub fn update(&mut self, positions: &Positions) {
        let Some(position) = positions.position else {
            return;
        };
        let position = (position.x, position.z);
        let last = self.last_position.replace(position).unwrap_or(position);
        let moved = (position.0 - last.0).hypot(position.1 - last.1);
        self.meters += moved;
        if !self.walking || moved > BLOCKED {
            self.blocked = 0;
            return;
        }
        self.blocked += 1;
        if self.blocked > PATIENCE {
            self.blocked = 0;
            self.yaw += TURN;
        }
    }

    pub fn next_input(&mut self) -> Input {
        self.last_number += 1;
        Input {
            number: self.last_number,
            right: 0.0,
            forward: if self.walking { 1.0 } else { 0.0 },
            jump: self.blocked > 0,
            yaw: self.yaw,
            pitch: 0.0,
            action: None,
            fly: None,
        }
    }
}
