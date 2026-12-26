//! Branches: round wood that grows out of a trunk and gets thinner towards its end.
//!
//! Each block draws from halfway to the block before it until halfway to those after it. Both
//! sides work out the same ring there from the blocks around them, so the pieces always meet.

use std::f32::consts::TAU;

use game_core::block::Facing;
use glam::{IVec3, Vec3};

use crate::mesh::{Builder, Cell, Kind, Paint, Shape, Side, Style, hash};

/// The radius where a block starts that has this many more after it.
const RADIUS: [f32; 4] = [0.15, 0.22, 0.3, 0.38];
/// At the end, inside of leaves.
const END: f32 = 0.05;
/// How much wider it is where it leaves the trunk.
const FOOT: f32 = 1.4;
/// How far the middle can be from that of the block.
const WANDER: f32 = 0.13;

/// How many corners a ring has, and how many parts each half of a block, by level of detail.
const CORNERS: [u16; 3] = [4, 6, 9];
const PARTS: [u16; 3] = [1, 2, 4];

/// A ring of wood.
#[derive(Clone, Copy)]
struct Ring {
    at: Vec3,
    /// The way that the branch goes there.
    along: Vec3,
    radius: f32,
}

impl Builder<'_> {
    pub fn add_branch(&mut self, pos: IVec3, look: u16, facing: Facing) {
        let middle = self.middle_of_branch(pos);
        let way = IVec3::from(facing.direction());
        let rank = self.blocks_after(pos, 3);
        let radius = RADIUS[rank];
        let start = match self.block_before(pos, facing) {
            Some((before, true)) => {
                // So deep that its open end does not show.
                let before = before.as_vec3() + 0.5 + way.as_vec3() * 0.1 - Vec3::Y * 0.15;
                Ring {
                    at: before,
                    along: (middle - before).normalize(),
                    radius: radius * FOOT,
                }
            }
            Some((before, false)) => {
                let before = self.middle_of_branch(before);
                Ring {
                    at: (before + middle) / 2.0,
                    along: (middle - before).normalize(),
                    radius,
                }
            }
            // What it grew out of is gone.
            None => Ring {
                at: middle - way.as_vec3() * 0.4,
                along: way.as_vec3(),
                radius,
            },
        };
        let is_cut = self.block_before(pos, facing).is_none();
        if is_cut {
            self.add_cut(pos, look, start);
        }

        let after: Vec<_> = self.branches_after(pos).collect();
        if after.is_empty() || self.style == Style::Plain {
            let end = Ring {
                at: middle + start.along * 0.35 + Vec3::Y * 0.1,
                along: start.along,
                radius: END,
            };
            return self.add_wood(pos, look, start, middle, end);
        }
        for next in after {
            let there = self.middle_of_branch(next);
            let end = Ring {
                at: (middle + there) / 2.0,
                along: (there - middle).normalize(),
                radius: RADIUS[self.blocks_after(next, 3)],
            };
            self.add_wood(pos, look, start, middle, end);
        }
    }

    fn middle_of_branch(&self, pos: IVec3) -> Vec3 {
        let random = |salt| (hash(self.origin + pos, salt) - 0.5) * 2.0 * WANDER;
        pos.as_vec3() + 0.5 + Vec3::new(random(70), random(71), random(72))
    }

    /// The wood that a branch grows out of, and whether that is a trunk.
    fn block_before(&self, pos: IVec3, facing: Facing) -> Option<(IVec3, bool)> {
        let beside = pos - IVec3::from(facing.direction());
        [beside - IVec3::Y, beside]
            .into_iter()
            .find_map(|there| match self.cell(there) {
                Cell::Block(_, Shape::Branch, _) => Some((there, false)),
                Cell::Block(_, Shape::Cube, _) => Some((there, true)),
                _ => None,
            })
    }

    fn branches_after(&self, pos: IVec3) -> impl Iterator<Item = IVec3> {
        let places = Facing::ALL.into_iter().flat_map(move |facing| {
            let beside = pos + IVec3::from(facing.direction());
            [(beside, facing), (beside + IVec3::Y, facing)]
        });
        places
            .filter(move |&(there, facing)| {
                matches!(self.cell(there), Cell::Block(_, Shape::Branch, turn) if turn.facing == facing)
                    && self.block_before(there, facing) == Some((pos, false))
            })
            .map(|(there, _)| there)
    }

    /// The length of the longest way on from here, up to a limit.
    fn blocks_after(&self, pos: IVec3, limit: usize) -> usize {
        if limit == 0 {
            return 0;
        }
        let after = self.branches_after(pos);
        let lengths = after.map(|next| 1 + self.blocks_after(next, limit - 1));
        lengths.max().unwrap_or(0)
    }

    /// Adds round wood along a curve that is bent towards `middle`.
    fn add_wood(&mut self, pos: IVec3, look: u16, start: Ring, middle: Vec3, end: Ring) {
        let (corners, parts) = match self.style {
            Style::Plain => (3, 1),
            _ => (
                CORNERS[usize::from(self.detail)],
                PARTS[usize::from(self.detail)],
            ),
        };
        let kind = Kind::new(pos, look, Side::Ball, [false; 4], Paint::Own);
        let first = self.mesh.vertices.len() as u16;
        for part in 0..=parts {
            let t = f32::from(part) / f32::from(parts);
            let (a, b) = (start.at.lerp(middle, t), middle.lerp(end.at, t));
            let along = if part == 0 {
                start.along
            } else if part == parts {
                end.along
            } else {
                (b - a).normalize_or(start.along)
            };
            // Mostly near the start, so that a branch opens like a root towards the trunk.
            let ease = 1.0 - (1.0 - t) * (1.0 - t);
            let radius = start.radius + (end.radius - start.radius) * ease;
            self.add_ring(
                kind,
                Ring {
                    at: a.lerp(b, t),
                    along,
                    radius,
                },
                corners,
            );
        }
        let row = corners + 1;
        for part in 0..parts {
            for corner in 0..corners {
                let a = first + part * row + corner;
                let quad = [a, a + 1, a + row + 1, a, a + row + 1, a + row];
                self.add_triangles(kind, quad);
            }
        }
    }

    /// Adds the corners of a ring, the first of them twice.
    fn add_ring(&mut self, kind: Kind, ring: Ring, corners: u16) {
        // Branches never go straight up. The seam of the pattern is on top.
        let side = ring.along.cross(Vec3::Y).normalize();
        let up = side.cross(ring.along);
        for corner in 0..=corners {
            let around = f32::from(corner) / f32::from(corners);
            let (sin, cos) = (around * TAU).sin_cos();
            let out = up * cos + side * sin;
            let light = 0.8 + 0.2 * out.y;
            self.add_vertex(
                kind,
                ring.at + out * ring.radius,
                out,
                light,
                [around, 0.0, 0.0, 0.0],
            );
        }
    }

    /// Adds the round end of wood that nothing holds any more.
    fn add_cut(&mut self, pos: IVec3, look: u16, ring: Ring) {
        let kind = Kind::new(pos, look, Side::Ball, [false; 4], Paint::Heads);
        let corners = CORNERS[usize::from(self.detail)];
        let first = self.mesh.vertices.len() as u16;
        self.add_ring(kind, ring, corners);
        self.add_triangles(
            kind,
            (1..corners - 1).flat_map(|corner| [first, first + corner + 1, first + corner]),
        );
    }
}
