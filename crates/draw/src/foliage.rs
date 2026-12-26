//! Leaves: one soft surface around all blocks of a tree top, with a few single leaves on it.
//!
//! The outer sides of the blocks are bent towards a smooth shape. Where a point goes depends
//! only on its place in the world and the blocks around it, so sides always meet.

use std::f32::consts::TAU;

use game_core::CHUNK_SIZE;
use glam::{IVec3, Vec3};

use crate::decorations::OVERHANG;
use crate::mesh::{Builder, CUBE, Cell, Kind, Paint, REACH, Shape, Side, Style, hash};

const SIZE: f32 = CHUNK_SIZE as f32;
/// How far away the trunk can be, and the blocks that the surface follows. Those next to the
/// trunk matter too.
const AROUND: i32 = REACH - 1;
/// How far blocks have a say in the light.
const NEAR: f32 = 2.5;
/// How far blocks have a say in where the surface is, and which part of the space around it
/// they fill there.
const CLOSE: f32 = 2.0;
const EDGE: f32 = 0.34;

/// Boughs are round parts of a tree top: their size, how far they stand out, and how much
/// each has light and shade of its own.
const BOUGH: f32 = 1.6;
const BULGE: f32 = 0.55;
const DEPTH: f32 = 0.2;

/// How many parts the side of a block has along each direction, for each level of detail.
const PARTS: [u16; 3] = [1, 2, 4];
/// Single leaves on the side of a block, for each level of detail. The first are the same.
const LEAVES: [u32; 3] = [0, 2, 4];
/// Half the width of a leaf, its length, and how far it stands out, from 0 to 1.
const LEAF_WIDTH: f32 = 0.12;
const LEAF_LENGTH: f32 = 0.36;
const LEAF_LIFT: f32 = 0.45;

/// The middle of a block that is not air, and whether it is of leaves.
type Near = (Vec3, bool);

/// A point on the soft surface.
#[derive(Clone, Copy)]
struct Spot {
    at: Vec3,
    /// Away from the middle of the leaves around it.
    out: Vec3,
    /// From 0 at the foot of the tree top to 1.
    height: f32,
    /// 0 in hollows and 1 on lumps.
    open: f32,
}

impl Spot {
    /// The place on the straight line to another one, from 0 to 1.
    fn mix(self, other: Self, part: f32) -> Self {
        Self {
            at: self.at.lerp(other.at, part),
            out: self.out.lerp(other.out, part).normalize_or(self.out),
            height: self.height + (other.height - self.height) * part,
            open: self.open + (other.open - self.open) * part,
        }
    }
}

impl Builder<'_> {
    /// Adds the outer sides of a block of leaves.
    pub fn add_foliage(&mut self, pos: IVec3, look: u16) {
        let is_open = |side: IVec3| {
            let there = pos + side;
            !self.has_shape(there, Shape::Clump) && !self.is_opaque(there)
        };
        // Next to a trunk or a wall, the surface goes on behind the edge, so that no gap shows.
        let is_beside = |side: IVec3| side.y == 0 && self.has_shape(pos + side, Shape::Cube);
        if !CUBE.iter().any(|(u, v)| is_open(u.cross(*v))) {
            return;
        }
        let sides = CUBE.map(|(u, v)| {
            let side = u.cross(v);
            (u, v, is_open(side), is_beside(side))
        });

        let around = self.blocks_around(pos);
        let autumn = self.looks.0[usize::from(look)].autumn;
        let color = self.trunk_of(pos).and_then(|trunk| {
            let trunk = (self.origin + trunk).with_y(0);
            autumn.pick(hash(trunk, 5), hash(trunk, 6))
        });
        let paint = color.map_or(Paint::Own, Paint::Autumn);
        let kind = Kind::new(pos, look, Side::Ball, [false; 4], paint);
        let random = hash(self.origin + pos, 7);
        let parts = match self.style {
            Style::Plain => 1,
            _ => PARTS[usize::from(self.detail)],
        };
        // The corners of the block, which its sides share if they have no other vertices.
        let mut shared = [None; 8];
        for (u, v, is_open, is_beside) in sides {
            if !is_open && !is_beside {
                continue;
            }
            let mut numbers = Vec::new();
            for t in 0..=parts {
                for s in 0..=parts {
                    let [s, t] = [s, t].map(|part| f32::from(part) / f32::from(parts));
                    let flat = on_side(u, v, s, t);
                    let corner = flat.cmpgt(Vec3::ZERO).bitmask() as usize;
                    if parts == 1
                        && let Some(number) = shared[corner]
                    {
                        numbers.push(number);
                        continue;
                    }
                    let spot = self.fitting_spot(&around, pos, (u, v), [s, t]);
                    let place = [s, t, random, spot.height];
                    let number = self.add_vertex(kind, spot.at, spot.out, spot.open, place);
                    shared[corner] = Some(number);
                    numbers.push(number);
                }
            }
            let row = usize::from(parts) + 1;
            for t in 0..row - 1 {
                for s in 0..row - 1 {
                    let a = t * row + s;
                    let quad = [a, a + 1, a + 1 + row, a, a + 1 + row, a + row];
                    self.add_triangles(kind, quad.map(|corner| numbers[corner]));
                }
            }
            if self.style == Style::Full && is_open {
                self.add_leaves(&around, pos, look, (u, v), paint);
            }
        }
    }

    /// The blocks up to [`AROUND`] away that the surface follows.
    fn blocks_around(&self, pos: IVec3) -> Vec<Near> {
        let mut around = Vec::new();
        for y in -AROUND..=AROUND {
            for z in -AROUND..=AROUND {
                for x in -AROUND..=AROUND {
                    let there = pos + IVec3::new(x, y, z);
                    let is_leaves = match self.cell(there) {
                        Cell::Block(_, Shape::Clump, _) => true,
                        Cell::Block(_, Shape::Cube, _) | Cell::Hanging(_) => false,
                        _ => continue,
                    };
                    around.push((there.as_vec3() + 0.5, is_leaves));
                }
            }
        }
        around
    }

    /// The top of the trunk that leaves belong to: the nearest one, mostly sideways.
    fn trunk_of(&self, pos: IVec3) -> Option<IVec3> {
        let range = || -AROUND..=AROUND;
        let away = (range())
            .flat_map(|y| range().flat_map(move |z| range().map(move |x| IVec3::new(x, y, z))));
        away.filter(|away| self.is_trunk(pos + away))
            .min_by_key(|away| 100 * (away.x * away.x + away.z * away.z) + away.y * away.y)
            .map(|away| pos + away)
    }

    /// Whether the top of a trunk is at `pos`. It has leaves above it, and hardly anything but
    /// leaves around its upper two blocks. So the ground below a hedge and a wall behind it are
    /// none, and a trunk with a few blocks built against it still is one.
    fn is_trunk(&self, pos: IVec3) -> bool {
        if !self.has_shape(pos, Shape::Cube) || !self.has_shape(pos + IVec3::Y, Shape::Clump) {
            return false;
        }
        let sides = [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z];
        let beside = (sides.iter()).flat_map(|side| [pos + side, pos + side - IVec3::Y]);
        let count = beside.map(|there| match self.cell(there) {
            Cell::Block(_, Shape::Clump, _) => 1,
            Cell::Block(_, Shape::Cube, _) | Cell::Hanging(_) => -3,
            _ => 0,
        });
        count.sum::<i32>() > 0
    }

    /// Where a point on the side of a block goes. The next chunk may have another level of
    /// detail, so at the border, edges of sides stay as straight as in the lowest one.
    fn fitting_spot(
        &self,
        around: &[Near],
        pos: IVec3,
        (u, v): (IVec3, IVec3),
        [s, t]: [f32; 2],
    ) -> Spot {
        let middle = pos.as_vec3() + 0.5;
        let spot = |s, t| self.spot(around, middle + on_side(u, v, s, t));
        let is_inside = |part: f32| part > 0.0 && part < 1.0;
        let at = middle + on_side(u, v, s, t);
        let is_at_border = (at.to_array().iter()).any(|at| *at == 0.0 || *at == SIZE);
        match (is_inside(s), is_inside(t)) {
            (true, false) if is_at_border => spot(0.0, t).mix(spot(1.0, t), s),
            (false, true) if is_at_border => spot(s, 0.0).mix(spot(s, 1.0), t),
            _ => spot(s, t),
        }
    }

    /// Where a point next to leaves goes.
    fn spot(&self, around: &[Near], flat: Vec3) -> Spot {
        // For the light: far enough that a tree top is one mass.
        let (mut weights, mut middle) = (0.0, Vec3::ZERO);
        for (center, _) in around.iter().filter(|(_, is_leaf)| *is_leaf) {
            let near = (1.0 - center.distance_squared(flat) / (NEAR * NEAR)).max(0.0);
            weights += near * near;
            middle += center * near * near;
        }
        let middle = middle / f32::max(weights, 1e-6);
        let away = flat - middle;
        let out = (away * Vec3::new(1.0, 1.25, 1.0) + Vec3::Y * 1e-3).normalize();

        // The part of the space around a point that blocks fill.
        let filled = |at: Vec3| {
            const FULL: f32 = 0.958 * CLOSE * CLOSE * CLOSE;
            let near = (around.iter())
                .map(|(center, _)| (1.0 - center.distance_squared(at) / (CLOSE * CLOSE)).max(0.0));
            near.map(|near| near * near).sum::<f32>() / FULL
        };
        // Thin and single leaves never fill as much as a tree top.
        let limit = f32::min(EDGE, 0.55 * filled(middle));
        let (mut low, mut high) = (-0.9, 0.5);
        for _ in 0..6 {
            let half = (low + high) / 2.0;
            if filled(flat + out * half) > limit {
                low = half;
            } else {
                high = half;
            }
        }
        let from_bough = from_bough(self.origin.as_vec3() + flat);
        // 1 in the middle of a bough and less than 0 between them.
        let bulge = 1.0 - 2.2 * from_bough.length_squared();
        let shift = out * (low + BULGE * (bulge - 0.6)).clamp(-0.9, 0.42);
        let shift = shift.clamp(Vec3::splat(-OVERHANG), Vec3::splat(OVERHANG));
        let own = from_bough * DEPTH;
        Spot {
            at: flat + shift,
            out: (out + own * 1.2).normalize_or(out),
            height: (0.5 + 0.34 * away.y + 0.6 * own.y).clamp(0.0, 1.0),
            open: (0.55 + 0.6 * bulge).clamp(0.0, 1.0),
        }
    }

    /// Adds single leaves on the side of a block.
    fn add_leaves(
        &mut self,
        around: &[Near],
        pos: IVec3,
        look: u16,
        (u, v): (IVec3, IVec3),
        paint: Paint,
    ) {
        let normal = u.cross(v);
        let detail = usize::from(self.detail);
        // Other numbers for each side.
        let place = self.origin + pos + normal * 1000;
        let middle = pos.as_vec3() + 0.5;
        let limit = Vec3::splat(0.5 + OVERHANG);
        // Hardly anything can be seen of the lower side.
        let count = LEAVES[detail] / if normal.y < 0 { 2 } else { 1 };
        let start = [hash(place, 98), hash(place, 99)];
        for leaf in 0..count {
            let random = |salt| hash(place, 100 + 10 * leaf + salt);
            // Spread evenly, however many there are.
            let s = (start[0] + leaf as f32 * 0.754_878).fract();
            let t = (start[1] + leaf as f32 * 0.569_840).fract();
            let spot = self.spot(around, middle + on_side(u, v, s, t));
            let out = spot.out;

            // Along the surface, and rather down than up.
            let turn = random(0) * TAU;
            let any = Vec3::new(turn.cos(), 1.3 * (random(1) - 0.75), turn.sin());
            let along = (any - out * any.dot(out)).normalize_or(out.any_orthonormal_vector());
            let towards = (along + out * LEAF_LIFT * (0.5 + random(2))).normalize();
            let side = towards.cross(out).normalize();
            let size = 0.75 + 0.5 * random(3);
            let (width, length) = (LEAF_WIDTH * size, LEAF_LENGTH * size);
            let foot = spot.at + out * 0.03 - towards * 0.25 * length;

            // The shader needs to know that this is a leaf, and whether the next lower level of
            // detail leaves it out: that after the highest level, or the last.
            let is_extra = detail > 0 && leaf >= LEAVES[detail - 1];
            let flags = [
                true,
                is_extra && detail == 2,
                is_extra && detail == 1,
                false,
            ];
            let kind = Kind::new(pos, look, Side::Ball, flags, paint);
            // Across and along the leaf.
            let (points, triangles): (&[_], &[u16]) = if detail == 2 {
                (
                    &[
                        (0.0, 0.0),
                        (-0.85, 0.3),
                        (0.85, 0.3),
                        (-0.8, 0.62),
                        (0.8, 0.62),
                        (0.0, 1.0),
                    ],
                    &[0, 2, 1, 1, 2, 4, 1, 4, 3, 3, 4, 5],
                )
            } else {
                (
                    &[(0.0, 0.0), (-1.0, 0.45), (1.0, 0.45), (0.0, 1.0)],
                    &[0, 2, 1, 1, 2, 3],
                )
            };
            let first = self.mesh.vertices.len() as u16;
            for &(across, along) in points {
                // Bent down a little towards the tip.
                let bend = out * -0.25 * length * along * along;
                let at = foot + side * across * width + towards * along * length + bend;
                let at = (at - middle).clamp(-limit, limit) + middle;
                let place = [0.5 + 0.5 * across, along, random(4), spot.height];
                self.add_vertex(kind, at, out, 0.4 + 0.6 * spot.open, place);
            }
            // From both sides.
            let (triangles, _) = triangles.as_chunks();
            let both = (triangles.iter()).flat_map(|&[a, b, c]| [a, b, c, a, c, b]);
            self.add_triangles(kind, both.map(|index| first + index));
        }
    }
}

/// A place on the side of a block between `u` and `v`, from the middle of the block.
fn on_side(u: IVec3, v: IVec3, s: f32, t: f32) -> Vec3 {
    u.cross(v).as_vec3() * 0.5 + u.as_vec3() * (s - 0.5) + v.as_vec3() * (t - 0.5)
}

/// Where a place in the world is from the middle of the nearest bough, as a part of the size.
fn from_bough(place: Vec3) -> Vec3 {
    let place = place / BOUGH;
    let cell = place.floor().as_ivec3();
    let mut nearest = Vec3::splat(9.0);
    for number in 0..27 {
        let there = cell + IVec3::new(number % 3, number / 3 % 3, number / 9) - 1;
        let random = Vec3::new(hash(there, 60), hash(there, 61), hash(there, 62));
        let away = place - there.as_vec3() - 0.15 - 0.7 * random;
        if away.length_squared() < nearest.length_squared() {
            nearest = away;
        }
    }
    nearest
}
