//! Turns the blocks of a chunk into the squares to draw. Makes no graphics calls.

use bytemuck::{Pod, Zeroable};
use game_core::CHUNK_SIZE;
use game_core::catalog::{AIR, Look};
use glam::IVec3;

const SIZE: i32 = CHUNK_SIZE as i32;
/// A chunk and one block around it.
const PADDED_SIZE: i32 = SIZE + 2;

/// How to draw one kind of block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockLook {
    pub look: Look,
    /// Position in the texture array.
    pub layer: u16,
}

/// How to draw each block number.
pub struct Looks {
    /// For numbers that are not in the catalog.
    pub unknown: BlockLook,
    /// The look for block number `n` is at `n`. The one for air is not used.
    pub by_number: Vec<BlockLook>,
}

impl Looks {
    /// `None` for air.
    fn get(&self, block: u16) -> Option<BlockLook> {
        let look = self.by_number.get(usize::from(block));
        (block != AIR).then(|| *look.unwrap_or(&self.unknown))
    }
}

/// The blocks of a chunk and those that touch it.
pub struct Neighborhood {
    /// `None` is outside the world.
    blocks: Vec<Option<u16>>,
}

impl Neighborhood {
    /// `block` is called with positions from -1 to `CHUNK_SIZE`, where 0 is the first block
    /// of the chunk. It returns `None` outside the world, where nothing can be seen.
    pub fn new(block: impl Fn(IVec3) -> Option<u16>) -> Self {
        let range = || -1..=SIZE;
        let mut blocks = Vec::with_capacity(PADDED_SIZE.pow(3) as usize);
        for y in range() {
            for z in range() {
                blocks.extend(range().map(|x| block(IVec3::new(x, y, z))));
            }
        }
        Self { blocks }
    }

    fn get(&self, pos: IVec3) -> Option<u16> {
        let pos = pos + 1;
        self.blocks[((pos.y * PADDED_SIZE + pos.z) * PADDED_SIZE + pos.x) as usize]
    }
}

/// Which way a square faces. The numbers are known to `scene.wgsl`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    East = 0,
    Up = 1,
    South = 2,
    West = 3,
    Down = 4,
    North = 5,
    /// Part of a plant, which is lit the same from every side.
    Cross = 6,
}

impl Side {
    /// The sides of a cube, with two directions along each. The first cross the second
    /// points out of the cube.
    const CUBE: [(Self, IVec3, IVec3); 6] = [
        (Self::East, IVec3::Y, IVec3::Z),
        (Self::Up, IVec3::Z, IVec3::X),
        (Self::South, IVec3::X, IVec3::Y),
        (Self::West, IVec3::Z, IVec3::Y),
        (Self::Down, IVec3::X, IVec3::Z),
        (Self::North, IVec3::Y, IVec3::X),
    ];
}

/// Corner brightness from 0 to this.
const FULL_SHADE: u8 = 3;

/// A flat rectangle of one or more matching block faces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quad {
    /// Counter-clockwise seen from the front. Each coordinate is from 0 to `CHUNK_SIZE`.
    pub corners: [IVec3; 4],
    /// Brightness of each corner.
    pub shades: [u8; 4],
    pub side: Side,
    pub layer: u16,
}

/// A corner of a [`Quad`], packed for the graphics device.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct Vertex {
    /// From the lowest bit: x, y and z with 6 bits each, shade with 2 and side with 3. Then
    /// the direction away from the middle of the quad along x, y and z, with 2 bits each: 0
    /// is negative, 1 is none and 2 is positive.
    packed: u32,
    layer: u32,
}

impl Quad {
    /// The corners, to be drawn as the triangles 0 1 2 and 0 2 3.
    pub fn vertices(&self) -> [Vertex; 4] {
        // Shade is blended within each triangle. Split along the brighter diagonal, so that
        // one dark corner darkens only its own triangle.
        let [a, b, c, d] = self.shades;
        let first = usize::from(a + c < b + d);
        [0, 1, 2, 3].map(|corner| {
            let corner = (corner + first) % 4;
            let pos = self.corners[corner].as_uvec3();
            let opposite = self.corners[(corner + 2) % 4];
            let outwards = ((self.corners[corner] - opposite).signum() + 1).as_uvec3();
            Vertex {
                packed: pos.x
                    | pos.y << 6
                    | pos.z << 12
                    | u32::from(self.shades[corner]) << 18
                    | (self.side as u32) << 20
                    | outwards.x << 23
                    | outwards.y << 25
                    | outwards.z << 27,
                layer: self.layer.into(),
            }
        })
    }
}

/// Everything to draw for the chunk in the middle of `blocks`.
pub fn build(blocks: &Neighborhood, looks: &Looks) -> Vec<Quad> {
    let mut quads = Vec::new();
    for (side, u, v) in Side::CUBE {
        for depth in 0..SIZE {
            add_layer(&mut quads, blocks, looks, side, u, v, depth);
        }
    }
    add_crosses(&mut quads, blocks, looks);
    quads
}

/// A visible block face. Equal neighbors can be merged: they share two corners, so if all
/// their shades match, the shade does not change from one to the other.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Face {
    block: u16,
    layer: u16,
    /// In the order of [`Quad::corners`].
    shades: [u8; 4],
}

/// Adds the faces on one side of one layer of blocks, merged into rectangles.
fn add_layer(
    quads: &mut Vec<Quad>,
    blocks: &Neighborhood,
    looks: &Looks,
    side: Side,
    u: IVec3,
    v: IVec3,
    depth: i32,
) {
    let normal = u.cross(v);
    let origin = normal.abs() * depth;
    let mut faces = [[None; SIZE as usize]; SIZE as usize];
    for (row, y) in faces.iter_mut().zip(0..) {
        for (face, x) in row.iter_mut().zip(0..) {
            *face = visible_face(blocks, looks, origin + u * x + v * y, u, v);
        }
    }

    // Faces on the positive sides are at the far end of the block.
    let origin = origin + normal.max(IVec3::ZERO);
    for y in 0..faces.len() {
        let mut x = 0;
        while x < faces.len() {
            let Some(face) = faces[y][x] else {
                x += 1;
                continue;
            };
            let same = |other: &Option<Face>| *other == Some(face);
            let width = faces[y][x..].iter().take_while(|f| same(f)).count();
            let columns = x..x + width;
            let height = faces[y..]
                .iter()
                .take_while(|row| row[columns.clone()].iter().all(same))
                .count();
            for row in &mut faces[y..y + height] {
                row[columns.clone()].fill(None);
            }

            let start = origin + u * x as i32 + v * y as i32;
            let (across, up) = (u * width as i32, v * height as i32);
            quads.push(Quad {
                corners: [start, start + across, start + across + up, start + up],
                shades: face.shades,
                side,
                layer: face.layer,
            });
            x += width;
        }
    }
}

/// The face of the block at `pos` towards `u` cross `v`, if there is one to draw.
fn visible_face(
    blocks: &Neighborhood,
    looks: &Looks,
    pos: IVec3,
    u: IVec3,
    v: IVec3,
) -> Option<Face> {
    let block = blocks.get(pos)?;
    let look = looks.get(block).filter(|look| look.look != Look::Cross)?;
    let front = pos + u.cross(v);
    let front_block = blocks.get(front)?;
    let is_opaque = |block: u16| (looks.get(block)).is_some_and(|look| look.look == Look::Opaque);
    if front_block == block || is_opaque(front_block) {
        return None;
    }

    // A corner is darker the more of the three blocks around it, in front of the face, are
    // filled. Two filled sides hide the third block.
    let filled = |offset: IVec3| blocks.get(front + offset).is_some_and(is_opaque);
    let shades = [(-u, -v), (u, -v), (u, v), (-u, v)].map(|(a, b)| match (filled(a), filled(b)) {
        (true, true) => 0,
        (a_filled, b_filled) => {
            FULL_SHADE - u8::from(a_filled) - u8::from(b_filled) - u8::from(filled(a + b))
        }
    });
    Some(Face {
        block,
        layer: look.layer,
        shades,
    })
}

fn add_crosses(quads: &mut Vec<Quad>, blocks: &Neighborhood, looks: &Looks) {
    for y in 0..SIZE {
        for z in 0..SIZE {
            for x in 0..SIZE {
                let pos = IVec3::new(x, y, z);
                let look = blocks.get(pos).and_then(|block| looks.get(block));
                let Some(look) = look.filter(|look| look.look == Look::Cross) else {
                    continue;
                };
                // Each square is drawn once for each side it can be seen from.
                for (from, to) in [
                    (IVec3::ZERO, IVec3::new(1, 0, 1)),
                    (IVec3::new(1, 0, 1), IVec3::ZERO),
                    (IVec3::X, IVec3::Z),
                    (IVec3::Z, IVec3::X),
                ] {
                    quads.push(Quad {
                        corners: [from, to, to + IVec3::Y, from + IVec3::Y].map(|c| pos + c),
                        shades: [FULL_SHADE; 4],
                        side: Side::Cross,
                        layer: look.layer,
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STONE: u16 = 1;
    const DIRT: u16 = 2;
    const LEAVES: u16 = 3;
    const GLASS: u16 = 4;
    const PLANT: u16 = 5;
    const UNKNOWN: u16 = 999;

    fn build_chunk(block: impl Fn(IVec3) -> Option<u16>) -> Vec<Quad> {
        let look = |look, layer| BlockLook { look, layer };
        let looks = Looks {
            unknown: look(Look::Opaque, 0),
            by_number: vec![
                look(Look::Opaque, 0),
                look(Look::Opaque, 1),
                look(Look::Opaque, 2),
                look(Look::Cutout, 3),
                look(Look::Cutout, 4),
                look(Look::Cross, 5),
            ],
        };
        build(&Neighborhood::new(block), &looks)
    }

    /// Builds a chunk of air with a few blocks in or next to it.
    fn build_blocks(blocks: &[([i32; 3], u16)]) -> Vec<Quad> {
        build_chunk(|pos| {
            let found = blocks.iter().find(|(at, _)| *at == pos.to_array());
            Some(found.map_or(AIR, |(_, block)| *block))
        })
    }

    fn facing(quads: &[Quad], side: Side) -> Vec<Quad> {
        let quads = quads.iter().filter(|quad| quad.side == side);
        quads.copied().collect()
    }

    /// The number of block faces covered.
    fn area(quad: &Quad) -> i32 {
        let [a, b, _, d] = quad.corners;
        (b - a).abs().element_sum() * (d - a).abs().element_sum()
    }

    #[test]
    fn air_has_nothing_to_draw() {
        assert_eq!(build_blocks(&[]), []);
    }

    #[test]
    fn a_single_block_has_six_faces_that_face_outwards() {
        let quads = build_blocks(&[([4, 5, 6], STONE)]);

        assert_eq!(quads.len(), 6);
        let center = IVec3::new(4, 5, 6) * 2 + 1;
        for quad in &quads {
            let [a, b, c, d] = quad.corners;
            assert_eq!(area(quad), 1);
            assert_eq!((b - a).cross(c - a), a + c - center);
            assert_eq!((c - a).cross(d - a), a + c - center);
            assert_eq!(quad.shades, [FULL_SHADE; 4]);
            assert_eq!(quad.layer, 1);
        }
    }

    #[test]
    fn hidden_faces_are_skipped_and_matching_faces_merged() {
        let same = build_blocks(&[([4, 5, 6], STONE), ([5, 5, 6], STONE)]);
        assert_eq!(same.len(), 6);
        assert_eq!(same.iter().map(area).sum::<i32>(), 10);

        // Different blocks hide each other but do not merge.
        let different = build_blocks(&[([4, 5, 6], STONE), ([5, 5, 6], DIRT)]);
        assert_eq!(different.len(), 10);
        assert!(different.iter().all(|quad| area(quad) == 1));
    }

    #[test]
    fn flat_ground_is_one_face() {
        let quads = build_chunk(|pos| Some(if pos.y < 10 { STONE } else { AIR }));

        assert_eq!(quads.len(), 1);
        assert_eq!(quads[0].side, Side::Up);
        assert_eq!(area(&quads[0]), SIZE * SIZE);
        assert!(quads[0].corners.iter().all(|corner| corner.y == 10));
    }

    #[test]
    fn ground_next_to_a_step_is_shaded_and_not_merged_with_the_rest() {
        let quads = build_chunk(|pos| {
            let height = if pos.x < 16 { 11 } else { 10 };
            Some(if pos.y < height { STONE } else { AIR })
        });

        // The step, its top, the row of ground next to it, and the other ground.
        assert_eq!(quads.len(), 4);
        let ground: Vec<_> = facing(&quads, Side::Up)
            .into_iter()
            .filter(|quad| quad.corners[0].y == 10)
            .collect();
        assert_eq!(ground.iter().map(area).sum::<i32>(), 16 * SIZE);
        let row = ground.iter().find(|quad| area(quad) == SIZE).unwrap();
        for (corner, shade) in row.corners.iter().zip(row.shades) {
            assert_eq!(shade < FULL_SHADE, corner.x == 16, "{row:?}");
        }
        let rest = ground.iter().find(|quad| area(quad) == 15 * SIZE).unwrap();
        assert_eq!(rest.shades, [FULL_SHADE; 4]);
    }

    #[test]
    fn corners_darken_with_the_blocks_around_them() {
        let corner_shade = |around: &[[i32; 3]]| {
            let mut blocks = vec![([4, 4, 4], STONE)];
            blocks.extend(around.iter().map(|&pos| (pos, STONE)));
            let quads = facing(&build_blocks(&blocks), Side::Up);
            let ground = quads.iter().find(|quad| {
                quad.corners.contains(&IVec3::new(4, 5, 4))
                    && quad.corners.contains(&IVec3::new(5, 5, 5))
            });
            let ground = ground.unwrap();
            let corner = ground
                .corners
                .iter()
                .position(|c| *c == IVec3::new(5, 5, 5));
            ground.shades[corner.unwrap()]
        };

        assert_eq!(corner_shade(&[]), 3);
        assert_eq!(corner_shade(&[[5, 5, 5]]), 2);
        assert_eq!(corner_shade(&[[5, 5, 4]]), 2);
        assert_eq!(corner_shade(&[[5, 5, 4], [5, 5, 5]]), 1);
        assert_eq!(corner_shade(&[[5, 5, 4], [4, 5, 5]]), 0);
    }

    #[test]
    fn blocks_in_other_chunks_hide_and_shade_faces() {
        let last = SIZE - 1;
        let hidden = build_blocks(&[([last, 5, 6], STONE), ([SIZE, 5, 6], STONE)]);
        assert_eq!(hidden.len(), 5);
        assert_eq!(facing(&hidden, Side::East), []);

        // This one touches the chunk only at a corner.
        let shaded = build_blocks(&[([last; 3], STONE), ([SIZE; 3], STONE)]);
        assert_eq!(shaded.len(), 6);
        for side in [Side::East, Side::Up, Side::South] {
            let quad = facing(&shaded, side)[0];
            for (corner, shade) in quad.corners.iter().zip(quad.shades) {
                assert_eq!(shade < FULL_SHADE, *corner == IVec3::splat(SIZE));
            }
        }
    }

    #[test]
    fn the_outside_of_the_world_is_not_drawn() {
        let inside = |pos: IVec3| pos.x >= 0 && pos.y >= 0;
        let quads = build_chunk(|pos| inside(pos).then_some(if pos.y < 1 { STONE } else { AIR }));

        assert_eq!(quads.len(), 1);
        assert_eq!(quads[0].side, Side::Up);
        assert_eq!(quads[0].shades, [FULL_SHADE; 4]);
    }

    #[test]
    fn cutout_blocks_hide_only_faces_of_the_same_block() {
        let on_leaves = |block| build_blocks(&[([4, 5, 6], LEAVES), ([4, 6, 6], block)]);

        // The bottom of the stone shows through the leaves.
        let stone = on_leaves(STONE);
        assert_eq!(stone.len(), 11);
        assert_eq!(facing(&stone, Side::Down).len(), 2);
        assert_eq!(facing(&stone, Side::Up).len(), 1);
        assert_eq!(on_leaves(GLASS).len(), 12);
        assert_eq!(on_leaves(LEAVES).len(), 6);
    }

    #[test]
    fn plants_are_two_squares_seen_from_both_sides() {
        let quads = build_blocks(&[([4, 5, 6], PLANT), ([4, 4, 6], STONE), ([5, 5, 6], STONE)]);

        let plant = facing(&quads, Side::Cross);
        assert_eq!(plant.len(), 4);
        assert!(plant.iter().all(|quad| quad.shades == [FULL_SHADE; 4]));
        let mut normals: Vec<_> = plant
            .iter()
            .map(|quad| {
                let [a, b, c, _] = quad.corners;
                (b - a).cross(c - a).to_array()
            })
            .collect();
        normals.sort();
        assert_eq!(normals, [[-1, 0, -1], [-1, 0, 1], [1, 0, -1], [1, 0, 1]]);

        // It hides nothing, and does not shade the ground.
        assert_eq!(quads.len() - plant.len(), 12);
        let ground = facing(&quads, Side::Up);
        assert!(ground.iter().any(|quad| quad.corners[0].y == 5));
    }

    #[test]
    fn unknown_blocks_are_drawn_as_opaque() {
        let quads = build_blocks(&[([4, 5, 6], UNKNOWN), ([5, 5, 6], STONE)]);

        assert_eq!(quads.len(), 10);
        assert_eq!(quads.iter().filter(|quad| quad.layer == 0).count(), 5);
    }

    #[test]
    fn a_dark_corner_is_not_on_the_split_between_triangles() {
        for dark in 0..4 {
            let mut quad = build_blocks(&[([4, 5, 6], STONE)])[0];
            quad.shades[dark] = 1;
            // The triangles are 0 1 2 and 0 2 3.
            let shade = quad.vertices().map(|vertex| vertex.packed >> 18 & 3);
            assert!(shade[1] == 1 || shade[3] == 1, "{shade:?}");
        }
    }
}
