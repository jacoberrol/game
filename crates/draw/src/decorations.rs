//! The parts of a mesh that are neither cubes nor leaves: plants, flowers, and lumps such as
//! coal. All of them are stretched balls.

use std::collections::HashMap;
use std::f32::consts::TAU;
use std::sync::OnceLock;

use glam::{IVec3, Mat3, Vec3};

use crate::mesh::{Builder, CUBE, Kind, Paint, Side, Style, hash};

/// How far leaves can stick out of their block.
pub const OVERHANG: f32 = 0.5;

impl Builder<'_> {
    /// Adds a stretched ball. `axes` are its half sizes and directions. `finish` gets a point
    /// on the round ball, and the direction the surface faces there. It returns the direction
    /// to use for light, the brightness, and how high up the point is.
    pub fn add_ball(
        &mut self,
        kind: Kind,
        center: Vec3,
        axes: Mat3,
        level: usize,
        random: f32,
        finish: impl Fn(Vec3, Vec3) -> (Vec3, f32, f32),
    ) {
        // Mirrored triangles would face inwards.
        let axes = if axes.determinant() < 0.0 {
            Mat3::from_cols(-axes.x_axis, axes.y_axis, axes.z_axis)
        } else {
            axes
        };
        let (points, triangles) = &spheres()[level];
        let first = self.mesh.vertices.len() as u16;
        let to_normal = axes.inverse().transpose();
        for &point in points {
            let normal = (to_normal * point).normalize_or(Vec3::Y);
            let (normal, brightness, height) = finish(point, normal);
            let place = [0.0, 0.0, random, height.clamp(0.0, 1.0)];
            self.add_vertex(kind, center + axes * point, normal, brightness, place);
        }
        self.add_triangles(kind, triangles.iter().map(|index| first + index));
    }

    /// Adds the lumps that stick out of a side of a cube.
    pub fn add_lumps(&mut self, pos: IVec3, look: u16, side: usize) {
        let (u, v) = CUBE[side];
        let normal = u.cross(v);
        let kind =
            Kind::new(pos, look, Side::Ball, [false; 4], Paint::Lumps).with_extra(side as u32);
        let count = self.looks.0[usize::from(look)].lumps;
        // Nothing sticks out where the wall ends below a slope.
        let room_below = (self.wall_up_to_slope(pos)).and_then(|_| self.room_below(pos + IVec3::Y));
        // Other numbers for each side.
        let place = self.origin + pos + normal * 10_000;
        let (normal, u, v) = (normal.as_vec3(), u.as_vec3(), v.as_vec3());
        let start = hash(place, 10);
        for lump in 0..u32::from(count) {
            let random = |salt| hash(place, 20 + lump * 4 + salt);
            let turn = start + (lump as f32 + 0.5 * random(0)) / f32::from(count);
            let (sin, cos) = (turn * TAU).sin_cos();
            let (out, across) = (u * cos + v * sin, v * cos - u * sin);
            // Of many, every other one is large and near the middle, and the rest fill the gaps.
            let (size, distance, shape) = match (count > 5, lump % 2) {
                (false, _) => (
                    0.13 + 0.075 * random(1),
                    0.24 + 0.09 * random(2),
                    [1.15, 0.9],
                ),
                (_, 0) => (0.18 + 0.06 * random(1), 0.2 + 0.05 * random(2), [0.9, 1.2]),
                _ => (0.09 + 0.05 * random(1), 0.34 + 0.06 * random(2), [1.0, 1.0]),
            };
            let start = self.mesh.lengths();
            self.add_ball(
                kind,
                pos.as_vec3() + 0.5 + normal * 0.49 + out * distance,
                Mat3::from_cols(out * shape[0], across * shape[1], normal * 0.75) * size,
                usize::from(self.detail > 1),
                random(3),
                |point, facing| (facing, 0.4 + point.z, 0.5 + 0.5 * point.z),
            );
            let is_cut = room_below.as_ref().is_some_and(|room| {
                let mut lump = self.mesh.vertices[start[0]..].iter();
                lump.any(|vertex| room(vertex.position()) < 0.0)
            });
            if is_cut {
                self.mesh.vertices.truncate(start[0]);
                self.mesh.indices.truncate(start[1]);
            }
        }
    }

    /// Adds a leaf of a plant that grows from `foot` and leans over.
    fn add_blade(&mut self, kind: Kind, foot: Vec3, turn: f32, lean: f32, size: Vec3, random: f32) {
        let (sin, cos) = (turn * TAU).sin_cos();
        let out = Vec3::new(cos, 0.0, sin);
        let up = (Vec3::Y + out * lean).normalize();
        let across = up.cross(out).normalize();
        let axes = Mat3::from_cols(across, up, across.cross(up)) * Mat3::from_diagonal(size);
        self.add_ball(
            kind,
            foot + up * size.y * 0.85,
            axes,
            usize::from(self.detail > 1),
            random,
            |point, facing| {
                let height = 0.5 + 0.5 * point.y;
                (facing, 0.4 + 0.6 * height, height)
            },
        );
    }

    /// Adds a thin upright stalk.
    fn add_stalk(&mut self, kind: Kind, foot: Vec3, width: f32, height: f32) {
        let axes = Mat3::from_diagonal(Vec3::new(width, height, width) / 2.0);
        let middle = foot + Vec3::Y * height / 2.0;
        self.add_ball(kind, middle, axes, 0, 0.0, |_, facing| (facing, 0.8, 0.3));
    }

    /// Adds leaves around heads on stalks.
    pub fn add_plant(&mut self, pos: IVec3, look: u16) {
        let detail = usize::from(self.detail);
        if self.style == Style::Plain {
            self.add_simple_plant(pos, look);
            return;
        }
        let place = self.origin + pos;
        let random = |salt| hash(place, salt);
        let paint = |paint| Kind::new(pos, look, Side::Sprout, [false; 4], paint);
        let foot = pos.as_vec3() + Vec3::new(0.5, -0.03, 0.5);
        let start = random(0);
        let blades = [3, 4, 5][detail];
        for blade in 0..blades {
            let turn = start + (blade as f32 + 0.4 * random(10 + blade)) / blades as f32;
            let size = Vec3::new(0.1, 0.27 + 0.09 * random(20 + blade), 0.042);
            self.add_blade(
                paint(Paint::Own),
                foot,
                turn,
                0.65,
                size,
                random(30 + blade),
            );
        }
        for head in 0..[1, 3, 3][detail] {
            let turn = start + 0.08 + head as f32 / 3.0;
            let (sin, cos) = (turn * TAU).sin_cos();
            let foot = foot + Vec3::new(cos, 0.0, sin) * 0.136;
            let height = 0.58 + 0.24 * random(40 + head);
            self.add_stalk(paint(Paint::Own), foot, 0.05, height);
            self.add_ball(
                paint(Paint::Heads),
                foot + Vec3::Y * height,
                Mat3::from_diagonal(Vec3::new(0.09, 0.125, 0.09)),
                [0, 0, 2][detail],
                0.5,
                |point, facing| (facing, 0.8 + 0.2 * point.y, 0.5 + 0.5 * point.y),
            );
        }
    }

    /// Adds only the shape of a plant.
    fn add_simple_plant(&mut self, pos: IVec3, look: u16) {
        let kind = Kind::new(pos, look, Side::Sprout, [false; 4], Paint::Own);
        let size = Mat3::from_diagonal(Vec3::new(0.2, 0.35, 0.2));
        let middle = pos.as_vec3() + Vec3::new(0.5, 0.3, 0.5);
        self.add_ball(kind, middle, size, 0, 0.0, |point, facing| {
            (facing, 1.0, 0.5 + 0.5 * point.y)
        });
    }

    /// Adds the small tuft or flower that some blocks have on top. They are only for looks.
    pub fn add_flora(&mut self, pos: IVec3, look: u16) {
        let place = self.origin + pos;
        let random = |salt| hash(place, salt);
        let paint = |paint| Kind::new(pos, look, Side::Sprout, [false; 4], paint);
        let foot = pos.as_vec3() + Vec3::new(0.3 + 0.4 * random(1), 0.98, 0.3 + 0.4 * random(2));
        let (tufts, flowers) = {
            let look = &self.looks.0[usize::from(look)];
            (look.tufts, look.flowers)
        };
        if random(3) < tufts {
            for blade in 0..3 {
                let size = Vec3::new(0.038, 0.085 + 0.05 * random(10 + blade), 0.02);
                let turn = random(4) + blade as f32 / 3.0;
                self.add_blade(
                    paint(Paint::Own),
                    foot,
                    turn,
                    0.45,
                    size,
                    random(20 + blade),
                );
            }
        } else if let Some(color) = flowers.pick(random(5), random(6)) {
            self.add_stalk(paint(Paint::Own), foot, 0.03, 0.18);
            let bright = |_, facing| (facing, 1.0, 1.0);
            for petal in 0..5 {
                let (sin, cos) = (petal as f32 / 5.0 * TAU).sin_cos();
                let at = foot + Vec3::new(cos * 0.055, 0.19, sin * 0.055);
                let size = Mat3::from_diagonal(Vec3::new(0.042, 0.02, 0.042));
                self.add_ball(paint(Paint::Petals(color)), at, size, 0, 0.0, bright);
            }
            let size = Mat3::from_diagonal(Vec3::new(0.032, 0.026, 0.032));
            let at = foot + Vec3::Y * 0.205;
            self.add_ball(paint(Paint::Center), at, size, 0, 0.0, bright);
        }
    }
}

/// Points and triangles.
type Sphere = (Vec<Vec3>, Vec<u16>);

/// Balls with a radius of 1. Each has four times as many triangles as the one before,
/// starting with the 20 of an icosahedron.
fn spheres() -> &'static [Sphere; 4] {
    static SPHERES: OnceLock<[Sphere; 4]> = OnceLock::new();
    SPHERES.get_or_init(|| {
        let g = (1.0 + 5.0_f32.sqrt()) / 2.0;
        let mut points: Vec<Vec3> = [
            [-1.0, g, 0.0],
            [1.0, g, 0.0],
            [-1.0, -g, 0.0],
            [1.0, -g, 0.0],
            [0.0, -1.0, g],
            [0.0, 1.0, g],
            [0.0, -1.0, -g],
            [0.0, 1.0, -g],
            [g, 0.0, -1.0],
            [g, 0.0, 1.0],
            [-g, 0.0, -1.0],
            [-g, 0.0, 1.0],
        ]
        .map(|point| Vec3::from_array(point).normalize())
        .to_vec();
        let mut triangles: Vec<u16> = vec![
            0, 11, 5, 0, 5, 1, 0, 1, 7, 0, 7, 10, 0, 10, 11, 1, 5, 9, 5, 11, 4, 11, 10, 2, 10, 7,
            6, 7, 1, 8, 3, 9, 4, 3, 4, 2, 3, 2, 6, 3, 6, 8, 3, 8, 9, 4, 9, 5, 2, 4, 11, 6, 2, 10,
            8, 6, 7, 9, 8, 1,
        ];
        std::array::from_fn(|level| {
            if level > 0 {
                // Splits each triangle into four, with new points in the middle of its sides.
                let mut middles = HashMap::new();
                let mut middle = |a: u16, b: u16| {
                    *middles.entry((a.min(b), a.max(b))).or_insert_with(|| {
                        let sum = points[usize::from(a)] + points[usize::from(b)];
                        points.push(sum.normalize());
                        points.len() as u16 - 1
                    })
                };
                triangles = (triangles.as_chunks().0.iter())
                    .flat_map(|&[a, b, c]| {
                        let (ab, bc, ca) = (middle(a, b), middle(b, c), middle(c, a));
                        [a, ab, ca, b, bc, ab, c, ca, bc, ab, bc, ca]
                    })
                    .collect();
            }
            (points.clone(), triangles.clone())
        })
    })
}
