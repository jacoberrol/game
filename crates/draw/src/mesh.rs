//! Turns the blocks of a chunk into the triangles to draw. Makes no graphics calls.
//!
//! Blocks have rounded outer edges. Leaves are in `foliage.rs`, and what sticks out of other
//! blocks is in `decorations.rs`. Doors and ladders are in `joinery.rs`. Random choices use the place in the world, so they do not
//! depend on the chunk or on what was built before.

use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use game_core::CHUNK_SIZE;
use game_core::block::{BlockState, Facing};
use game_core::catalog::AIR;
use game_core::slope::{Role, Slope};
use glam::{BVec3, I16Vec3, IVec3, Vec3};

const SIZE: i32 = CHUNK_SIZE as i32;
/// How many blocks around a chunk have a say in its mesh. Leaves look this far for the shape
/// of their tree top and for its trunk.
pub const REACH: i32 = 4;
/// A chunk and the blocks around it.
const PADDED_SIZE: i32 = SIZE + 2 * REACH;
/// Most levels of detail, from 0 for far away to this for near.
pub const MAX_DETAIL: u8 = 2;
/// A mesh gets no more blocks once it has this many vertices. A single block has far fewer
/// than the rest of what 16-bit indices can reach.
const FULL_MESH: usize = 12_000;
/// Most bytes for one chunk. A chunk that would need more gets a simpler [`Style`].
pub const CHUNK_LIMIT: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// Hides what is behind it.
    Cube,
    /// A cube with a frame that can be seen through.
    Pane,
    /// Leaves.
    Clump,
    Plant,
    /// One tall door with those of the same kind above and below.
    Door,
    Ladder,
    /// Wood that grew on a trunk.
    Branch,
}

/// What a kind of block needs for its mesh. The colors are only known to the shader.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockLook {
    pub shape: Shape,
    /// Whether it can be a [`Shape::Branch`].
    pub is_wood: bool,
    /// Radius of the outer edges.
    pub rounding: f32,
    /// On each side.
    pub lumps: u8,
    /// The part of the blocks with a tuft on top.
    pub tufts: f32,
    pub flowers: Chance,
    pub autumn: Chance,
    /// How many blocks far it shines, or 0.
    pub light: u8,
    /// What it means for slopes next to it.
    pub role: Role,
    /// The look of the underside of slopes.
    pub inside: u16,
    /// Whether it can go on in the place of a slope above it. Not for what shows one whole thing,
    /// such as a chest.
    pub is_wall: bool,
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
pub struct Looks(pub(crate) Vec<BlockLook>);

impl Looks {
    /// The number of the look for a block. `None` for air.
    fn number(&self, block: u16) -> Option<u16> {
        let look = BlockState::of(block).number;
        let known = usize::from(look) < self.0.len();
        (block != AIR).then_some(if known { look } else { 0 })
    }

    /// How many blocks far a block shines, or 0.
    pub(crate) fn light(&self, block: u16) -> u8 {
        (self.number(block)).map_or(0, |look| self.0[usize::from(look)].light)
    }

    /// What a block means for the slopes next to it.
    pub(crate) fn role(&self, block: u16) -> Role {
        (self.number(block)).map_or(Role::Empty, |look| self.0[usize::from(look)].role)
    }

    /// `None` for air.
    pub(crate) fn shape(&self, block: u16) -> Option<Shape> {
        let look = &self.0[usize::from(self.number(block)?)];
        let is_branch = look.is_wood && BlockState::of(block).open;
        Some(if is_branch { Shape::Branch } else { look.shape })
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
    /// 1 each, the [`Paint`] with 4, and with 6 which way a cube faces, the side of the cube
    /// that a lump is on, or a random number.
    packed: u32,
    /// The place on the side along its two directions, a random number, and how high up on
    /// the whole thing this is, all times 255. On the upright side of a cube, the last is 255
    /// at the upper edge of a slope and half of that at its lower edge.
    place: [u8; 4],
}

impl Vertex {
    /// Fine enough to be invisible, and still enough range for what sticks out of a chunk.
    pub const STEPS: f32 = 512.0;

    pub fn position(&self) -> Vec3 {
        I16Vec3::from(self.position).as_vec3() / Self::STEPS
    }

    /// A part of the way to another corner of the same flat shape.
    pub fn mix(&self, other: &Self, part: f32) -> Self {
        let mix = |a: f32, b: f32| (a + (b - a) * part).round();
        let position = |i: usize| mix(self.position[i].into(), other.position[i].into()) as i16;
        let normal = |i: usize| mix(self.normal[i].into(), other.normal[i].into()) as i8;
        let place = |i: usize| mix(self.place[i].into(), other.place[i].into()) as u8;
        Self {
            position: std::array::from_fn(position),
            normal: std::array::from_fn(normal),
            place: std::array::from_fn(place),
            ..*self
        }
    }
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
    /// Like `Own`, for what fills the notch next to a rounded edge.
    Notch,
    /// Of a door or ladder.
    Part(u8),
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
            Self::Notch => 11,
            Self::Part(number) => number.into(),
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
    /// Of what hides everything behind it.
    pub indices: Vec<u16>,
    /// Of glass.
    pub glass: Vec<u16>,
}

impl Mesh {
    /// In bytes.
    pub fn size(&self) -> usize {
        size_of_val(&self.vertices[..])
            + size_of_val(&self.indices[..])
            + size_of_val(&self.glass[..])
    }

    /// How many vertices and indices there are.
    pub fn lengths(&self) -> [usize; 2] {
        [self.vertices.len(), self.indices.len()]
    }

    /// The lowest and the highest corner of the box around all vertices, from the lowest corner
    /// of the chunk.
    pub fn bounds(&self) -> [Vec3; 2] {
        let places = (self.vertices.iter()).map(|vertex| I16Vec3::from(vertex.position));
        let (low, high) = places.fold((I16Vec3::MAX, I16Vec3::MIN), |(low, high), at| {
            (low.min(at), high.max(at))
        });
        [low, high].map(|corner| corner.as_vec3() / Vertex::STEPS)
    }
}

/// How much of a chunk is built. Each uses less memory than the one before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Full,
    /// Without lumps, tufts and flowers, and with sharp boards.
    Bare,
    /// The same with sharp cubes and the simplest leaves, plants, doors and ladders. No blocks at all can
    /// make this larger than [`CHUNK_LIMIT`].
    Plain,
}

/// Two directions along each side of a cube. The first cross the second points out of it.
pub const CUBE: [(IVec3, IVec3); 6] = [
    (IVec3::Y, IVec3::Z),
    (IVec3::Z, IVec3::X),
    (IVec3::X, IVec3::Y),
    (IVec3::Z, IVec3::Y),
    (IVec3::X, IVec3::Z),
    (IVec3::Y, IVec3::X),
];

/// What to draw for the chunk whose lowest corner is at `origin`, in pieces of limited size.
/// Together they are at most [`CHUNK_LIMIT`], so a chunk with too many details loses some.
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
                Some(block) => match (looks.number(block), looks.shape(block)) {
                    (Some(look), Some(shape)) => Cell::Block(look, shape, Turn::of(block)),
                    _ => Cell::Air,
                },
            }));
        }
    }

    let mut builder = Builder {
        looks,
        cells,
        slopes: HashMap::new(),
        origin,
        detail,
        style: Style::Full,
        mesh: Mesh::default(),
    };
    builder.find_slopes();
    // A little less detail is hard to see, so that goes first.
    let less = detail.min(1);
    for (style, detail) in [
        (Style::Full, detail),
        (Style::Full, less),
        (Style::Bare, less),
    ] {
        builder.style = style;
        builder.detail = detail;
        if let Some(meshes) = builder.add_blocks(CHUNK_LIMIT) {
            return meshes;
        }
    }
    builder.style = Style::Plain;
    builder.detail = 0;
    builder.add_blocks(usize::MAX).unwrap_or_default()
}

/// How a block was placed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Turn {
    pub facing: Facing,
    pub open: bool,
}

impl Turn {
    fn of(block: u16) -> Self {
        let BlockState { facing, open, .. } = BlockState::of(block);
        Self { facing, open }
    }
}

/// What is at a position.
#[derive(Clone, Copy, PartialEq)]
pub enum Cell {
    Outside,
    Air,
    /// The number of its look, and the shape from there.
    Block(u16, Shape, Turn),
    /// A block of which only what [hangs](Slope::is_hanging) from the one above is left, with the
    /// number of its look. It is drawn with that one, and otherwise the place looks empty.
    Hanging(u16),
}

pub struct Builder<'a> {
    pub looks: &'a Looks,
    /// The chunk and [`REACH`] blocks around it.
    cells: Vec<Cell>,
    /// The shapes of all blocks near enough that are cut.
    pub slopes: HashMap<IVec3, Slope>,
    pub origin: IVec3,
    pub detail: u8,
    pub style: Style,
    pub mesh: Mesh,
}

impl Builder<'_> {
    /// Finds all blocks that are cut, and marks each [`Cell::Hanging`]. As far away as sides and
    /// rounded edges look.
    fn find_slopes(&mut self) {
        let mut hanging = Vec::new();
        for pos in places(IVec3::splat(-2), IVec3::splat(SIZE + 1)) {
            let Cell::Block(look, ..) = self.cell(pos) else {
                continue;
            };
            let role = |there| self.role(pos + IVec3::from(there));
            if !role([0; 3]).is_slope() {
                continue;
            }
            if Slope::is_hanging(role) {
                hanging.push((pos, look));
            } else if let Some(slope) = Slope::new(role).filter(|slope| *slope != Slope::WHOLE) {
                self.slopes.insert(pos, slope);
            }
        }
        for (pos, look) in hanging {
            self.cells[Self::index(pos)] = Cell::Hanging(look);
        }
    }

    /// Builds the whole chunk, or gives up if it takes more than `limit` bytes.
    fn add_blocks(&mut self, limit: usize) -> Option<Vec<Mesh>> {
        self.mesh = Mesh::default();
        let mut meshes = Vec::new();
        let mut size = 0;
        for y in 0..SIZE {
            for z in 0..SIZE {
                for x in 0..SIZE {
                    let pos = IVec3::new(x, y, z);
                    let Cell::Block(look, shape, state) = self.cell(pos) else {
                        continue;
                    };
                    if self.mesh.vertices.len() >= FULL_MESH {
                        size += self.mesh.size();
                        meshes.push(std::mem::take(&mut self.mesh));
                    }
                    if size + self.mesh.size() > limit {
                        return None;
                    }
                    match shape {
                        Shape::Cube | Shape::Pane => self.add_cube(pos, look),
                        Shape::Clump => self.add_foliage(pos, look, state),
                        Shape::Plant => self.add_plant(pos, look),
                        Shape::Door => self.add_door(pos, look, state.facing, state.open),
                        Shape::Ladder => self.add_ladder(pos, look, state.facing),
                        Shape::Branch => self.add_branch(pos, look, state.facing),
                    }
                }
            }
        }
        if !self.mesh.vertices.is_empty() {
            size += self.mesh.size();
            meshes.push(std::mem::take(&mut self.mesh));
        }
        (size <= limit).then_some(meshes)
    }

    pub fn cell(&self, pos: IVec3) -> Cell {
        self.cells[Self::index(pos)]
    }

    fn index(pos: IVec3) -> usize {
        let pos = pos + REACH;
        ((pos.y * PADDED_SIZE + pos.z) * PADDED_SIZE + pos.x) as usize
    }

    /// Whether nothing of a block of its own is here.
    pub fn is_empty(&self, pos: IVec3) -> bool {
        matches!(self.cell(pos), Cell::Air | Cell::Hanging(_))
    }

    pub fn has_shape(&self, pos: IVec3, shape: Shape) -> bool {
        matches!(self.cell(pos), Cell::Block(_, there, _) if there == shape)
    }

    /// Whether a whole cube is here.
    pub fn is_whole(&self, pos: IVec3) -> bool {
        self.has_shape(pos, Shape::Cube) && self.slope(pos) == Slope::WHOLE
    }

    /// Whether nothing can be seen through this.
    pub fn is_opaque(&self, pos: IVec3) -> bool {
        self.cell(pos) == Cell::Outside || self.is_whole(pos)
    }

    /// Whether nothing can be seen through any of the blocks around this one, corners too.
    fn is_buried(&self, pos: IVec3) -> bool {
        let range = || -1..=1;
        range().all(|y| range().all(|z| range().all(|x| self.is_opaque(pos + IVec3::new(x, y, z)))))
    }

    /// Whether this leaves no room for the rounded edge of a block next to it.
    fn is_full(&self, pos: IVec3) -> bool {
        matches!(
            self.cell(pos),
            Cell::Outside | Cell::Block(_, Shape::Cube | Shape::Pane, _)
        )
    }

    /// Whether the edge of a block between the sides towards `a` and `b` is rounded.
    pub fn is_rounded(&self, pos: IVec3, a: IVec3, b: IVec3) -> bool {
        let is_touched = |side: IVec3| {
            // What hangs from a slope is only next to the upright sides.
            self.is_full(pos + side) || side.y == 0 && self.is_below_slope(pos + side)
        };
        !is_touched(a) && !is_touched(b) && !self.is_full(pos + a + b)
    }

    pub fn rounding(&self, pos: IVec3) -> f32 {
        if self.slope(pos) != Slope::WHOLE {
            return 0.0;
        }
        // The next chunk may have another style, so its blocks keep their edges here.
        let is_inside = (pos & (SIZE - 1)) == pos;
        match self.cell(pos) {
            Cell::Block(look, ..) if self.style != Style::Plain || !is_inside => {
                self.looks.0[usize::from(look)].rounding
            }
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

    /// Adds triangles between vertices of one kind of block.
    pub fn add_triangles(&mut self, kind: Kind, indices: impl IntoIterator<Item = u16>) {
        if self.looks.0[usize::from(kind.look)].shape == Shape::Pane {
            self.mesh.glass.extend(indices);
        } else {
            self.mesh.indices.extend(indices);
        }
    }

    fn add_cube(&mut self, pos: IVec3, look: u16) {
        // Most blocks are deep in the ground, and this is much faster than going through their
        // sides.
        if self.is_buried(pos) {
            return;
        }
        let slope = self.slope(pos);
        if slope != Slope::WHOLE {
            return self.add_slope(pos, look, slope);
        }
        let wall = self.wall_up_to_slope(pos);
        let start = self.mesh.lengths();
        for (side, (u, v)) in CUBE.into_iter().enumerate() {
            let look = wall.unwrap_or_else(|| self.look_of_side(pos, look, u.cross(v)));
            self.add_side(pos, look, side);
        }
        if wall.is_some() {
            self.cut_at_slope(start, pos + IVec3::Y);
        }
        if self.detail > 0 && self.style == Style::Full && self.is_empty(pos + IVec3::Y) {
            self.add_flora(pos, look);
        }
    }

    fn add_side(&mut self, pos: IVec3, look: u16, side: usize) {
        let (u, v) = CUBE[side];
        let normal = u.cross(v);
        let front = pos + normal;
        if self.cell(front) == Cell::Outside {
            return;
        }
        // In the plain style, all glass hides glass.
        let is_glass_on_glass = self.style == Style::Plain
            && self.has_shape(pos, Shape::Pane)
            && self.has_shape(front, Shape::Pane);
        let is_same = !self.has_shape(pos, Shape::Cube) && self.cell(front) == self.cell(pos);
        if self.is_covered(pos, normal) || is_same || is_glass_on_glass {
            // A cube next to glass draws its own side there, notch or not.
            if self.has_shape(pos, Shape::Cube) || !self.is_opaque(front) {
                for (a, b) in [(u, v), (u, -v), (-u, v), (-u, -v)] {
                    self.add_notch(pos, look, side, a, b);
                }
            }
            return;
        }

        let radius = self.rounding(pos);
        let along_u = self.steps(pos, normal, u, v, radius);
        let along_v = self.steps(pos, normal, v, u, radius);
        let shades = self.corner_shades(front, u, v);
        let edges = [-u, u, -v, v].map(|edge| self.is_rounded(pos, normal, edge));
        let facing = match self.cell(pos) {
            Cell::Block(.., state) => state.facing as u32,
            _ => 0,
        };
        let kind = Kind::new(pos, look, Side::Cube(side), edges, Paint::Own).with_extra(facing);
        let random = hash(self.origin + pos, 0);

        let first = self.mesh.vertices.len() as u16;
        for &t in &along_v {
            for &s in &along_u {
                // From the middle of the block.
                let flat =
                    normal.as_vec3() * 0.5 + u.as_vec3() * (s - 0.5) + v.as_vec3() * (t - 0.5);
                let (position, normal) = self.round(pos, normal, flat, radius);
                let [a, b, c, d] = shades;
                let (low, high) = (a + (b - a) * s, c + (d - c) * s);
                let brightness = low + (high - low) * t;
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
                self.add_triangles(kind, corners.map(|corner: usize| quad[corner]));
            }
        }
        if self.style == Style::Full {
            self.add_lumps(pos, look, side);
        }
    }

    /// Fills the notch at a corner of a hidden side, if the block in front of it has a rounder
    /// edge between `a` and `b`. The notch ends exactly where the blocks do, because anything
    /// more would show through the sides next to it.
    pub fn add_notch(&mut self, pos: IVec3, look: u16, side: usize, a: IVec3, b: IVec3) {
        let (u, v) = CUBE[side];
        let normal = u.cross(v);
        let front = pos + normal;
        let radius_at = |pos| {
            let is_rounded = self.is_rounded(pos, a, b);
            if is_rounded { self.rounding(pos) } else { 0.0 }
        };
        let (own_radius, radius) = (radius_at(pos), radius_at(front));
        if radius <= own_radius {
            return;
        }

        // The outline of an edge from the side towards `b` to the side towards `a`.
        let outline = |pos, normal: IVec3, radius: f32, curve: &[f32]| -> Vec<Vec3> {
            let curve = curve.iter().rev();
            let away = curve.map(|part| part * radius).filter(|away| *away > 0.0);
            let away: Vec<_> = away.collect();
            let flat = |from_a: f32, from_b: f32| {
                normal.as_vec3() * 0.5 + a.as_vec3() * (0.5 - from_a) + b.as_vec3() * (0.5 - from_b)
            };
            let points = (away.iter().map(|away| flat(*away, 0.0)))
                .chain([flat(0.0, 0.0)])
                .chain(away.iter().rev().map(|away| flat(0.0, *away)));
            points
                .map(|flat| self.round(pos, normal, flat, radius).0)
                .collect()
        };
        let own = outline(pos, normal, own_radius, self.curve(own_radius));
        // The block in front may be in a chunk with less detail. In one with more, it hides
        // what is too much.
        let other = outline(front, -normal, radius, &[1.0]);

        // The same light as on what is next to it: the sides of blocks that go on in the same
        // plane, or else the rounded edge.
        let filled = |pos| self.has_shape(pos, Shape::Cube);
        let (facing, brightness) = if filled(pos + a) || filled(pos + b) {
            (
                normal.as_vec3(),
                shade([true, false, filled(front + a + b)]),
            )
        } else {
            let facing = (a + b).as_vec3().normalize();
            (facing, shade([false, false, filled(pos + a + b)]))
        };
        // Rounded on all sides, so that the shader neither grows it nor draws a line there.
        let kind = Kind::new(pos, look, Side::Cube(side), [true; 4], Paint::Notch);
        let random = hash(self.origin + pos, 0);
        let other = other.into_iter().map(|point| point + normal.as_vec3());
        let points: Vec<_> = other.chain(own.iter().copied()).collect();
        let (own_start, end) = (points.len() - own.len(), points.len());
        let first = self.mesh.vertices.len() as u16;
        for &point in &points {
            let [s, t] = [u, v].map(|along| point.dot(along.as_vec3()) + 0.5);
            let position = pos.as_vec3() + 0.5 + point;
            self.add_vertex(kind, position, facing, brightness, [s, t, random, 0.0]);
        }

        // Join the two outlines in the order of the angle around the middle of the curve.
        let angle = |index: usize| {
            let [x, y] = [a, b].map(|along| points[index].dot(along.as_vec3()) - 0.5 + radius);
            x.atan2(y)
        };
        let (mut i, mut j) = (0, own_start);
        while i + 1 < own_start || j + 1 < end {
            let take_other = j + 1 == end || (i + 1 < own_start && angle(i + 1) < angle(j + 1));
            let next = if take_other { i + 1 } else { j + 1 };
            let [x, y, z] = [i, j, next].map(|index| points[index]);
            let is_front = (y - x).cross(z - x).dot(normal.as_vec3()) > 0.0;
            let corners = if is_front { [i, j, next] } else { [j, i, next] };
            self.add_triangles(kind, corners.map(|corner| first + corner as u16));
            if take_other { i = next } else { j = next }
        }
    }

    /// Where a rounded edge has vertices, as parts of its radius.
    fn curve(&self, radius: f32) -> &'static [f32] {
        match self.detail {
            0 => &[1.0],
            1 => &[0.55, 1.0],
            _ if radius > 0.15 => &[0.36, 0.7, 1.0],
            _ => &[0.55, 1.0],
        }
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
        let curve = self.curve(radius);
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
    /// end of `v`, and the end of both.
    pub fn corner_shades(&self, front: IVec3, u: IVec3, v: IVec3) -> [f32; 4] {
        let filled = |offset: IVec3| self.is_whole(front + offset);
        [(-u, -v), (u, -v), (-u, v), (u, v)]
            .map(|(a, b)| shade([filled(a), filled(b), filled(a + b)]))
    }
}

/// Brightness of a corner. It is darker the more of the three blocks around it, in front of
/// the surface, are filled. If the first two are, they hide the third.
fn shade(filled: [bool; 3]) -> f32 {
    match filled {
        [true, true, _] => 0.0,
        _ => 1.0 - filled.map(f32::from).iter().sum::<f32>() / 3.0,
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

    /// With a number below 64 that the shader uses.
    pub fn with_extra(self, number: u32) -> Self {
        let packed = self.packed | number.min(63) << 26;
        Self { packed, ..self }
    }
}

/// All places in the box between two corners, with both of them. None if `high` is below `low`
/// along any axis.
pub fn places(low: IVec3, high: IVec3) -> impl Iterator<Item = IVec3> {
    (low.y..=high.y).flat_map(move |y| {
        (low.z..=high.z).flat_map(move |z| (low.x..=high.x).map(move |x| IVec3::new(x, y, z)))
    })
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

    /// Of slopes.
    const THICKNESS: f32 = 0.7;
    // Three blocks with rounder and rounder edges.
    const BRICK: u16 = 1;
    const STONE: u16 = 2;
    const LOG: u16 = 3;
    const GLASS: u16 = 4;
    const LEAVES: u16 = 5;
    const PLANT: u16 = 6;
    const ORE: u16 = 7;
    const GRASS: u16 = 8;
    const DOOR: u16 = 9;
    const LADDER: u16 = 10;
    const TILE: u16 = 11;
    const CHEST: u16 = 12;
    const UNKNOWN: u16 = 999;

    const FULL_BRIGHTNESS: i8 = 127;

    fn looks() -> Looks {
        let look = |shape, rounding| BlockLook {
            shape,
            is_wood: false,
            rounding,
            lumps: 0,
            tufts: 0.0,
            flowers: Chance::default(),
            autumn: Chance::default(),
            light: 0,
            role: Role::Solid,
            inside: 0,
            is_wall: true,
        };
        let half = Chance {
            part: 0.5,
            colors: 3,
        };
        Looks(vec![
            look(Shape::Cube, 0.0),
            look(Shape::Cube, 0.04),
            look(Shape::Cube, 0.1),
            BlockLook {
                is_wood: true,
                ..look(Shape::Cube, 0.4)
            },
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
            look(Shape::Door, 0.0),
            look(Shape::Ladder, 0.0),
            BlockLook {
                role: Role::Slope(THICKNESS.into()),
                ..look(Shape::Cube, 0.08)
            },
            BlockLook {
                is_wall: false,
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
        // It is drawn apart from what cannot be seen through.
        assert!(glass.indices.is_empty() && !glass.glass.is_empty());
        let stone = build_blocks(&[([4, 5, 6], STONE)]);
        assert!(!stone.indices.is_empty() && stone.glass.is_empty());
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
        first_hit(triangles, from, direction).is_some_and(|(_, is_back)| is_back)
    }

    /// How many times `direction` it is to the first triangle, and whether that shows its back.
    fn first_hit(triangles: &[[Vec3; 3]], from: Vec3, direction: Vec3) -> Option<(f32, bool)> {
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
        (nearest.0 < f32::MAX).then_some(nearest)
    }

    /// Doors of some height in the middle of a chunk, turned and next to each other from left to
    /// right as seen from their front.
    fn doors(facing: Facing, open: bool, height: i32, count: i32) -> Vec<[Vec3; 3]> {
        let door = BlockState {
            number: DOOR,
            facing,
            open,
        };
        let right = right_of(facing).as_ivec3();
        let blocks: Vec<_> = (0..count)
            .flat_map(|x| (0..height).map(move |y| (x, y)))
            .map(|(x, y)| {
                let pos = IVec3::splat(10) + right * x + IVec3::Y * y;
                (pos.to_array(), door.value())
            })
            .collect();
        triangles(&[build_blocks(&blocks)], IVec3::ZERO).collect()
    }

    /// Where the front is.
    fn front_of(facing: Facing) -> Vec3 {
        [Vec3::Z, Vec3::X, Vec3::NEG_Z, Vec3::NEG_X][facing as usize]
    }

    /// Right as seen by someone who looks at the front.
    fn right_of(facing: Facing) -> Vec3 {
        Vec3::Y.cross(front_of(facing))
    }

    #[test]
    fn a_closed_door_fills_its_opening_and_an_open_one_leaves_it_free() {
        for facing in Facing::ALL {
            let (front, right) = (front_of(facing), right_of(facing));
            for height in 1..=4 {
                for open in [false, true] {
                    let door = doors(facing, open, height, 1);
                    for (from, side) in [(front, 1.0), (-front, -1.0)] {
                        for step in 0..height * 10 {
                            let up = (step as f32 + 0.5) / 10.0;
                            for x in [-0.33, -0.12, 0.05, 0.23, 0.33] {
                                let foot = Vec3::new(10.5, 10.0, 10.5);
                                let start = foot + Vec3::Y * up + right * x + from * 3.0;
                                let hit = first_hit(&door, start, -from);
                                assert!(hit.is_none_or(|(_, is_back)| !is_back));
                                let is_lintel = up > height as f32 - 0.11;
                                // Open, only its edge and a handle are in the way on the left.
                                if !open || is_lintel {
                                    let (away, _) = hit.unwrap_or_else(|| {
                                        panic!("hole at {x} {up} of {height} {facing:?}")
                                    });
                                    // The door is at the front of its block.
                                    let plane = 3.0 - side * away;
                                    let plane = if side < 0.0 { away - 3.0 } else { plane };
                                    assert!((0.3..0.62).contains(&plane), "{plane}");
                                } else if x > -0.2 {
                                    assert!(hit.is_none(), "{x} {up} of {height} {facing:?}");
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn two_doors_side_by_side_mirror_each_other() {
        // How far it is to the doors, at places from the middle between the two.
        let away = |doors: &[[Vec3; 3]], facing, x: f32, up: f32| {
            let middle = Vec3::new(10.5, 10.0 + up, 10.5) + right_of(facing) * (0.5 + x);
            let front = front_of(facing);
            first_hit(doors, middle + front * 3.0, -front).map(|(away, _)| away)
        };
        for facing in Facing::ALL {
            let two = doors(facing, false, 2, 2);
            let three = doors(facing, false, 2, 3);
            let mut handles = 0;
            for step in 0..400 {
                let (x, up) = (
                    (step % 20) as f32 * 0.0497 + 0.011,
                    (step / 20) as f32 * 0.0993,
                );
                let [left, right] = [-x, x].map(|x| away(&two, facing, x, up).unwrap_or(9.0));
                assert!(
                    (left - right).abs() < 0.02,
                    "{facing:?} {x} {up}: {left} {right}"
                );
                // The handles meet in the middle.
                handles += u32::from(left < 2.45 && x < 0.3 && (0.8..1.1).contains(&up));
                // Of three, the one in the middle is like the first.
                let [first, second] =
                    [x - 1.0, x].map(|x| away(&three, facing, x, up).unwrap_or(9.0));
                assert!((first - second).abs() < 0.02, "{facing:?} {x} {up}");
            }
            assert!(handles > 0);
        }
    }

    /// The shader finds the side with the lock of a storage by what the vertices say.
    #[test]
    fn a_cube_shows_its_front_on_the_side_that_it_faces() {
        let shader = [
            include_str!("scene.wgsl"),
            include_str!("patterns/chest.wgsl"),
        ]
        .concat();
        let after = |start: &str, end: char| {
            let (_, rest) = shader.split_once(start).unwrap();
            rest.split_once(end).unwrap().0
        };
        let south = after("const SOUTH = ", ';');
        let fronts: Vec<usize> = after("const FRONT = array(", ')')
            .split(',')
            .map(|side| side.trim().replace("SOUTH", south))
            .map(|side| side.trim_end_matches('u').parse().unwrap())
            .collect();
        assert_eq!(fronts.len(), 4);
        for facing in Facing::ALL {
            let block = BlockState {
                facing,
                ..BlockState::of(BRICK)
            };
            let mesh = build_blocks(&[([10, 10, 10], block.value())]);
            assert!(!mesh.vertices.is_empty());
            for vertex in &mesh.vertices {
                let (u, v) = CUBE[fronts[(vertex.packed >> 26 & 3) as usize]];
                assert_eq!(u.cross(v).as_vec3(), front_of(facing), "{facing:?}");
            }
        }
    }

    #[test]
    fn a_ladder_is_at_the_back_of_its_block() {
        for facing in Facing::ALL {
            let block = BlockState {
                facing,
                ..BlockState::of(LADDER)
            };
            let mesh = build_blocks(&[([10, 10, 10], block.value())]);
            for vertex in &mesh.vertices {
                let from_middle = position(vertex) - Vec3::new(10.5, 10.5, 10.5);
                assert!(from_middle.dot(front_of(facing)) < 0.0, "{facing:?}");
            }
        }
    }

    /// Steps up to the south that go through three chunks, seen from above and from below.
    #[test]
    fn stairs_become_one_plane_also_between_chunks() {
        let looks = looks();
        let block = |pos: IVec3| {
            let is_step = (28..36).contains(&pos.x) && pos.y == pos.z && (20..44).contains(&pos.y);
            if is_step { TILE } else { AIR }
        };
        for detail in 0..=MAX_DETAIL {
            let (mut areas, mut upright) = ([0.0; 2], 0.0);
            for chunk in 0..8 {
                let origin = (IVec3::new(chunk, chunk >> 1, chunk >> 2) & 1) * SIZE;
                let meshes = build(&looks, origin, detail, |pos| Some(block(origin + pos)));
                for [a, b, c] in triangles(&meshes, origin) {
                    let across = (b - a).cross(c - a);
                    if across.y == 0.0 {
                        upright += across.length() / 2.0;
                        continue;
                    }
                    let is_underside = across.y < 0.0;
                    areas[usize::from(is_underside)] += across.length() / 2.0;
                    let below = if is_underside { THICKNESS } else { 0.0 };
                    for corner in [a, b, c] {
                        assert!((corner.y - corner.z + below).abs() < 0.01, "{corner}");
                    }
                }
            }
            let expected = 8.0 * 24.0 * 2.0_f32.sqrt();
            for area in areas {
                assert!((area - expected).abs() < 0.5, "{area} is not {expected}");
            }
            // Only the outer edge, and nothing between the steps.
            let expected = 2.0 * (8.0 + 24.0) * THICKNESS;
            assert!(
                (upright - expected).abs() < 0.5,
                "{upright} is not {expected}"
            );
        }
    }

    /// Its outline would show on the roof.
    #[test]
    fn the_side_of_a_step_on_a_wall_ends_below_the_steps_beside_it() {
        let block = |pos: IVec3| match pos.x {
            _ if (8..20).contains(&pos.y) && pos.y == pos.z => TILE,
            10 if (8..20).contains(&pos.z) && pos.y < pos.z => STONE,
            _ => AIR,
        };
        let meshes = build(&looks(), IVec3::ZERO, 0, |pos| Some(block(pos)));
        let mut corners = 0;
        for vertex in meshes.iter().flat_map(|mesh| &mesh.vertices) {
            let (at, bottom) = (position(vertex), self::block(vertex).y as f32);
            let is_beside = at.x == 10.0 || at.x == 11.0;
            let is_tile = vertex.look == TILE || self::block(vertex).y == self::block(vertex).z;
            if !is_tile || vertex.normal[0].abs() < 127 || at.y == bottom {
                continue;
            }
            assert!(is_beside, "{at}");
            assert!(at.y < at.z - THICKNESS + 0.01, "{at}");
            corners += 1;
        }
        assert!(corners > 10, "{corners}");
    }

    #[test]
    fn there_are_no_holes_between_blocks_and_chunks() {
        assert_no_holes(24, |seed, pos| {
            let random = |salt| hash(pos, 100 * seed + salt);
            if random(1) < 0.2 + 0.05 * (seed % 12) as f32 {
                [BRICK, STONE, LOG, TILE, TILE, TILE][(random(2) * 6.0) as usize]
            } else {
                AIR
            }
        });
    }

    /// Posts and the ends of walls have rounded edges, but not where a roof touches them.
    #[test]
    fn there_are_no_holes_between_a_roof_and_what_is_below_it() {
        assert_no_holes(72, |seed, pos| {
            let random = |pos, salt| hash(pos, 100 * seed + salt);
            let post = random(pos.with_y(0), 1);
            let [x, z] = [pos.x, pos.z].map(|along| along.min(4 - along));
            // A gable, a roof with four slopes, and valleys.
            let level = [x, x.min(z), x.max(z)][(seed / 2 % 3) as usize];
            match pos.y - level {
                2 if random(pos, 2) < 0.8 => TILE,
                // Tiles below others, on posts and in the air.
                0..2 if seed % 2 == 1 && random(pos, 3) < 0.4 => TILE,
                ..2 if post < 0.3 => LOG,
                ..2 if post < 0.6 => [BRICK, STONE, GLASS][(random(pos, 4) * 3.0) as usize],
                _ => AIR,
            }
        });
    }

    /// Whatever is below it: the place of the wall ends in a straight line where the roof is as
    /// thick as over an empty place.
    #[test]
    fn a_wall_goes_up_to_the_underside_of_a_roof() {
        // Rounded edges would make the wall a little smaller.
        let mut looks = looks();
        looks.0.iter_mut().for_each(|look| look.rounding = 0.0);
        // Where the lowest row starts, around the border between two chunks.
        for (bottom, has_tiles_below) in [(10, false), (10, true), (31, false), (30, true)] {
            // Blocks 4 to 10 along x, and a wall that is one block thick at z = 6.
            let level = |x: i32| (x - 4).min(10 - x);
            let block = |pos: IVec3| {
                let up = pos.y - bottom - level(pos.x);
                match pos.z {
                    _ if level(pos.x) < 0 || pos.y < 4 => AIR,
                    6..9 if up == 0 => TILE,
                    6..9 if up == -1 && has_tiles_below => TILE,
                    6 if up < 0 => BRICK,
                    _ => AIR,
                }
            };
            // From the front, and from the room.
            for (front, normal) in [(6.0, Vec3::NEG_Z), (7.0, Vec3::Z)] {
                let mut areas = [0.0; 2];
                for y in 0..2 {
                    let origin = IVec3::new(0, y, 0) * SIZE;
                    for mesh in build(&looks, origin, 2, |pos| Some(block(origin + pos))) {
                        for triangle in mesh.indices.as_chunks::<3>().0 {
                            let vertices = triangle.map(|i| &mesh.vertices[usize::from(i)]);
                            let corners = vertices.map(|v| position(v) + origin.as_vec3());
                            let [a, b, c] = corners;
                            let across = (b - a).cross(c - a);
                            if a.z != front || b.z != front || c.z != front {
                                continue;
                            }
                            if across.dot(normal) < 0.0 {
                                continue;
                            }
                            let is_roof = vertices[0].look != BRICK;
                            areas[usize::from(is_roof)] += across.length() / 2.0;
                            for at in corners {
                                let surface = (at.x - 4.0).min(11.0 - at.x) + bottom as f32;
                                let above = at.y - (surface - THICKNESS);
                                let is_right = if is_roof { above > -0.01 } else { above < 0.01 };
                                assert!(is_right, "{at} {is_roof}");
                            }
                        }
                    }
                }
                // Nothing is drawn twice or left out. The roof goes on behind the wall.
                let band = 7.0 * THICKNESS;
                let wall = 7.0 * (bottom - 4) as f32 + 3.5 * 3.5 - band;
                let expected = [wall, if normal.z < 0.0 { band } else { 0.0 }];
                for (area, expected) in areas.into_iter().zip(expected) {
                    assert!((area - expected).abs() < 0.05, "{area} is not {expected}");
                }
            }
        }
    }

    /// The place of the lower sides of a slope on a wall whose corners are rounded.
    #[test]
    fn a_wall_hides_the_lower_sides_of_a_roof_up_to_its_rounded_edges() {
        let mesh = build_blocks(&[
            ([8, 11, 6], TILE),
            ([8, 10, 6], BRICK),
            ([9, 10, 6], TILE),
            ([9, 9, 6], STONE),
        ]);
        let radius = looks().0[usize::from(STONE)].rounding;
        let mut found = [false; 2];
        for triangle in mesh.indices.as_chunks::<3>().0 {
            let vertices = triangle.map(|i| &mesh.vertices[usize::from(i)]);
            let is_low = block(vertices[0]) == IVec3::new(9, 10, 6) && side(vertices[0]) == 4;
            if !is_low {
                continue;
            }
            found[usize::from(vertices[0].look == STONE)] = true;
            let [a, b, c] = vertices.map(position);
            let size = a.max(b).max(c) - a.min(b).min(c);
            assert!(size.x.max(size.z) < radius + 0.01, "{a} {b} {c}");
        }
        // Of the roof and of the wall, or there would be holes.
        assert_eq!(found, [true; 2]);
    }

    #[test]
    fn nothing_that_sticks_out_of_a_wall_is_cut_at_a_roof() {
        let is_ball = |v: &&Vertex| side(v) == 6;
        let lumps = |blocks: &[([i32; 3], u16)]| {
            let mesh = build_blocks(blocks);
            let at = mesh.vertices.iter().filter(is_ball).map(position);
            at.collect::<Vec<_>>()
        };
        let all = lumps(&[([9, 9, 6], ORE)]);
        let below = lumps(&[([9, 9, 6], ORE), ([9, 10, 6], TILE), ([8, 11, 6], TILE)]);
        // Whole ones, and none in the roof. There are 4 on each of the 6 sides.
        assert!(!below.is_empty() && below.len() < all.len());
        assert_eq!(below.len() % (all.len() / 24), 0);
        for at in &below {
            assert!(all.contains(at) && at.y < 20.01 - at.x - THICKNESS, "{at}");
        }
    }

    #[test]
    fn a_chest_does_not_go_up_into_a_roof() {
        let above = |block| [([9, 9, 6], block), ([9, 10, 6], TILE), ([8, 11, 6], TILE)];
        let in_roof = |of| {
            let sides = sides(&build_blocks(&above(of)));
            (sides.iter()).any(|(pos, _, look)| *pos == IVec3::new(9, 10, 6) && *look == of)
        };
        assert!(in_roof(STONE) && !in_roof(CHEST));
    }

    /// Its outline would show as a dark line across the wall and the roof.
    #[test]
    fn a_wall_with_an_opening_hides_the_side_of_a_roof() {
        let mesh = build_blocks(&[
            ([8, 11, 6], TILE),
            ([8, 10, 6], BRICK),
            ([8, 9, 6], BRICK),
            ([9, 10, 6], TILE),
            ([9, 9, 6], BRICK),
            // Below that at x = 8 is the opening, so the edges there are rounded.
            ([9, 8, 6], BRICK),
        ]);
        for triangle in triangles(&[mesh], IVec3::ZERO) {
            let is_between = |at: &Vec3| at.x == 9.0 && (10.0..=11.0).contains(&at.y);
            assert!(!triangle.iter().all(is_between), "{triangle:?}");
        }
    }

    /// Glass does not go up into the roof, so what stands on it still looks like the roof.
    #[test]
    fn a_tile_on_glass_looks_like_the_underside_from_the_room() {
        let mut blocks = Vec::new();
        for z in 5..8 {
            blocks.extend([([5, 9, z], GLASS), ([5, 10, z], TILE)]);
            blocks.extend((5..8).map(|x| ([x, x + 6, z], TILE)));
        }
        let sides = sides(&build_blocks(&blocks));
        let looks_like = |look| sides.contains(&(IVec3::new(5, 10, 6), 0, look));
        assert!(looks_like(looks().0[usize::from(TILE)].inside) && !looks_like(TILE));
    }

    /// Roofs that players build have tiles below others, some of them or all.
    #[test]
    fn a_roof_looks_the_same_with_tiles_below_it() {
        let mut below = 0;
        for seed in 0..90_u32 {
            let random = |pos, salt| hash(pos, 100 * seed + salt);
            // Around the corner of the chunk, so that blocks in the next ones count as well.
            let start = IVec3::splat([-3, 10, SIZE - 4][(seed / 3 % 3) as usize]);
            let level = |at: IVec3| {
                let [x, z] = [at.x, at.z].map(|along| along.min(6 - along));
                match seed % 3 {
                    0 => x,
                    1 => x.min(z),
                    _ => x.max(z),
                }
            };
            let block = |at: IVec3| {
                let post = random(at.with_y(0), 1) < 0.1;
                match at.y - level(at) - 2 {
                    _ if at.min_element() < 0 || at.max_element() > 6 => AIR,
                    0 => TILE,
                    ..=-2 if post => LOG,
                    _ => AIR,
                }
            };
            let with_tiles = |at: IVec3| {
                let is_whole = |at: IVec3| {
                    let sides = [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z];
                    sides.iter().all(|side| level(at + side) == level(at))
                };
                let is_below = block(at + IVec3::Y) == TILE
                    && [at, at - IVec3::Y].map(block) == [AIR; 2]
                    && !is_whole(at);
                let part = [0.2, 0.5, 1.0][(seed / 9 % 3) as usize];
                if is_below && random(at, 2) < part {
                    TILE
                } else {
                    block(at)
                }
            };
            let looks = looks();
            let detail = (seed % 4).min(2) as u8;
            let bare = build(&looks, IVec3::ZERO, detail, |pos| Some(block(pos - start)));
            let full = build(&looks, IVec3::ZERO, detail, |pos| {
                Some(with_tiles(pos - start))
            });
            assert!(!bare.is_empty() && bare == full, "seed {seed}");
            below += (0..343)
                .map(|i| IVec3::new(i % 7, i / 7 % 7, i / 49))
                .filter(|at| with_tiles(*at) != block(*at))
                .count();
        }
        assert!(below > 1000, "{below}");
    }

    /// Also those that are cut to a shape with an inner corner.
    #[test]
    fn all_parts_of_a_roof_are_lit_from_their_front() {
        // The light in the notches next to rounded edges is another matter.
        let mut looks = looks();
        looks.0.iter_mut().for_each(|look| look.rounding = 0.0);
        let mut parts = 0;
        for seed in 0..60_u32 {
            let random = |pos, salt| hash(pos, 100 * seed + salt);
            let block = |pos: IVec3| {
                let at = pos - 8;
                if at.min_element() < 0 || at.max_element() > 4 {
                    return AIR;
                }
                match at.y - at.x.min(4 - at.x) {
                    2 if random(at, 2) < 0.8 => TILE,
                    ..2 if random(at.with_y(0), 1) < 0.3 => BRICK,
                    _ => AIR,
                }
            };
            for mesh in build(&looks, IVec3::ZERO, MAX_DETAIL, |pos| Some(block(pos))) {
                for triangle in mesh.indices.as_chunks::<3>().0 {
                    let vertices = triangle.map(|index| &mesh.vertices[usize::from(index)]);
                    let [a, b, c] = vertices.map(position);
                    let front = (b - a).cross(c - a);
                    if front.length() < 0.001 {
                        continue;
                    }
                    let [x, y, z, _] = vertices[0].normal.map(f32::from);
                    let facing = front.normalize().dot(Vec3::new(x, y, z) / 127.0);
                    assert!(facing > 0.99, "seed {seed}: {a} {b} {c} faces {facing}");
                    parts += 1;
                }
            }
        }
        assert!(parts > 5000, "{parts}");
    }

    /// Looks from many places at 5 x 5 x 5 blocks, for each seed. `block` gets places from 0 to 4.
    #[track_caller]
    fn assert_no_holes(seeds: u32, block: impl Fn(u32, IVec3) -> u16) {
        const WIDTH: i32 = 5;
        for seed in 0..seeds {
            // Around the corner where 8 chunks meet.
            let start = IVec3::splat(SIZE - 2);
            let random = |pos: IVec3, salt: u32| hash(pos, 100 * seed + salt);
            let block = |pos: IVec3| {
                let at = pos - start;
                if at.min_element() >= 0 && at.max_element() < WIDTH {
                    block(seed, at)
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

    /// How often a line leaves a surface minus how often it enters it. That is 0 for every
    /// line if the surface has no holes, however it is folded.
    fn exits(triangles: &[[Vec3; 3]], from: Vec3, direction: Vec3) -> i32 {
        let crossing = |&[a, b, c]: &[Vec3; 3]| {
            let sides =
                [(a, b), (b, c), (c, a)].map(|(p, q)| (p - from).cross(q - from).dot(direction));
            if sides.iter().all(|side| *side > 0.0) {
                -1
            } else {
                i32::from(sides.iter().all(|side| *side < 0.0))
            }
        };
        triangles.iter().map(crossing).sum()
    }

    #[test]
    fn there_are_no_holes_in_tree_tops() {
        // Around the corner where 8 chunks meet.
        let corner = IVec3::splat(SIZE);
        let looks = looks();
        for seed in 0..12_u32 {
            let block = |pos: IVec3| {
                let from = pos - corner;
                let is_leaf = if seed < 8 {
                    // Leaves with gaps.
                    let is_near = from.min_element() >= -3 && from.max_element() < 3;
                    is_near && hash(pos, seed) < 0.3 + 0.1 * seed as f32
                } else if from.with_y(0) == IVec3::ZERO {
                    // Leaves around a trunk that is longer than the tree top.
                    return if from.y.abs() < 6 { LOG } else { AIR };
                } else {
                    from.abs().max_element() <= 1
                };
                if is_leaf { LEAVES } else { AIR }
            };
            let mut surface = Vec::new();
            for chunk in 0..8 {
                let place = IVec3::new(chunk, chunk >> 1, chunk >> 2) & 1;
                let origin = place * SIZE;
                // Mostly different levels of detail next to each other.
                let detail = (hash(place, 50 + seed) * 3.0) as u8;
                for mut mesh in build(&looks, origin, detail, |pos| Some(block(origin + pos))) {
                    let Mesh {
                        vertices, indices, ..
                    } = &mut mesh;
                    // Without single leaves, which have the first edge set.
                    let (triangles, _) = indices.as_chunks::<3>();
                    let is_surface = |&&[first, ..]: &&[u16; 3]| {
                        let vertex = &vertices[usize::from(first)];
                        vertex.look == LEAVES && vertex.packed >> 18 & 1 == 0
                    };
                    let only = triangles.iter().filter(is_surface).flatten();
                    *indices = only.copied().collect();
                    surface.extend(self::triangles(&[mesh], origin));
                }
            }
            assert!(surface.len() > 100);

            let mut holes = 0;
            for ray in 0..3000 {
                let number = |salt| hash(IVec3::new(ray, seed as i32, 0), salt) - 0.5;
                let target = corner.as_vec3() + 6.0 * Vec3::new(number(1), number(2), number(3));
                let direction = Vec3::new(number(4), number(5), number(6)).normalize();
                // Gaps thinner than this come from rounding.
                let is_hole = [Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z].iter().all(|shift| {
                    let from = target - direction * 20.0 + shift * 0.005;
                    exits(&surface, from, direction) != 0
                });
                holes += i32::from(is_hole);
            }
            assert_eq!(holes, 0, "seed {seed}");
        }
    }

    #[test]
    fn only_the_notch_of_a_hidden_side_is_drawn() {
        let mut notches = 0;
        for seed in 0..12_u32 {
            let block = |pos: IVec3| {
                let is_inside = pos.min_element() >= 4 && pos.max_element() < 12;
                let number = (hash(pos, seed) * 6.0) as usize;
                if is_inside {
                    [AIR, AIR, AIR, BRICK, STONE, LOG][number]
                } else {
                    AIR
                }
            };
            let looks = looks();
            let detail = (seed % 3) as u8;
            let meshes = build(&looks, IVec3::ZERO, detail, |pos| Some(block(pos)));
            for vertex in meshes.iter().flat_map(|mesh| &mesh.vertices) {
                let (u, v) = CUBE[side(vertex)];
                let normal = u.cross(v);
                let front = self::block(vertex) + normal;
                if block(front) == AIR {
                    continue;
                }
                // The place on the block in front, away from its middle.
                let away = position(vertex) - front.as_vec3() - 0.5;
                let [x, y] = [u, v].map(|along| away.dot(along.as_vec3()).abs());
                let radius = looks.0[usize::from(block(front))].rounding;
                let corner = Vec3::new(x, y, 0.0) - (0.5 - radius);
                // Only next to the rounded edge, and not inside of it.
                assert!(corner.x > -0.01 && corner.y > -0.01, "{vertex:?}");
                assert!(corner.truncate().length() > radius - 0.01, "{vertex:?}");
                // Not past the block it is on, and the shader does not grow it.
                assert!(x <= 0.5 && y <= 0.5);
                let [a, b] = [u, v].map(|along| along * away.dot(along.as_vec3()).signum() as i32);
                let own = self::block(vertex);
                if [a, b, a + b].iter().all(|side| block(own + side) == AIR) {
                    let radius = looks.0[usize::from(block(own))].rounding;
                    let corner = (Vec3::new(x, y, 0.0) - (0.5 - radius)).truncate();
                    assert!(corner.max(glam::Vec2::ZERO).length() < radius + 0.01);
                }
                assert_eq!(vertex.packed >> 18 & 15, 15);
                assert_eq!(away.dot(normal.as_vec3()), -0.5);
                notches += 1;
            }
        }
        assert!(notches > 1000);
    }

    #[test]
    fn a_notch_has_the_light_of_its_surroundings() {
        // A log on the ground, next to a wall of one block.
        let log = IVec3::new(4, 5, 4);
        for wall in [AIR, STONE] {
            let block = |pos: IVec3| match pos {
                _ if pos.y < 5 => STONE,
                _ if pos == log => LOG,
                IVec3 { x: 5, y: 5, z: 5 } => wall,
                _ => AIR,
            };
            let meshes = build(&looks(), IVec3::ZERO, MAX_DETAIL, |pos| Some(block(pos)));
            let vertices = meshes.iter().flat_map(|mesh| &mesh.vertices);
            let on_ground = vertices.filter(|v| position(v).y == 5.0 && self::block(v).y == 4);
            let (notches, ground): (Vec<&Vertex>, Vec<&Vertex>) =
                on_ground.partition(|v| self::block(v) == log - IVec3::Y);
            let mut corners = 0;
            for notch in notches {
                for other in ground.iter().filter(|v| v.position == notch.position) {
                    // Between two blocks, sides differ by which of them they are next to.
                    if other.normal[3] > 0 {
                        assert_eq!(notch.normal, other.normal);
                        corners += 1;
                    }
                }
            }
            assert!(corners >= 8, "{corners}");
        }

        // Without anything beside it, it is as bright as the edge.
        let mesh = build_blocks(&[([4, 5, 6], LOG), ([4, 5, 7], STONE)]);
        let is_notch = |v: &&Vertex| block(v) == IVec3::new(4, 5, 7) && side(v) == 5;
        assert!(mesh.vertices.iter().any(|v| is_notch(&v)));
        let mut notches = mesh.vertices.iter().filter(is_notch);
        assert!(notches.all(|v| v.normal[3] == FULL_BRIGHTNESS && v.normal[2] == 0));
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

    fn of_tree(number: u16, facing: Facing) -> u16 {
        BlockState::of_tree(number, facing).value()
    }

    #[test]
    fn leaves_of_a_generated_tree_have_the_color_that_it_says() {
        for (facing, paint) in [
            (Facing::South, Paint::Own),
            (Facing::East, Paint::Autumn(0)),
            (Facing::West, Paint::Autumn(2)),
        ] {
            // Also beside the trunk of another tree.
            let mesh = build_blocks(&[
                ([4, 5, 6], of_tree(LEAVES, facing)),
                ([5, 5, 6], LOG),
                ([5, 6, 6], LEAVES),
            ]);
            let leaves = mesh.vertices.iter();
            let leaves: Vec<_> = leaves
                .filter(|v| v.look == LEAVES && block(v) == IVec3::new(4, 5, 6))
                .collect();
            assert!(!leaves.is_empty());
            assert!(leaves.iter().all(|v| v.packed >> 22 == paint.number()));
        }
    }

    #[test]
    fn a_branch_is_one_piece_from_its_trunk_to_its_end() {
        let trunk = IVec3::new(SIZE - 2, 10, 10);
        // Along x into the next chunk, up, and around a corner.
        let branch = [
            ([1, 0, 0], Facing::East),
            ([2, 1, 0], Facing::East),
            ([3, 1, 0], Facing::East),
            ([3, 2, 1], Facing::South),
        ];
        let branch = branch.map(|(at, facing)| (trunk + IVec3::from(at), facing));
        let world = |pos: IVec3| match branch.iter().find(|(at, _)| *at == pos) {
            Some((_, facing)) => of_tree(LOG, *facing),
            None if pos.with_y(0) == trunk.with_y(0) && (0..20).contains(&pos.y) => LOG,
            None => AIR,
        };
        // Where the points of each block are in the world.
        let mut points: HashMap<IVec3, Vec<Vec3>> = HashMap::new();
        for origin in [IVec3::ZERO, IVec3::X * SIZE] {
            for mesh in build(&looks(), origin, MAX_DETAIL, |pos| {
                Some(world(origin + pos))
            }) {
                for vertex in mesh.vertices.iter().filter(|v| side(v) == 6) {
                    let there = points.entry(origin + block(vertex)).or_default();
                    there.push(origin.as_vec3() + position(vertex));
                }
            }
        }
        assert_eq!(points.len(), branch.len());
        for pair in branch.windows(2) {
            let [a, b] = [&points[&pair[0].0], &points[&pair[1].0]];
            let shared = a.iter().filter(|a| b.iter().any(|b| a.distance(*b) < 0.01));
            assert!(shared.count() >= 9, "a gap between {pair:?}");
        }
        // It starts inside of the trunk.
        let mut first = points[&branch[0].0].iter();
        assert!(first.any(|at| at.x < trunk.x as f32 + 0.9));

        // Without the trunk, the open end is closed.
        let mesh = build_blocks(&[([4, 5, 6], of_tree(LOG, Facing::East))]);
        let is_end = |v: &&Vertex| v.packed >> 22 & 15 == Paint::Heads.number();
        assert!(mesh.vertices.iter().filter(is_end).count() > 4);
    }

    #[test]
    fn bounds_fit_exactly_around_a_mesh() {
        let blocks = [BRICK, STONE, LOG, GLASS, LEAVES];
        // From a single block to so many that the chunk comes in several pieces.
        for part in [0.0, 0.4] {
            let block = |pos: IVec3| {
                let is_filled = pos == IVec3::new(0, 9, 4) || hash(pos, 0) < part;
                let kind = (hash(pos, 1) * blocks.len() as f32) as usize;
                Some(if is_filled { blocks[kind] } else { AIR })
            };
            let meshes = build(&looks(), IVec3::ZERO, 1, block);
            assert_eq!(meshes.len() > 1, part > 0.0);
            for mesh in meshes {
                let [low, high] = mesh.bounds();
                let places: Vec<_> = mesh.vertices.iter().map(position).collect();
                assert!(places.iter().all(|at| at.clamp(low, high) == *at));
                // Each side of the box has a vertex on it.
                for axis in 0..3 {
                    assert!(places.iter().any(|at| at[axis] == low[axis]));
                    assert!(places.iter().any(|at| at[axis] == high[axis]));
                }
            }
        }
    }

    #[test]
    fn leaves_turn_only_above_a_trunk() {
        // One autumn color for every place with a trunk.
        let mut looks = looks();
        looks.0[usize::from(LEAVES)].autumn.part = 1.0;
        let paints = |block: &dyn Fn(IVec3) -> u16| {
            let mut paints = std::collections::HashMap::new();
            for x in 0..2 {
                let origin = IVec3::X * x * SIZE;
                for mesh in build(&looks, origin, 1, |pos| Some(block(origin + pos))) {
                    for vertex in mesh.vertices.iter().filter(|v| v.look == LEAVES) {
                        paints.insert(origin + self::block(vertex), vertex.packed >> 22);
                    }
                }
            }
            assert!(paints.len() > 10);
            paints
        };
        let own = Paint::Own.number();

        // Hedges of several widths and heights through two chunks, up and down steps in both
        // directions, with bumps of one block.
        let ground = |pos: IVec3| {
            let steps = (pos.x + pos.z).div_euclid(3).rem_euclid(6);
            let bump = i32::from(hash(pos.with_y(0), 1) < 0.1);
            8 + steps.min(6 - steps) + bump
        };
        for (width, height) in [(1, 1), (1, 3), (2, 2), (5, 2)] {
            let hedge = paints(&|pos| match pos.y - ground(pos) {
                ..=0 => GRASS,
                up if up <= height && (10..10 + width).contains(&pos.z) => LEAVES,
                _ => AIR,
            });
            let colors: Vec<_> = hedge.iter().filter(|(_, paint)| **paint != own).collect();
            assert!(colors.is_empty(), "{width} {height}: {colors:?}");
        }
        // Leaves that cover a thin wall on both sides.
        let wall = paints(&|pos| match pos {
            IVec3 {
                y: 5..10, z: 10, ..
            } => BRICK,
            IVec3 {
                y: 5..12, z: 9..12, ..
            } => LEAVES,
            _ => AIR,
        });
        assert!(wall.values().all(|paint| *paint == own));

        // A tree on both sides of the border, with a platform of planks against its trunk.
        for x in SIZE - 4..SIZE + 4 {
            let trunk = IVec3::new(x, 10, 10);
            let tree = paints(&|pos| match pos - trunk {
                IVec3 {
                    x: 0,
                    z: 0,
                    y: ..=0,
                } => LOG,
                IVec3 { x: 1, z: 0, y: -1 } => BRICK,
                IVec3 { x, y: -1..=1, z } if x * x + z * z <= 10 => LEAVES,
                _ => AIR,
            });
            assert!(tree.values().all(|paint| *paint != own), "{x}: {tree:?}");
        }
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

        // Each lump knows the side that it sticks out of.
        let ore = build_blocks(&[([4, 5, 6], ORE)]);
        for (number, (u, v)) in CUBE.into_iter().enumerate() {
            let out = u.cross(v).as_vec3();
            let lumps = (ore.vertices.iter())
                .filter(|vertex| side(vertex) == 6 && vertex.packed >> 26 == number as u32);
            let away = lumps.map(|vertex| (position(vertex) - Vec3::new(4.5, 5.5, 6.5)).dot(out));
            let (low, high) = away.fold((f32::MAX, f32::MIN), |(low, high), away| {
                (low.min(away), high.max(away))
            });
            assert!(
                low > 0.2 && high > 0.5,
                "side {number}: from {low} to {high}"
            );
        }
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
    fn no_chunk_is_larger_than_the_limit() {
        // The most details that a look can have.
        let mut looks = looks();
        looks.0.push(BlockLook {
            rounding: 0.4,
            lumps: 8,
            ..looks.0[usize::from(GRASS)].clone()
        });
        let worst = looks.0.len() as u16 - 1;
        looks.0.push(BlockLook {
            rounding: 0.4,
            ..looks.0[usize::from(GLASS)].clone()
        });
        let other_glass = looks.0.len() as u16 - 1;
        // Not one tall door with the first kind.
        let other_door = BlockState {
            facing: Facing::East,
            open: true,
            ..BlockState::of(DOOR)
        };
        let other_door = other_door.value();

        for [even, odd, outside] in [
            [worst, AIR, AIR],
            [worst, PLANT, AIR],
            [AIR, worst, worst],
            [PLANT, worst, worst],
            [LEAVES, worst, worst],
            [GLASS, other_glass, AIR],
            [PLANT, PLANT, AIR],
            [LEAVES, AIR, AIR],
            [DOOR, DOOR, AIR],
            [DOOR, other_door, AIR],
            [DOOR, AIR, AIR],
            [LADDER, LADDER, AIR],
            [DOOR, LADDER, AIR],
            [worst, DOOR, AIR],
            [LEAVES, DOOR, AIR],
            [PLANT, LADDER, AIR],
            [TILE, AIR, AIR],
            [TILE, worst, AIR],
            [TILE, PLANT, AIR],
            [TILE, DOOR, AIR],
        ] {
            let block = |pos: IVec3| {
                let is_inside = (pos & (SIZE - 1)) == pos;
                Some(match pos.element_sum() % 2 {
                    // Those of the other chunks cover all sides, but not their corners.
                    0 if !is_inside => outside,
                    _ if !is_inside => AIR,
                    0 => even,
                    _ => odd,
                })
            };
            // What is too large with the most details gets the level in between.
            for detail in [0, MAX_DETAIL] {
                let meshes = build(&looks, IVec3::ZERO, detail, block);
                let size: usize = meshes.iter().map(Mesh::size).sum();
                assert!(size <= CHUNK_LIMIT, "{even} {odd} {detail}: {size}");
                // Still there, on every side and in every layer.
                let blocks = meshes
                    .iter()
                    .flat_map(|mesh| &mesh.vertices)
                    .map(self::block);
                let blocks: std::collections::HashSet<_> = blocks.collect();
                let outer = |pos: &IVec3| pos.min_element() == 0 || pos.max_element() == SIZE - 1;
                let count = blocks.iter().filter(|pos| outer(pos)).count();
                assert!(count > 2500, "{even} {odd} {detail}: {count}");
            }
        }
    }

    #[test]
    fn a_dense_building_keeps_its_details() {
        // Floors and walls 4 apart, with windows. A part of the walls is ore, and plants are
        // in a part of the free places.
        let size = |ore: f32, plants: f32| {
            let rooms = |pos: IVec3| {
                let at = pos & 3;
                let wall = match hash(pos, 1) {
                    part if part < ore => ORE,
                    _ => [BRICK, LOG, STONE][(hash(pos, 2) * 3.0) as usize],
                };
                Some(match (at.x == 0, at.y == 0, at.z == 0) {
                    (true, false, false) | (false, false, true) if at.y == 2 => GLASS,
                    (false, false, false) if at.y == 1 && hash(pos, 3) < plants => PLANT,
                    (false, false, false) => AIR,
                    _ => wall,
                })
            };
            let meshes = build(&looks(), IVec3::ZERO, MAX_DETAIL, rooms);
            let has_lumps = (meshes.iter().flat_map(|mesh| &mesh.vertices))
                .any(|vertex| vertex.look == ORE && side(vertex) == 6);
            assert_eq!(has_lumps, ore > 0.0);
            meshes.iter().map(Mesh::size).sum::<usize>()
        };
        let empty = size(0.0, 0.0);
        assert!(empty < CHUNK_LIMIT / 4, "{empty}");
        let furnished = size(0.0, 0.05);
        assert!(
            furnished > 2 * empty && furnished < CHUNK_LIMIT * 2 / 3,
            "{furnished}"
        );
        // This is too much for the highest detail, but nothing is left out.
        size(0.1, 0.05);
    }

    #[test]
    fn notches_are_covered_between_levels_of_detail() {
        // A sharp block, and a round one in front of it in a chunk with another level.
        let block = |pos: IVec3| match pos {
            IVec3 { x: 31, y: 5, z: 5 } => STONE,
            IVec3 { x: 32, y: 5, z: 5 } => LOG,
            _ => AIR,
        };
        for (detail, other) in [(0, 2), (1, 0), (2, 0), (2, 1), (2, 2)] {
            let mut all = Vec::new();
            for (x, detail) in [(0, detail), (1, other)] {
                let origin = IVec3::X * x * SIZE;
                let meshes = build(&looks(), origin, detail, |pos| Some(block(origin + pos)));
                all.extend(triangles(&meshes, origin));
            }
            for ray in 0..2000 {
                let number = |salt| 0.4 * hash(IVec3::new(ray, 0, 0), salt);
                let target = Vec3::new(32.0, 6.0 - number(1), 5.0 + number(2));
                let from = Vec3::new(35.0, 7.0, 4.0);
                let is_open = sees_a_back(&all, from, target - from);
                assert!(!is_open, "{detail} {other} {target}");
            }
        }
    }

    #[test]
    fn plain_chunks_fit_next_to_others() {
        // Two chunks with a wall through both. The first has too many details for its limit.
        let mut looks = looks();
        looks.0.push(BlockLook {
            rounding: 0.4,
            lumps: 8,
            ..looks.0[usize::from(STONE)].clone()
        });
        let worst = looks.0.len() as u16 - 1;
        let block = |pos: IVec3| match pos {
            _ if pos.y < 24 && pos.x < 32 && pos & 1 == IVec3::ZERO => worst,
            IVec3 { z: 5, .. } if pos.y >= 28 && pos.y < 31 && pos.x >= 26 => LOG,
            _ => AIR,
        };
        let mut all = Vec::new();
        for x in 0..2 {
            let origin = IVec3::X * x * SIZE;
            let meshes = build(&looks, origin, MAX_DETAIL, |pos| Some(block(origin + pos)));
            let wall = triangles(&meshes, origin).filter(|[a, ..]| a.y > 27.0);
            all.extend(wall);
        }
        // Look at the upper edges of the wall, where the chunks meet.
        for ray in 0..400 {
            let number = |salt| 0.3 * hash(IVec3::new(ray, 0, 0), salt);
            let (y, z) = (31.0 - number(1), number(2));
            for x in [30.0, 34.0] {
                for (from_z, to_z) in [(2.0, 5.0 + z), (9.0, 6.0 - z)] {
                    let from = Vec3::new(x, 33.0, from_z);
                    let target = Vec3::new(32.0, y, to_z);
                    assert!(!sees_a_back(&all, from, target - from), "{from} {target}");
                }
            }
        }
    }

    #[test]
    fn large_meshes_come_in_pieces_that_indices_can_reach() {
        let checkered = |pos: IVec3| {
            let is_ore = pos.y == 4 && pos.x < 16 && pos.element_sum() % 2 == 0;
            Some(if is_ore { ORE } else { AIR })
        };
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
