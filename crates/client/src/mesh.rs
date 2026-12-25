//! Turns the blocks of a chunk into the triangles to draw. Makes no graphics calls.
//!
//! Blocks have rounded outer edges. What sticks out of them, such as leaves, is in
//! `decorations.rs`. Random choices use the place in the world, so they do not depend on
//! the chunk or on what was built before.

use bytemuck::{Pod, Zeroable};
use game_core::CHUNK_SIZE;
use game_core::catalog::AIR;
use glam::{BVec3, IVec3, Vec3};

const SIZE: i32 = CHUNK_SIZE as i32;
/// How many blocks around a chunk have a say in its mesh. Leaves look this far for the shape
/// of their tree top.
pub const REACH: i32 = 3;
/// A chunk and the blocks around it.
const PADDED_SIZE: i32 = SIZE + 2 * REACH;
/// Most levels of detail, from 0 for far away to this for near.
pub const MAX_DETAIL: u8 = 2;
/// A mesh gets no more blocks once it has this many vertices. A single block has far fewer
/// than the rest of what 16-bit indices can reach.
const FULL_MESH: usize = 12_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// Hides what is behind it.
    Cube,
    /// A cube with a frame that can be seen through.
    Pane,
    /// Leaves.
    Clump,
    Plant,
}

/// What a kind of block needs for its mesh. The colors are only known to the shader.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockLook {
    pub shape: Shape,
    /// Radius of the outer edges.
    pub rounding: f32,
    /// On each side.
    pub lumps: u8,
    /// The part of the blocks with a tuft on top.
    pub tufts: f32,
    pub flowers: Chance,
    pub autumn: Chance,
}

/// Something that only some places get, in one of several colors.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Chance {
    /// From 0 to 1.
    pub part: f32,
    pub colors: u8,
}

impl Chance {
    /// The color for a place, if it gets one. Both numbers are random, from 0 to 1.
    pub fn pick(self, random: f32, color: f32) -> Option<u32> {
        (random < self.part).then(|| (color * f32::from(self.colors)) as u32)
    }
}

/// The look for block number `n` is at `n`. Air has number 0, so the look there is for
/// numbers that have none.
pub struct Looks(pub Vec<BlockLook>);

impl Looks {
    /// The number of the look for a block. `None` for air.
    fn number(&self, block: u16) -> Option<u16> {
        let known = usize::from(block) < self.0.len();
        (block != AIR).then_some(if known { block } else { 0 })
    }
}

/// A corner of a triangle, packed for the graphics device.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct Vertex {
    /// From the lowest corner of the chunk, in steps of 1 / [`Vertex::STEPS`].
    pub position: [i16; 3],
    pub look: u16,
    /// The direction the surface faces, and how bright the corner is, all times 127.
    pub normal: [i8; 4],
    /// From the lowest bit: the block's x, y and z in the chunk with 5 bits each, the side
    /// with 3, whether the edges at the start and end of its two directions are rounded with
    /// 1 each, and the [`Paint`] with 4.
    packed: u32,
    /// The place on the side along its two directions, a random number, and how high up on
    /// the whole thing this is, all times 255.
    place: [u8; 4],
}

impl Vertex {
    /// Fine enough to be invisible, and still enough range for what sticks out of a chunk.
    pub const STEPS: f32 = 512.0;
}

/// Which of the block's colors a part has. The numbers are known to `scene.wgsl`.
#[derive(Clone, Copy)]
pub enum Paint {
    /// By the pattern.
    Own,
    /// The third color: the heads of plants.
    Heads,
    Lumps,
    Petals(u32),
    /// The middle of a flower.
    Center,
    Autumn(u32),
}

impl Paint {
    fn number(self) -> u32 {
        match self {
            Self::Own => 0,
            Self::Heads => 2,
            Self::Lumps => 3,
            Self::Petals(color) => 4 + color,
            Self::Autumn(color) => 7 + color,
            Self::Center => 10,
        }
    }
}

/// What kind of surface a vertex is on. The numbers are known to `scene.wgsl`.
#[derive(Clone, Copy)]
pub enum Side {
    /// A place in [`CUBE`].
    Cube(usize),
    /// Leaves and lumps.
    Ball,
    /// Plants and flowers.
    Sprout,
}

/// Part of what there is to draw for a chunk. The triangles are counter-clockwise seen from
/// the front.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mesh {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u16>,
}

/// Two directions along each side of a cube. The first cross the second points out of it.
const CUBE: [(IVec3, IVec3); 6] = [
    (IVec3::Y, IVec3::Z),
    (IVec3::Z, IVec3::X),
    (IVec3::X, IVec3::Y),
    (IVec3::Z, IVec3::Y),
    (IVec3::X, IVec3::Z),
    (IVec3::Y, IVec3::X),
];

/// Everything to draw for the chunk whose lowest corner is at `origin`, in pieces of limited
/// size.
///
/// `block` is called with positions from `-REACH` to less than `CHUNK_SIZE + REACH`, where 0
/// is the first block of the chunk. It returns `None` outside the world, where nothing can be
/// seen. `detail` is at most [`MAX_DETAIL`].
pub fn build(
    looks: &Looks,
    origin: IVec3,
    detail: u8,
    block: impl Fn(IVec3) -> Option<u16>,
) -> Vec<Mesh> {
    let range = || -REACH..SIZE + REACH;
    let mut cells = Vec::with_capacity(PADDED_SIZE.pow(3) as usize);
    for y in range() {
        for z in range() {
            cells.extend(range().map(|x| match block(IVec3::new(x, y, z)) {
                None => Cell::Outside,
                Some(block) => looks.number(block).map_or(Cell::Air, |look| {
                    Cell::Block(look, looks.0[usize::from(look)].shape)
                }),
            }));
        }
    }

    let mut builder = Builder {
        looks,
        cells,
        origin,
        detail,
        mesh: Mesh::default(),
    };
    let mut meshes = Vec::new();
    let trees = builder.find_trees();
    for y in 0..SIZE {
        for z in 0..SIZE {
            for x in 0..SIZE {
                let pos = IVec3::new(x, y, z);
                let Cell::Block(look, shape) = builder.cell(pos) else {
                    continue;
                };
                if builder.mesh.vertices.len() >= FULL_MESH {
                    meshes.push(std::mem::take(&mut builder.mesh));
                }
                match shape {
                    Shape::Cube | Shape::Pane => builder.add_cube(pos, look),
                    Shape::Clump => builder.add_clump(pos, look, &trees),
                    Shape::Plant => builder.add_plant(pos, look),
                }
            }
        }
    }
    if !builder.mesh.indices.is_empty() {
        meshes.push(builder.mesh);
    }
    meshes
}

/// What is at a position.
#[derive(Clone, Copy, PartialEq)]
pub enum Cell {
    Outside,
    Air,
    /// The number of its look, and the shape from there.
    Block(u16, Shape),
}

pub struct Builder<'a> {
    pub looks: &'a Looks,
    /// The chunk and [`REACH`] blocks around it.
    cells: Vec<Cell>,
    pub origin: IVec3,
    pub detail: u8,
    pub mesh: Mesh,
}

impl Builder<'_> {
    pub fn cell(&self, pos: IVec3) -> Cell {
        let pos = pos + REACH;
        self.cells[((pos.y * PADDED_SIZE + pos.z) * PADDED_SIZE + pos.x) as usize]
    }

    pub fn has_shape(&self, pos: IVec3, shape: Shape) -> bool {
        matches!(self.cell(pos), Cell::Block(_, there) if there == shape)
    }

    /// Whether nothing can be seen through this.
    pub fn is_opaque(&self, pos: IVec3) -> bool {
        self.cell(pos) == Cell::Outside || self.has_shape(pos, Shape::Cube)
    }

    /// Whether this leaves no room for the rounded edge of a block next to it.
    fn is_full(&self, pos: IVec3) -> bool {
        self.is_opaque(pos) || self.has_shape(pos, Shape::Pane)
    }

    /// Whether the edge of a block between the sides towards `a` and `b` is rounded.
    fn is_rounded(&self, pos: IVec3, a: IVec3, b: IVec3) -> bool {
        !self.is_full(pos + a) && !self.is_full(pos + b) && !self.is_full(pos + a + b)
    }

    fn rounding(&self, pos: IVec3) -> f32 {
        match self.cell(pos) {
            Cell::Block(look, _) => self.looks.0[usize::from(look)].rounding,
            _ => 0.0,
        }
    }

    /// Adds a vertex and returns its number. See [`Vertex`] for `place`.
    pub fn add_vertex(
        &mut self,
        kind: Kind,
        position: Vec3,
        normal: Vec3,
        brightness: f32,
        place: [f32; 4],
    ) -> u16 {
        let number = self.mesh.vertices.len() as u16;
        let normal = normal.extend(brightness.clamp(0.0, 1.0)) * 127.0;
        self.mesh.vertices.push(Vertex {
            position: (position * Vertex::STEPS).round().as_i16vec3().to_array(),
            look: kind.look,
            normal: normal.round().to_array().map(|v| v as i8),
            packed: kind.packed,
            place: place.map(|v| (v * 255.0).round() as u8),
        });
        number
    }

    fn add_cube(&mut self, pos: IVec3, look: u16) {
        for side in 0..CUBE.len() {
            self.add_side(pos, look, side);
        }
        if self.detail > 0 && self.cell(pos + IVec3::Y) == Cell::Air {
            self.add_flora(pos, look);
        }
    }

    fn add_side(&mut self, pos: IVec3, look: u16, side: usize) {
        let (u, v) = CUBE[side];
        let normal = u.cross(v);
        let front = pos + normal;
        let is_hidden = self.is_opaque(front) || self.cell(front) == self.cell(pos);
        if self.cell(front) == Cell::Outside || (is_hidden && !self.shows_at_edges(pos, side)) {
            return;
        }

        let radius = self.rounding(pos);
        let along_u = self.steps(pos, normal, u, v, radius);
        let along_v = self.steps(pos, normal, v, u, radius);
        let shades = self.corner_shades(front, u, v);
        let edges = [-u, u, -v, v].map(|edge| self.is_rounded(pos, normal, edge));
        let kind = Kind::new(pos, look, Side::Cube(side), edges, Paint::Own);
        let random = hash(self.origin + pos, 0);

        let first = self.mesh.vertices.len() as u16;
        for &t in &along_v {
            for &s in &along_u {
                // From the middle of the block.
                let flat =
                    normal.as_vec3() * 0.5 + u.as_vec3() * (s - 0.5) + v.as_vec3() * (t - 0.5);
                let (position, normal) = self.round(pos, normal, flat, radius);
                let brightness = if is_hidden {
                    1.0
                } else {
                    let [a, b, c, d] = shades;
                    let (low, high) = (a + (b - a) * s, c + (d - c) * s);
                    low + (high - low) * t
                };
                let position = pos.as_vec3() + 0.5 + position;
                self.add_vertex(kind, position, normal, brightness, [s, t, random, 0.0]);
            }
        }
        let width = along_u.len() as u16;
        for row in 0..along_v.len() as u16 - 1 {
            for column in 0..width - 1 {
                let a = first + row * width + column;
                let quad = [a, a + 1, a + 1 + width, a + width];
                // Split along the brighter diagonal, so that one dark corner darkens only its
                // own triangle.
                let [a, b, c, d] =
                    quad.map(|i| i32::from(self.mesh.vertices[usize::from(i)].normal[3]));
                let corners = if a + c < b + d {
                    [1, 2, 3, 1, 3, 0]
                } else {
                    [0, 1, 2, 0, 2, 3]
                };
                (self.mesh.indices).extend(corners.map(|corner: usize| quad[corner]));
            }
        }
        if !is_hidden {
            self.add_lumps(pos, look, u, v);
        }
    }

    /// Whether some of a side shows although there is a block in front of it, because that
    /// one has rounder edges.
    fn shows_at_edges(&self, pos: IVec3, side: usize) -> bool {
        let (u, v) = CUBE[side];
        let front = pos + u.cross(v);
        let radius = |pos, a, b| {
            if self.is_rounded(pos, a, b) {
                self.rounding(pos)
            } else {
                0.0
            }
        };
        self.has_shape(pos, Shape::Cube)
            && [(u, v), (u, -v), (-u, v), (-u, -v)]
                .into_iter()
                .any(|(a, b)| radius(front, a, b) > radius(pos, a, b))
    }

    /// Where to put vertices along direction `u` of a side, from 0 to 1. More where the block
    /// is rounded.
    fn steps(&self, pos: IVec3, normal: IVec3, u: IVec3, v: IVec3, radius: f32) -> Vec<f32> {
        let bends = |end: IVec3| {
            radius > 0.0
                && [normal, v, -v]
                    .into_iter()
                    .any(|other| self.is_rounded(pos, end, other))
        };
        // Parts of the radius.
        let curve: &[f32] = match self.detail {
            0 => &[1.0],
            1 => &[0.55, 1.0],
            _ if radius > 0.15 => &[0.36, 0.7, 1.0],
            _ => &[0.55, 1.0],
        };
        let mut steps = vec![0.0];
        if bends(-u) {
            steps.extend(curve.iter().map(|part| part * radius));
        }
        if bends(u) {
            steps.extend(curve.iter().rev().map(|part| 1.0 - part * radius));
        }
        steps.push(1.0);
        steps
    }

    /// Moves a point on the surface of a cube around 0 onto the rounded shape. Returns it
    /// with the direction the surface faces there.
    fn round(&self, pos: IVec3, normal: IVec3, flat: Vec3, radius: f32) -> (Vec3, Vec3) {
        let inner = 0.5 - radius;
        // The sides that the point is near.
        let near = flat.abs().cmpgt(Vec3::splat(inner + 1e-5));
        let near = IVec3::select(near, flat.signum().as_ivec3(), IVec3::ZERO);
        let side = |axis: usize| IVec3::AXES[axis] * near[axis];
        let is_rounded = |[a, b]: [usize; 2]| {
            near[a] != 0 && near[b] != 0 && self.is_rounded(pos, side(a), side(b))
        };
        let [xy, yz, zx] = [[0, 1], [1, 2], [2, 0]].map(is_rounded);
        let bent = BVec3::new(xy || zx, xy || yz, yz || zx);
        if radius == 0.0 || !bent.any() {
            return (flat, normal.as_vec3());
        }

        let past = flat - flat.clamp(Vec3::splat(-inner), Vec3::splat(inner));
        let past = Vec3::select(bent, past, Vec3::ZERO);
        let outwards = past.normalize_or_zero();
        let position = flat - past + outwards * past.abs().max_element();
        let is_bent_here = (bent & normal.cmpne(IVec3::ZERO)).any();
        let facing = if is_bent_here {
            outwards
        } else {
            normal.as_vec3()
        };
        (position, facing)
    }

    /// Brightness of the corners of a side: at the start of `u` and `v`, the end of `u`, the
    /// end of `v`, and the end of both. A corner is darker the more of the three blocks
    /// around it, in front of the side, are filled. Two filled sides hide the third block.
    fn corner_shades(&self, front: IVec3, u: IVec3, v: IVec3) -> [f32; 4] {
        let filled = |offset: IVec3| self.has_shape(front + offset, Shape::Cube);
        [(-u, -v), (u, -v), (-u, v), (u, v)].map(|(a, b)| match (filled(a), filled(b)) {
            (true, true) => 0.0,
            (a_filled, b_filled) => {
                let count = [a_filled, b_filled, filled(a + b)];
                1.0 - count.map(f32::from).iter().sum::<f32>() / 3.0
            }
        })
    }
}

/// What all vertices of one surface have in common.
#[derive(Clone, Copy)]
pub struct Kind {
    look: u16,
    packed: u32,
}

impl Kind {
    /// `edges` says which edges of a cube's side are rounded.
    pub fn new(pos: IVec3, look: u16, side: Side, edges: [bool; 4], paint: Paint) -> Self {
        let pos = pos.as_uvec3();
        let side = match side {
            Side::Cube(side) => side as u32,
            Side::Ball => 6,
            Side::Sprout => 7,
        };
        let edges = (0..).zip(edges).map(|(bit, edge)| u32::from(edge) << bit);
        let packed = pos.x
            | pos.y << 5
            | pos.z << 10
            | side << 15
            | edges.sum::<u32>() << 18
            | paint.number() << 22;
        Self { look, packed }
    }
}

/// A number from 0 to less than 1 that looks random and is always the same for a place. Each
/// `salt` gives another one.
pub fn hash(pos: IVec3, salt: u32) -> f32 {
    let mut h = (pos.x as u32).wrapping_mul(0x9e37_79b1)
        ^ (pos.y as u32).wrapping_mul(0x85eb_ca77)
        ^ (pos.z as u32).wrapping_mul(0xc2b2_ae3d)
        ^ salt.wrapping_mul(0x27d4_eb2f);
    h = (h ^ h >> 15).wrapping_mul(0x2c1b_3c6d);
    h = (h ^ h >> 12).wrapping_mul(0x297a_2d39);
    ((h ^ h >> 15) >> 8) as f32 / (1 << 24) as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decorations::OVERHANG;

    // Three blocks with rounder and rounder edges.
    const BRICK: u16 = 1;
    const STONE: u16 = 2;
    const LOG: u16 = 3;
    const GLASS: u16 = 4;
    const LEAVES: u16 = 5;
    const PLANT: u16 = 6;
    const ORE: u16 = 7;
    const GRASS: u16 = 8;
    const UNKNOWN: u16 = 999;

    const FULL_BRIGHTNESS: i8 = 127;

    fn looks() -> Looks {
        let look = |shape, rounding| BlockLook {
            shape,
            rounding,
            lumps: 0,
            tufts: 0.0,
            flowers: Chance::default(),
            autumn: Chance::default(),
        };
        let half = Chance {
            part: 0.5,
            colors: 3,
        };
        Looks(vec![
            look(Shape::Cube, 0.0),
            look(Shape::Cube, 0.04),
            look(Shape::Cube, 0.1),
            look(Shape::Cube, 0.4),
            look(Shape::Pane, 0.03),
            BlockLook {
                autumn: half,
                ..look(Shape::Clump, 0.0)
            },
            look(Shape::Plant, 0.0),
            BlockLook {
                lumps: 4,
                ..look(Shape::Cube, 0.1)
            },
            BlockLook {
                tufts: 0.3,
                flowers: half,
                ..look(Shape::Cube, 0.1)
            },
        ])
    }

    /// Builds a chunk of air with a few blocks in or next to it.
    fn build_blocks(blocks: &[([i32; 3], u16)]) -> Mesh {
        let meshes = build(&looks(), IVec3::ZERO, MAX_DETAIL, |pos| {
            let found = blocks.iter().find(|(at, _)| *at == pos.to_array());
            Some(found.map_or(AIR, |(_, block)| *block))
        });
        assert!(meshes.len() <= 1);
        meshes.into_iter().next().unwrap_or_default()
    }

    fn position(vertex: &Vertex) -> Vec3 {
        Vec3::from_array(vertex.position.map(f32::from)) / Vertex::STEPS
    }

    fn block(vertex: &Vertex) -> IVec3 {
        let packed = vertex.packed as i32;
        IVec3::new(packed, packed >> 5, packed >> 10) & 31
    }

    fn side(vertex: &Vertex) -> usize {
        (vertex.packed >> 15 & 7) as usize
    }

    /// The block, the side and the look of each surface.
    fn sides(mesh: &Mesh) -> Vec<(IVec3, usize, u16)> {
        let sides = mesh.vertices.iter().map(|v| (block(v), side(v), v.look));
        let mut sides: Vec<_> = sides.collect();
        sides.dedup();
        sides
    }

    fn triangles(meshes: &[Mesh], origin: IVec3) -> impl Iterator<Item = [Vec3; 3]> {
        meshes.iter().flat_map(move |mesh| {
            (mesh.indices.as_chunks().0.iter()).map(move |triangle: &[u16; 3]| {
                triangle.map(|i| position(&mesh.vertices[usize::from(i)]) + origin.as_vec3())
            })
        })
    }

    #[test]
    fn hidden_sides_are_skipped() {
        assert_eq!(build_blocks(&[]), Mesh::default());
        assert_eq!(sides(&build_blocks(&[([4, 5, 6], STONE)])).len(), 6);
        // In the same chunk and in another one, and next to another block.
        let two = |a: [i32; 3], b: [i32; 3], block| sides(&build_blocks(&[(a, STONE), (b, block)]));
        assert_eq!(two([4, 5, 6], [5, 5, 6], STONE).len(), 10);
        assert_eq!(two([31, 5, 6], [32, 5, 6], STONE).len(), 5);
        assert_eq!(
            two([4, 5, 6], [5, 5, 6], ORE)
                .iter()
                .filter(|s| s.1 < 6)
                .count(),
            10
        );
        // The stone behind glass is not hidden, but the glass in front of it is.
        assert_eq!(two([4, 5, 6], [5, 5, 6], GLASS).len(), 11);

        let ground = |pos: IVec3| (pos.y >= 0).then_some(if pos.y < 10 { STONE } else { AIR });
        let meshes = build(&looks(), IVec3::ZERO, MAX_DETAIL, ground);
        assert_eq!(
            triangles(&meshes, IVec3::ZERO).count() as i32,
            2 * SIZE * SIZE
        );
        let solid = build(&looks(), IVec3::ZERO, MAX_DETAIL, |_| Some(STONE));
        assert_eq!(solid, []);
    }

    #[test]
    fn glass_hides_only_glass_of_the_same_kind() {
        let glass = build_blocks(&[([4, 5, 6], GLASS), ([5, 5, 6], GLASS)]);
        assert_eq!(sides(&glass).len(), 10);
    }

    #[test]
    fn unknown_blocks_look_like_the_first() {
        let looks: Vec<_> = sides(&build_blocks(&[([4, 5, 6], UNKNOWN)]));
        assert_eq!(looks.len(), 6);
        assert!(looks.iter().all(|(.., look)| *look == 0));
    }

    #[test]
    fn only_outer_edges_are_rounded() {
        let corner = |mesh: &Mesh, corner: Vec3| {
            let away = mesh.vertices.iter().map(|v| position(v).distance(corner));
            away.fold(f32::MAX, f32::min)
        };
        let alone = build_blocks(&[([4, 5, 6], STONE)]);
        assert!(corner(&alone, Vec3::new(5.0, 6.0, 7.0)) > 0.03);
        for vertex in &alone.vertices {
            let middle = Vec3::new(4.5, 5.5, 6.5);
            assert!((position(vertex) - middle).abs().max_element() <= 0.5);
        }

        // With one next to it, the corners between them only follow the outer edges.
        let two = build_blocks(&[([4, 5, 6], STONE), ([5, 5, 6], STONE)]);
        assert!(corner(&two, Vec3::new(5.0, 6.0, 6.5)) < 0.51);
        assert!((two.vertices.iter()).any(|v| position(v).x == 5.0));

        // The edge at the foot of a wall stays sharp.
        let step = build_blocks(&[([4, 5, 6], STONE), ([5, 5, 6], STONE), ([5, 6, 6], STONE)]);
        assert!((step.vertices.iter()).any(|v| position(v).x == 5.0 && position(v).y == 6.0));
    }

    #[test]
    fn corners_darken_with_the_blocks_around_them() {
        let shade = |around: &[[i32; 3]]| {
            let mut blocks = vec![([31, 4, 4], STONE)];
            blocks.extend(around.iter().map(|&pos| (pos, STONE)));
            let mesh = build_blocks(&blocks);
            let mut top = mesh.vertices.iter().filter(|v| side(v) == 1);
            // The last corner of the top is at the end of both directions.
            let top = top.rfind(|v| block(v) == IVec3::new(31, 4, 4));
            top.unwrap().normal[3]
        };

        assert_eq!(shade(&[]), FULL_BRIGHTNESS);
        // Also from the next chunk.
        assert_eq!(shade(&[[32, 5, 5]]), 85);
        assert_eq!(shade(&[[32, 5, 4]]), 85);
        assert_eq!(shade(&[[32, 5, 4], [32, 5, 5]]), 42);
        assert_eq!(shade(&[[32, 5, 4], [31, 5, 5]]), 0);
    }

    /// Whether a ray first meets the back of a triangle, which is not drawn.
    fn sees_a_back(triangles: &[[Vec3; 3]], from: Vec3, direction: Vec3) -> bool {
        let mut nearest = (f32::MAX, false);
        for &[a, b, c] in triangles {
            let normal = (b - a).cross(c - a);
            let towards = normal.dot(direction);
            let distance = normal.dot(a - from) / towards;
            if distance > 0.0 && distance < nearest.0 {
                let hit = from + direction * distance;
                let is_inside = [(a, b), (b, c), (c, a)]
                    .iter()
                    .all(|(p, q)| (q - p).cross(hit - p).dot(normal) >= 0.0);
                if is_inside {
                    nearest = (distance, towards > 0.0);
                }
            }
        }
        nearest.1
    }

    #[test]
    fn there_are_no_holes_between_blocks_and_chunks() {
        const WIDTH: i32 = 5;
        for seed in 0..12_u32 {
            // Around the corner where 8 chunks meet.
            let start = IVec3::splat(SIZE - 2);
            let random = |pos: IVec3, salt: u32| hash(pos, 100 * seed + salt);
            let block = |pos: IVec3| {
                let inside =
                    (pos - start).min_element() >= 0 && (pos - start).max_element() < WIDTH;
                let filled = inside && random(pos, 1) < 0.2 + 0.05 * seed as f32;
                if filled {
                    [BRICK, STONE, LOG][(random(pos, 2) * 3.0) as usize]
                } else {
                    AIR
                }
            };
            let looks = looks();
            let mut all = Vec::new();
            for chunk in 0..8 {
                let origin = (IVec3::new(chunk, chunk >> 1, chunk >> 2) & 1) * SIZE;
                let detail = (seed % 3) as u8;
                let meshes = build(&looks, origin, detail, |pos| Some(block(origin + pos)));
                all.extend(triangles(&meshes, origin));
            }

            for ray in 0..400 {
                let number = |salt| random(IVec3::new(ray, 0, 0), salt);
                let place = Vec3::new(number(3), number(4), number(5)) * (WIDTH + 2) as f32;
                let cell = start - 1 + place.as_ivec3();
                if block(cell) != AIR {
                    continue;
                }
                let direction = Vec3::new(number(6), number(7), number(8)) - 0.5;
                // Gaps thinner than this come from rounding. The shader covers them.
                let is_hole = [Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z].iter().all(|shift| {
                    sees_a_back(&all, cell.as_vec3() + 0.5 + shift * 0.005, direction)
                });
                assert!(!is_hole, "seed {seed}: from {cell} towards {direction}");
            }
        }
    }

    #[test]
    fn leaves_stay_close_to_their_block_and_a_tree_has_one_color() {
        let mut colors = std::collections::HashSet::new();
        for tree in 0..20 {
            // Trees that reach into several chunks.
            let trunk = IVec3::new(SIZE + tree % 3 - 1, SIZE + tree % 5 - 2, SIZE + tree * SIZE);
            let block = |pos: IVec3| {
                let from = (pos - trunk).abs();
                match pos - trunk {
                    IVec3 {
                        x: 0,
                        z: 0,
                        y: ..=0,
                    } => LOG,
                    _ if from.max_element() <= 2 && from.x + from.z < 4 => LEAVES,
                    _ => AIR,
                }
            };
            let mut tree_colors = std::collections::HashSet::new();
            for chunk in 0..8 {
                let corner = trunk / SIZE - (IVec3::new(chunk, chunk >> 1, chunk >> 2) & 1);
                let origin = corner * SIZE;
                for mesh in build(&looks(), origin, 1, |pos| Some(block(origin + pos))) {
                    for vertex in mesh.vertices.iter().filter(|v| v.look == LEAVES) {
                        let away = position(vertex) - (self::block(vertex).as_vec3() + 0.5);
                        assert!(away.abs().max_element() <= 0.5 + OVERHANG + 0.01, "{away}");
                        tree_colors.insert(vertex.packed >> 22);
                    }
                }
            }
            assert_eq!(tree_colors.len(), 1, "{tree}: {tree_colors:?}");
            colors.extend(tree_colors);
        }
        assert!(colors.len() > 2, "{colors:?}");
    }

    #[test]
    fn every_block_of_leaves_is_seen_unless_others_cover_it() {
        for pair in [[4, 5, 6], [5, 5, 6]] {
            let mesh = build_blocks(&[([4, 5, 6], LEAVES), ([5, 5, 6], LEAVES)]);
            assert!(
                sides(&mesh)
                    .iter()
                    .any(|(block, ..)| *block == IVec3::from(pair))
            );
        }
        // Leaves inside others cost nothing.
        let ball = |pos: IVec3| {
            Some(if (pos - 9).abs().max_element() < 5 {
                LEAVES
            } else {
                AIR
            })
        };
        let meshes = build(&looks(), IVec3::ZERO, 0, ball);
        let vertices = meshes.iter().flat_map(|mesh| &mesh.vertices);
        for vertex in vertices {
            assert_eq!((self::block(vertex) - 9).abs().max_element(), 4);
        }
    }

    #[test]
    fn plants_and_lumps_have_a_shape_and_do_not_hide_the_ground() {
        let plant = build_blocks(&[([4, 5, 6], PLANT), ([4, 4, 6], STONE)]);
        assert_eq!(sides(&plant).iter().filter(|s| s.2 == STONE).count(), 6);
        assert!(sides(&plant).iter().any(|s| s.2 == PLANT));

        // Only on the sides that show.
        let ore = build_blocks(&[([4, 5, 6], ORE), ([4, 6, 6], STONE)]);
        let lumps = ore.vertices.iter().filter(|v| side(v) == 6);
        let highest = lumps.map(|v| position(v).y).fold(0.0, f32::max);
        assert!(highest > 5.5 && highest < 6.0, "{highest}");
    }

    #[test]
    fn some_ground_has_flowers_where_there_is_room() {
        let flora = |above| {
            let ground = |pos: IVec3| match pos.y {
                0 => Some(GRASS),
                1 => Some(above),
                _ => Some(AIR),
            };
            let meshes = build(&looks(), IVec3::ZERO, 1, ground);
            let vertices = meshes.iter().flat_map(|mesh| &mesh.vertices);
            let blocks = vertices.filter(|v| side(v) == 7).map(block);
            let blocks: std::collections::HashSet<_> = blocks.collect();
            blocks.len()
        };
        let part = flora(AIR) as f32 / SIZE.pow(2) as f32;
        // 0.3 have tufts, and half of the others have flowers.
        assert!((part - 0.65).abs() < 0.06, "{part}");
        assert_eq!(flora(GLASS), 0);
    }

    #[test]
    fn large_meshes_come_in_pieces_that_indices_can_reach() {
        let checkered = |pos: IVec3| Some(if pos.element_sum() % 2 == 0 { ORE } else { AIR });
        let count = |detail| {
            let meshes = build(&looks(), IVec3::ZERO, detail, checkered);
            assert!(meshes.len() > 1);
            for mesh in &meshes {
                assert!(mesh.vertices.len() <= usize::from(u16::MAX));
                let last = mesh.indices.iter().max().unwrap();
                assert_eq!(usize::from(*last), mesh.vertices.len() - 1);
            }
            meshes.iter().map(|mesh| mesh.indices.len()).sum::<usize>()
        };
        assert!(count(0) < count(MAX_DETAIL));
    }
}
