//! The outline around the block that the player looks at, and cracks while it is dug.

use bytemuck::{Pod, Zeroable};
use game_core::block::BlockState;
use game_core::catalog::AIR;
use game_core::position::BlockPos;
use game_core::slope::Slope;
use glam::{IVec3, Vec3};

use crate::joinery::ladder_bounds;
use crate::mesh::Shape;
use crate::slopes::faces;
use crate::terrain::Terrain;

pub const SHADER: &str = include_str!("highlight.wgsl");

/// Most edges of a flat part of a block.
const EDGES: usize = 6;
/// Farther than any edge, in blocks.
const FAR: f32 = 9.0;

/// See `highlight.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Vertex {
    position: Vec3,
    /// Where it goes when what is outlined grows.
    outwards: Vec3,
    /// The place in the block, from 0 to 1.
    at: Vec3,
    normal: Vec3,
    /// How far away the line of each edge of this part is, how far along it this is, and how long
    /// the edge is.
    edges: [Vec3; EDGES],
    /// How far cracks have spread, from 0 to 1.
    cracks: f32,
    /// How far the block can stick out of its place, in blocks.
    lift: f32,
}

impl Vertex {
    pub const ATTRIBUTES: [wgpu::VertexAttribute; 12] = wgpu::vertex_attr_array![
        0 => Float32x3, 1 => Float32x3, 2 => Float32x3, 3 => Float32x3, 4 => Float32x3,
        5 => Float32x3, 6 => Float32x3, 7 => Float32x3, 8 => Float32x3, 9 => Float32x3,
        10 => Float32, 11 => Float32
    ];
}

/// The block that the player looks at, as triangles.
pub struct Highlight(pub(crate) Vec<Vertex>);

impl Highlight {
    /// For the block at `pos`, which is dug by this part.
    pub fn new(terrain: &Terrain, pos: BlockPos, dug: f32) -> Self {
        let place = IVec3::new(pos.x() as i32, pos.y() as i32, pos.z() as i32);
        // Both look like one block.
        if terrain.is_hanging(place)
            && let Some(above) = BlockPos::new(place.x, place.y + 1, place.z)
        {
            return Self::new(terrain, above, dug);
        }
        let block = terrain.block(pos).unwrap_or(AIR);
        let shape = terrain.shape(block);
        // The others are not flat enough for cracks.
        let is_cube = matches!(shape, Some(Shape::Cube | Shape::Pane));
        let (low, high) = if shape == Some(Shape::Ladder) {
            ladder_bounds(BlockState::of(block).facing)
        } else {
            (Vec3::ZERO, Vec3::ONE)
        };
        let corner = Vec3::new(pos.x() as f32, pos.y() as f32, pos.z() as f32) + low;
        let cracks = if is_cube { dug } else { 0.0 };
        let lift = match shape {
            Some(Shape::Cube | Shape::Pane) => 0.0,
            // Only a frame and handles stick out, and what is behind them stays behind.
            Some(Shape::Door | Shape::Ladder) => 0.12,
            _ => 0.6,
        };
        let slope = terrain.slope(pos);
        let vertices = faces(slope).into_iter().flat_map(|(_, points)| {
            let vertex = |at: Vec3| {
                let mut vertex = on_face(&points, at, high - low);
                // The top of a slope has to go up more than its edges go apart, and so does its
                // underside down.
                if slope != Slope::WHOLE && at.y > 0.0 || slope.thickness().is_some() {
                    let is_top = at.y >= slope.height(at.x.into(), at.z.into()) as f32 - 0.01;
                    vertex.outwards.y = if is_top { 2.4 } else { -2.4 };
                }
                Vertex {
                    position: corner + vertex.position,
                    cracks,
                    lift,
                    ..vertex
                }
            };
            triangles(&points)
                .into_iter()
                .map(vertex)
                .collect::<Vec<_>>()
        });
        Self(vertices.collect())
    }
}

/// The corners of the triangles that make up a flat part.
fn triangles(points: &[Vec3]) -> Vec<Vec3> {
    let rest = points[1..].windows(2);
    rest.flat_map(|pair| [points[0], pair[0], pair[1]])
        .collect()
}

/// A place on a flat part with these corners, in a block of a size.
fn on_face(points: &[Vec3], at: Vec3, size: Vec3) -> Vertex {
    let normal = (points[1] - points[0])
        .cross(points[2] - points[0])
        .normalize();
    let mut edges = [Vec3::new(FAR, 0.0, 1.0); EDGES];
    for (index, start) in points.iter().enumerate() {
        let edge = (points[(index + 1) % points.len()] - start) * size;
        let from_start = (at - start) * size;
        let direction = edge.normalize();
        let away = normal.cross(direction).dot(from_start);
        edges[index] = Vec3::new(away, direction.dot(from_start), edge.length());
    }
    Vertex {
        position: at * size,
        outwards: (at - 0.5) * 2.0,
        at,
        normal,
        edges,
        cracks: 0.0,
        lift: 0.0,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use game_core::slope::Role;

    use super::*;
    use crate::mesh::hash;

    #[test]
    fn all_flat_parts_of_blocks_fit_in_the_outline() {
        let mut shapes = HashSet::new();
        for seed in 0..20_000 {
            let slope = Slope::new(|there| match hash(IVec3::from(there), seed) {
                ..0.4 => Role::Slope(0.7),
                0.4..0.5 => Role::Solid,
                _ => Role::Empty,
            });
            let Some(slope) = slope.filter(|slope| slope.height(0.5, 0.5) > 0.0) else {
                continue;
            };
            shapes.insert(format!("{slope:?}"));
            for (_, points) in faces(slope) {
                assert!((3..=EDGES).contains(&points.len()), "{slope:?}: {points:?}");
                // They all go the same way around, so that together they are the part.
                let corners = triangles(&points);
                let normal = |corners: &[Vec3]| {
                    (corners[1] - corners[0])
                        .cross(corners[2] - corners[0])
                        .normalize()
                };
                let first = normal(&corners);
                for corners in corners.chunks(3) {
                    assert!(normal(corners).dot(first) > 0.999, "{slope:?}: {points:?}");
                }
            }
        }
        assert!(shapes.len() > 30, "{}", shapes.len());
    }
}
