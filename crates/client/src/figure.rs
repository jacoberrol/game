//! The shape of players: a head, a slim body, and feet that point where they look.

use std::f32::consts::{PI, TAU};

use bytemuck::{Pod, Zeroable};
use glam::{Vec2, Vec3};

/// A player to draw.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct Figure {
    /// The middle of the feet.
    pub feet: Vec3,
    /// Radians, growing to the right.
    yaw: f32,
    /// Linear.
    color: Vec3,
    /// Width and height.
    size: Vec2,
}

impl Figure {
    /// Everyone sees the same color for a player.
    pub fn new(id: u32, feet: Vec3, yaw: f32, size: Vec2) -> Self {
        // Steps of the golden ratio keep the hues of players who join one after another far
        // apart.
        let hue = (f64::from(id) * 0.618_034).fract() as f32 * 6.0;
        let color = Vec3::new(0.0, 4.0, 2.0).map(|offset| {
            let strength = ((hue + offset) % 6.0 - 3.0).abs() - 1.0;
            0.1 + 0.8 * strength.clamp(0.0, 1.0)
        });
        Self {
            feet,
            yaw,
            color,
            size,
        }
    }

    pub fn head(&self) -> Vec3 {
        self.feet + Vec3::Y * self.size.y * HEAD_HEIGHT
    }

    pub fn top(&self) -> Vec3 {
        self.feet + Vec3::Y * self.size.y
    }
}

/// A corner of the triangles that all figures share.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct Corner {
    /// On a figure with a width and height of 1. The feet are at 0, and it looks along
    /// negative z.
    position: Vec3,
    normal: Vec3,
    /// Linear. The last number is how much of the player's own color to use instead.
    paint: Paint,
}

type Paint = [f32; 4];

const HEAD_HEIGHT: f32 = 0.86;
/// How many corners there are around a part, and from its bottom to its top.
const AROUND: u16 = 24;
const ROWS: u16 = 16;

const OWN_COLOR: Paint = [0.0, 0.0, 0.0, 1.0];
const FEET: Paint = [0.13, 0.07, 0.05, 0.0];

/// The triangles of a figure, counter-clockwise seen from the front.
pub fn mesh() -> (Vec<Corner>, Vec<u16>) {
    let mut corners = Vec::new();
    let mut indices = Vec::new();
    // `narrow` is how much narrower a part is at the top than in the middle, and `round` is 1
    // for a ball and less for a shape between a ball and a box.
    let mut add = |middle: Vec3, size: Vec3, narrow: f32, round: f32, paint: Paint| {
        let first = corners.len() as u16;
        let at = |row: f32, turn: f32| {
            let (out, up) = (row * PI).sin_cos();
            let out = out.powf(round) * (1.0 + narrow * up);
            let up = -up.signum() * up.abs().powf(round);
            let (z, x) = (turn * TAU).sin_cos();
            middle + size * Vec3::new(x * out, up, z * out)
        };
        for row in 0..=ROWS {
            for turn in 0..=AROUND {
                // The ends have no direction of their own there.
                let row = (f32::from(row) / f32::from(ROWS)).clamp(0.002, 0.998);
                let turn = f32::from(turn) / f32::from(AROUND);
                let up = at(row + 0.001, turn) - at(row - 0.001, turn);
                let along = at(row, turn + 0.001) - at(row, turn - 0.001);
                corners.push(Corner {
                    position: at(row, turn),
                    normal: up.cross(along).normalize(),
                    paint,
                });
            }
        }
        let width = AROUND + 1;
        for row in 0..ROWS {
            for turn in 0..AROUND {
                let a = first + row * width + turn;
                let [b, c, d] = [a + 1, a + width + 1, a + width];
                indices.extend([a, d, c, a, c, b]);
            }
        }
    };

    let body = Vec3::new(0.36, 0.365, 0.30);
    add(Vec3::new(0.0, 0.40, 0.0), body, 0.15, 0.7, OWN_COLOR);
    // A third as high as wide, because figures are three times as high as they are wide.
    let head = Vec3::new(0.42, 0.14, 0.42);
    add(Vec3::new(0.0, HEAD_HEIGHT, 0.0), head, 0.0, 0.9, OWN_COLOR);
    // They stick out to the front, which shows where the player looks.
    for side in [-1.0, 1.0] {
        let foot = Vec3::new(0.17 * side, 0.035, -0.17);
        add(foot, Vec3::new(0.14, 0.035, 0.33), 0.0, 0.8, FEET);
    }
    (corners, indices)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_figure_has_its_size_and_shows_where_it_looks() {
        let (corners, indices) = mesh();
        let (mut low, mut high) = (Vec3::MAX, Vec3::MIN);
        for corner in &corners {
            low = low.min(corner.position);
            high = high.max(corner.position);
        }
        assert!(low.min_element() >= -0.51 && high.x <= 0.5 && high.z < 0.45);
        assert!(low.y.abs() < 0.01 && (high.y - 1.0).abs() < 0.01);
        // The feet stick out to the front only.
        assert!(low.z < -0.48, "{low}");

        // All triangles face the way that the light is worked out for.
        for triangle in indices.as_chunks().0 {
            let [a, b, c] = triangle.map(|i: u16| corners[usize::from(i)]);
            let facing = (b.position - a.position).cross(c.position - a.position);
            assert!(facing.dot(a.normal) >= -1e-6, "{a:?}");
        }
    }

    #[test]
    fn players_who_join_one_after_another_have_different_colors() {
        let color = |id| Figure::new(id, Vec3::ZERO, 0.0, Vec2::ONE).color;
        for id in 0..20 {
            assert!(color(id).distance(color(id + 1)) > 0.5, "{id}");
        }
    }
}
