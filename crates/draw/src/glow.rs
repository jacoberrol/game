//! The light of lanterns and of all other blocks that shine. Makes no graphics calls.
//!
//! Light takes the shortest way through what is not solid, and loses 1 for each block of it.
//! What is left is kept for each block in cubes, and only for those that some light reaches.
//! The shader blends between blocks, so that the edges of light are round.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use game_core::catalog::MAX_LIGHT;
use game_core::{CHUNK_SIZE, WORLD_HEIGHT};
use glam::IVec3;

use crate::mesh::Shape;

/// The width of a cube of light in blocks. Also for the shader.
pub const BRICK: i32 = 16;
/// With a border of one block of the cubes next to it, to blend with.
pub const PADDED_BRICK: i32 = BRICK + 2;

const SIZE: i32 = CHUNK_SIZE as i32;
/// How far away what lights the border of a chunk can be.
const PAD: i32 = MAX_LIGHT as i32 + 1;
/// The width of the space that light is spread in.
const SPACE: i32 = SIZE + 2 * PAD;
/// How many blocks of the way one block of leaves counts as.
const LEAVES: f32 = 3.0;

/// A place that shines, and how far.
pub type Source = (IVec3, u8);

/// How light gets through a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Passing {
    Free,
    /// Every block on the way counts as [`LEAVES`].
    Slowly,
    Never,
}

impl Passing {
    /// `is_open` is only for doors.
    pub fn through(shape: Shape, is_open: bool) -> Self {
        match shape {
            Shape::Door if is_open => Self::Free,
            Shape::Cube | Shape::Door => Self::Never,
            Shape::Clump => Self::Slowly,
            Shape::Pane | Shape::Plant | Shape::Ladder | Shape::Branch => Self::Free,
        }
    }
}

/// The light in a cube of blocks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Brick {
    /// The lowest corner in the world, without the border.
    pub origin: IVec3,
    /// For each block, how much light is left of [`MAX_LIGHT`], and whether light can be there.
    /// Both times 255. In rows along x, then y, then z.
    pub texels: Vec<[u8; 2]>,
}

impl Brick {
    /// In bytes.
    pub fn size(&self) -> u64 {
        size_of_val(&self.texels[..]) as u64
    }

    /// The lowest corner of its chunk.
    pub fn chunk(&self) -> IVec3 {
        self.origin.div_euclid(IVec3::splat(SIZE)) * SIZE
    }
}

/// Replaces the light of one chunk in that of several.
pub fn replace_chunk(all: &mut Vec<Brick>, chunk: IVec3, new: &[Brick]) {
    all.retain(|brick| brick.chunk() != chunk);
    all.extend(new.iter().cloned());
}

/// How far a place is from a chunk and the border around it, in a straight line.
fn to_chunk(place: IVec3, origin: IVec3) -> f32 {
    let nearest = place.clamp(origin - 1, origin + SIZE);
    (place - nearest).as_vec3().length()
}

/// Whether a source can light some of a chunk or its border.
fn reaches((place, light): Source, origin: IVec3) -> bool {
    to_chunk(place, origin) < f32::from(light)
}

/// Whether a change of the block at `place` can change the light of a source in a chunk. The
/// block can be the source.
pub fn reaches_through(source: Source, place: IVec3, origin: IVec3) -> bool {
    /// Light also has to go around the corners of a block, and does not pass its middle.
    const BESIDE: f32 = 2.0;
    if source.0 == place {
        return reaches(source, origin);
    }
    let there = (place - source.0).as_vec3().length();
    let on = to_chunk(place, origin);
    // The cubes of light say which blocks are solid, too, also where it is dark.
    (on == 0.0 && reaches(source, origin)) || there + on < f32::from(source.1) + BESIDE
}

/// The light in the chunk at `origin`. `sources` has at least all that can reach it, in any
/// order. `passing` says how light gets through the block at a place.
pub fn light_chunk(
    origin: IVec3,
    sources: &[Source],
    passing: impl Fn(IVec3) -> Passing,
) -> Vec<Brick> {
    let sources: Vec<Source> = (sources.iter().copied())
        .filter(|source| reaches(*source, origin))
        .collect();
    if sources.is_empty() {
        return Vec::new();
    }
    let mut space = Space {
        low: origin - PAD,
        passing,
        light: vec![0.0; SPACE.pow(3) as usize],
        roots: vec![0; SPACE.pow(3) as usize],
        waiting: BinaryHeap::new(),
    };
    for &(place, light) in &sources {
        space.offer(place, f32::from(light), place);
    }
    space.spread();

    let mut bricks = Vec::new();
    let per_side = SIZE / BRICK;
    for number in 0..per_side.pow(3) {
        let at = IVec3::new(
            number % per_side,
            number / per_side % per_side,
            number / per_side.pow(2),
        );
        bricks.extend(space.brick(origin + at * BRICK, &sources));
    }
    bricks
}

struct Space<F> {
    /// The lowest corner in the world.
    low: IVec3,
    passing: F,
    light: Vec<f32>,
    /// For each place, the last one that the light came straight from: what shines, or a place
    /// where the way turned. Straight ways make round edges of light.
    roots: Vec<u32>,
    waiting: BinaryHeap<Waiting>,
}

impl<F: Fn(IVec3) -> Passing> Space<F> {
    fn index(&self, place: IVec3) -> Option<usize> {
        let at = place - self.low;
        let is_inside = at.min_element() >= 0 && at.max_element() < SPACE;
        is_inside.then_some(((at.z * SPACE + at.y) * SPACE + at.x) as usize)
    }

    fn place(&self, index: u32) -> IVec3 {
        let index = index as i32;
        self.low + IVec3::new(index % SPACE, index / SPACE % SPACE, index / SPACE.pow(2))
    }

    fn offer(&mut self, place: IVec3, light: f32, root: IVec3) {
        if let Some(index) = self.index(place)
            && let Some(root) = self.index(root)
            && light > self.light[index] + 1e-3
        {
            self.light[index] = light;
            self.roots[index] = root as u32;
            self.waiting.push(Waiting { light, place });
        }
    }

    /// From the brightest place to darker ones.
    fn spread(&mut self) {
        while let Some(Waiting { light, place }) = self.waiting.pop() {
            let index = self.index(place).expect("only places inside wait");
            if light < self.light[index] {
                continue;
            }
            let root_light = self.light[self.roots[index] as usize];
            let root = self.place(self.roots[index]);
            for number in (0..27).filter(|number| *number != 13) {
                let step = IVec3::new(number % 3, number / 3 % 3, number / 9) - 1;
                let next = place + step;
                let Some(there) = self.index(next).map(|index| self.light[index]) else {
                    continue;
                };
                let straight = root_light - (next - root).as_vec3().length();
                // No way through this place can be better than a straight one.
                if straight <= there + 1e-3 {
                    continue;
                }
                match (self.passing)(next) {
                    Passing::Never => {}
                    Passing::Slowly => {
                        if self.is_open(place, next, true) {
                            let left = light - step.as_vec3().length() * LEAVES;
                            self.offer(next, left, next);
                        }
                    }
                    Passing::Free if self.is_open(root, next, false) => {
                        self.offer(next, straight, root);
                    }
                    Passing::Free => {
                        if self.is_open(place, next, true) {
                            self.offer(next, light - step.as_vec3().length(), place);
                        }
                    }
                }
            }
        }
    }

    /// Whether light can go straight from the middle of one block to that of another. `leaves`
    /// is whether it can go through them.
    fn is_open(&self, from: IVec3, to: IVec3, leaves: bool) -> bool {
        let along = (to - from).abs();
        let step = (to - from).signum();
        let mut done = IVec3::ZERO;
        while done != along {
            // The part of the way to the next side of a block along each axis.
            let next = [0, 1, 2].map(|axis| {
                if done[axis] == along[axis] {
                    f32::INFINITY
                } else {
                    (done[axis] as f32 + 0.5) / along[axis] as f32
                }
            });
            let nearest = next.into_iter().fold(f32::INFINITY, f32::min);
            let crossed = next.map(|way| i32::from(way < nearest + 1e-5));
            // Not between two blocks that touch only at an edge.
            for part in 1..8 {
                let part = IVec3::new(part & 1, part >> 1 & 1, part >> 2);
                if part.cmple(IVec3::from(crossed)).all() {
                    match (self.passing)(from + (done + part) * step) {
                        Passing::Never => return false,
                        Passing::Slowly if !leaves => return false,
                        _ => {}
                    }
                }
            }
            done += IVec3::from(crossed);
        }
        true
    }

    /// `None` if it is dark.
    fn brick(&self, origin: IVec3, sources: &[Source]) -> Option<Brick> {
        let mut is_lit = false;
        let mut texels = Vec::with_capacity(PADDED_BRICK.pow(3) as usize);
        let range = || -1..=BRICK;
        for z in range() {
            for y in range() {
                for x in range() {
                    let place = origin + IVec3::new(x, y, z);
                    let light = self.index(place).map_or(0.0, |index| self.light[index]);
                    is_lit |= light > 0.0;
                    let is_open = (self.passing)(place) != Passing::Never
                        || sources.iter().any(|(source, _)| *source == place);
                    let light = (light / f32::from(MAX_LIGHT) * 255.0).round() as u8;
                    texels.push([light, if is_open { 255 } else { 0 }]);
                }
            }
        }
        is_lit.then_some(Brick { origin, texels })
    }
}

/// A place whose light may still spread. The brightest comes first.
struct Waiting {
    light: f32,
    place: IVec3,
}

impl Ord for Waiting {
    fn cmp(&self, other: &Self) -> Ordering {
        // Always the same order, or chunks next to each other could differ.
        (self.light.total_cmp(&other.light))
            .then_with(|| self.place.to_array().cmp(&other.place.to_array()))
    }
}

impl PartialOrd for Waiting {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Waiting {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Waiting {}

/// How many cubes of light the index has along x and z, and along y. It repeats after that, far
/// beyond all land that is kept. Also for the shader.
pub const INDEX_WIDTH: i32 = 64;
pub const INDEX_HEIGHT: i32 = WORLD_HEIGHT as i32 / BRICK;

/// Which slot of the graphics memory has the light of which cube of blocks.
pub struct Slots {
    /// For each cube, 1 more than the number of its slot, or 0 where it is dark.
    index: Vec<u32>,
    /// Slots that had a cube which is gone. The others that are free come after `used`.
    free: Vec<u32>,
    used: u32,
    /// How many there can be.
    limit: u32,
}

impl Slots {
    pub fn new(limit: u32) -> Self {
        Self {
            index: vec![0; (INDEX_WIDTH * INDEX_WIDTH * INDEX_HEIGHT) as usize],
            free: Vec::new(),
            used: 0,
            limit,
        }
    }

    pub fn index(&self) -> &[u32] {
        &self.index
    }

    /// Where the cube at `origin` is in the index.
    fn at(origin: IVec3) -> usize {
        let at = origin.div_euclid(IVec3::splat(BRICK));
        let (x, z) = (at.x.rem_euclid(INDEX_WIDTH), at.z.rem_euclid(INDEX_WIDTH));
        ((z * INDEX_HEIGHT + at.y) * INDEX_WIDTH + x) as usize
    }

    /// Makes all of a chunk dark but for these cubes, which are in it. Returns the slot to put
    /// each into, or `None` if there are none left. Calls `changed` with each place in the index
    /// that changes.
    pub fn replace(
        &mut self,
        chunk: IVec3,
        bricks: &[&Brick],
        mut changed: impl FnMut(usize, u32),
    ) -> Vec<Option<u32>> {
        let per_side = SIZE / BRICK;
        let places = (0..per_side.pow(3)).map(|number| {
            chunk
                + BRICK
                    * IVec3::new(
                        number % per_side,
                        number / per_side % per_side,
                        number / per_side.pow(2),
                    )
        });
        // First all that get dark, so that their slots can be used again.
        let is_dark = |place: &IVec3| bricks.iter().all(|brick| brick.origin != *place);
        for at in places.filter(is_dark).map(Self::at) {
            let earlier = std::mem::take(&mut self.index[at]);
            if earlier > 0 {
                self.free.push(earlier - 1);
                changed(at, 0);
            }
        }
        let slots = bricks.iter().map(|brick| {
            let at = Self::at(brick.origin);
            if self.index[at] == 0 {
                let unused = (self.used < self.limit).then_some(self.used);
                let slot = self.free.pop().or(unused)?;
                self.used = self.used.max(slot + 1);
                self.index[at] = slot + 1;
                changed(at, slot + 1);
            }
            Some(self.index[at] - 1)
        });
        slots.collect()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use super::*;
    use crate::mesh::hash;

    const CHUNK: IVec3 = IVec3::new(64, 32, 96);
    const MIDDLE: IVec3 = IVec3::new(80, 48, 112);

    /// How much light is left at each place in and around a chunk. Fails if cubes do not agree
    /// about their borders.
    fn light(
        origin: IVec3,
        sources: &[Source],
        passing: impl Fn(IVec3) -> Passing,
    ) -> Box<dyn Fn(IVec3) -> f32> {
        let mut light = HashMap::new();
        for brick in light_chunk(origin, sources, passing) {
            assert_eq!(brick.chunk(), origin);
            for (index, texel) in (0..).zip(&brick.texels) {
                let at = IVec3::new(
                    index % PADDED_BRICK,
                    index / PADDED_BRICK % PADDED_BRICK,
                    index / PADDED_BRICK.pow(2),
                );
                let earlier = light.insert(brick.origin + at - 1, *texel);
                assert!(earlier.is_none_or(|earlier| earlier == *texel));
            }
        }
        Box::new(move |place| {
            let texel = light.get(&place);
            texel.map_or(0.0, |texel| f32::from(texel[0]) / 17.0)
        })
    }

    /// As exact as a texel can be.
    fn is_close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.04
    }

    fn places() -> impl Iterator<Item = IVec3> {
        (0..SIZE.pow(3))
            .map(|index| CHUNK + IVec3::new(index % SIZE, index / SIZE % SIZE, index / SIZE.pow(2)))
    }

    #[test]
    fn light_ends_at_its_number_all_around() {
        // Also into a chunk from far outside.
        let outside = CHUNK + IVec3::new(5, 9, 0) - IVec3::Z * (i32::from(MAX_LIGHT) - 1);
        for (there, strength) in [
            (MIDDLE, 1),
            (MIDDLE, 2),
            (MIDDLE, 7),
            (MIDDLE, 12),
            (MIDDLE, MAX_LIGHT),
            (outside, MAX_LIGHT),
        ] {
            let light = light(CHUNK, &[(there, strength)], |_| Passing::Free);
            let mut brightest = 0.0_f32;
            for place in places() {
                let away = (place - there).as_vec3().length();
                let expected = (f32::from(strength) - away).max(0.0);
                assert!(is_close(light(place), expected), "{strength} {place}");
                brightest = brightest.max(light(place));
            }
            assert!(brightest > 0.9);
        }
    }

    #[test]
    fn solid_blocks_stop_light_and_others_do_not() {
        let room = |kind| {
            move |place: IVec3| {
                let is_wall = (place - MIDDLE).abs().max_element() == 3;
                if is_wall { kind } else { Passing::Free }
            }
        };
        let outside = MIDDLE + IVec3::X * 5;
        let at = |kind| light(CHUNK, &[(MIDDLE, 12)], room(kind))(outside);
        assert_eq!(at(Passing::Never), 0.0);
        assert!(is_close(at(Passing::Free), 7.0));
        // One block of leaves counts as three.
        assert!(is_close(at(Passing::Slowly), 5.0));

        assert_eq!(Passing::through(Shape::Cube, false), Passing::Never);
        assert_eq!(Passing::through(Shape::Clump, false), Passing::Slowly);
        assert_eq!(Passing::through(Shape::Pane, false), Passing::Free);
        assert_eq!(Passing::through(Shape::Plant, false), Passing::Free);
        assert_eq!(Passing::through(Shape::Ladder, false), Passing::Free);
        assert_eq!(Passing::through(Shape::Door, false), Passing::Never);
        assert_eq!(Passing::through(Shape::Door, true), Passing::Free);
    }

    #[test]
    fn light_leaves_a_solid_source_and_stays_out_of_others() {
        let post = MIDDLE + IVec3::X * 2;
        let passing = |place| {
            if place == MIDDLE || place == post {
                Passing::Never
            } else {
                Passing::Free
            }
        };
        let light = light(CHUNK, &[(MIDDLE, 12)], passing);
        assert!(is_close(light(MIDDLE), 12.0) && is_close(light(MIDDLE + IVec3::X), 11.0));
        assert_eq!(light(post), 0.0);
        // Around the post: longer than straight, shorter than block by block.
        let behind = light(MIDDLE + IVec3::X * 3);
        assert!(behind > 7.0 && behind < 9.0, "{behind}");

        // The shader leaves out what is not open, but the source counts.
        let bricks = light_chunk(CHUNK, &[(MIDDLE, 12)], passing);
        let is_open = |place: IVec3| {
            let origin = place.div_euclid(IVec3::splat(BRICK)) * BRICK;
            let at = place - origin + 1;
            let brick = bricks.iter().find(|brick| brick.origin == origin).unwrap();
            brick.texels[((at.z * PADDED_BRICK + at.y) * PADDED_BRICK + at.x) as usize][1]
        };
        assert_eq!(
            [MIDDLE, post, MIDDLE + IVec3::X].map(is_open),
            [255, 0, 255]
        );
    }

    #[test]
    fn light_does_not_pass_between_blocks_that_touch_at_an_edge() {
        // Two rooms that meet only at an edge.
        let is_open = |place: IVec3| {
            let at = place - MIDDLE;
            at.y == 0
                && ((0..3).contains(&at.x) && (0..3).contains(&at.z)
                    || (3..6).contains(&at.x) && (3..6).contains(&at.z))
        };
        let light = light(CHUNK, &[(MIDDLE + IVec3::new(1, 0, 1), 12)], |place| {
            if is_open(place) {
                Passing::Free
            } else {
                Passing::Never
            }
        });
        assert!(light(MIDDLE + IVec3::new(2, 0, 2)) > 10.0);
        assert_eq!(light(MIDDLE + IVec3::new(3, 0, 3)), 0.0);
    }

    #[test]
    fn light_goes_around_corners_and_gets_weaker_by_the_way() {
        // Along x and then along z.
        let is_open = |place: IVec3| {
            let at = place - MIDDLE;
            at.y == 0 && (at.z == 0 && (0..=5).contains(&at.x) || at.x == 5 && at.z >= 0)
        };
        let light = light(CHUNK, &[(MIDDLE, 12)], |place| {
            if is_open(place) {
                Passing::Free
            } else {
                Passing::Never
            }
        });
        for step in 0..7 {
            let expected = 12.0 - 5.0 - step as f32;
            assert!(is_close(light(MIDDLE + IVec3::new(5, 0, step)), expected));
        }
        assert_eq!(light(MIDDLE + IVec3::new(5, 0, 7)), 0.0);
    }

    #[test]
    fn the_strongest_light_counts_in_any_order() {
        let sources = [
            (MIDDLE, 12),
            (MIDDLE + IVec3::X * 6, 5),
            (MIDDLE - IVec3::Z * 9, 9),
        ];
        let mut reversed = sources;
        reversed.reverse();
        let one = light(CHUNK, &sources, |_| Passing::Free);
        let other = light(CHUNK, &reversed, |_| Passing::Free);
        for place in places() {
            let left =
                |(there, light): Source| f32::from(light) - (place - there).as_vec3().length();
            let strongest = sources.into_iter().map(left).fold(0.0, f32::max);
            assert!(is_close(one(place), strongest));
            assert_eq!(one(place), other(place));
        }
    }

    /// Also where light only just gets by a block that is beside its way.
    #[test]
    fn a_block_that_changes_light_is_known_to_reach_it() {
        let mut different = 0;
        for step in 0..2000 {
            let random = |salt, from: i32, to: i32| {
                from + (hash(IVec3::new(step, 5, 5), salt) * (to - from) as f32) as i32
            };
            // Weak lights just outside of the chunk.
            let there = CHUNK + IVec3::new(random(1, 4, 20), random(2, 4, 20), random(3, -4, 0));
            let source = (there, random(4, 1, 4) as u8);
            let near = IVec3::new(random(5, -1, 2), random(6, -1, 2), random(7, -1, 2));
            let changed = there + near;
            let passing = |is_solid| {
                move |place| {
                    let is_other = step % 2 == 0 && hash(place, step as u32) < 0.2;
                    if is_other || is_solid && place == changed {
                        Passing::Never
                    } else {
                        Passing::Free
                    }
                }
            };
            let build = |is_solid| light_chunk(CHUNK, &[source], passing(is_solid));
            if build(false) != build(true) {
                different += 1;
                assert!(
                    reaches_through(source, changed, CHUNK),
                    "{source:?} {changed}"
                );
            }
        }
        assert!(different > 20, "{different}");
    }

    #[test]
    fn chunks_next_to_each_other_agree() {
        // Many kinds of blocks around the corner of 8 chunks.
        let passing = |place| match (hash(place, 1) * 10.0) as u32 {
            0..3 => Passing::Never,
            3 => Passing::Slowly,
            _ => Passing::Free,
        };
        let sources = [
            (CHUNK + IVec3::new(2, 3, -4), 12),
            (CHUNK + IVec3::new(-9, 0, 5), MAX_LIGHT),
            (CHUNK + IVec3::new(4, -12, 1), 9),
        ];
        let lights: Vec<_> = (0..8)
            .map(|index| CHUNK - SIZE * IVec3::new(index & 1, index >> 1 & 1, index >> 2))
            .map(|origin| (origin, light(origin, &sources, passing)))
            .collect();
        let mut compared = 0;
        for index in 0..20_i32.pow(3) {
            let place = CHUNK - 10 + IVec3::new(index % 20, index / 20 % 20, index / 400);
            // All chunks that have the place inside or on their border.
            let found: Vec<_> = (lights.iter())
                .filter(|(origin, _)| {
                    let at = place - *origin;
                    at.min_element() >= -1 && at.max_element() <= SIZE
                })
                .map(|(_, light)| light(place))
                .collect();
            assert!(
                found.windows(2).all(|pair| pair[0] == pair[1]),
                "{place}: {found:?}"
            );
            compared += usize::from(found.len() > 1 && found[0] > 0.0);
        }
        assert!(compared > 500, "{compared}");
    }

    #[test]
    fn every_cube_of_light_has_a_slot_of_its_own() {
        const LIMIT: u32 = 40;
        let mut slots = Slots::new(LIMIT);
        let mut index = slots.index().to_vec();
        // The cubes in each chunk that have a slot, and what is in each slot.
        let mut lit: HashMap<IVec3, Vec<IVec3>> = HashMap::new();
        let mut held: HashMap<u32, IVec3> = HashMap::new();
        let mut was_full = false;
        for step in 0..2000 {
            let random = |salt| hash(IVec3::new(step, 0, 0), salt);
            // Also over the edge where the index starts again.
            let at = IVec3::new(30 + (random(1) * 4.0) as i32, (random(2) * 4.0) as i32, 31);
            let chunk = SIZE * at;
            let count = if random(3) < 0.3 {
                0
            } else {
                (random(4) * 9.0) as i32
            };
            let bricks: Vec<_> = (0..count)
                .map(|number| Brick {
                    origin: chunk + BRICK * IVec3::new(number & 1, number >> 1 & 1, number >> 2),
                    texels: Vec::new(),
                })
                .collect();
            let bricks: Vec<_> = bricks.iter().collect();
            let given = slots.replace(chunk, &bricks, |at, value| index[at] = value);

            for old in lit.remove(&chunk).into_iter().flatten() {
                held.retain(|_, there| *there != old);
            }
            assert_eq!(given.len(), bricks.len());
            for (brick, slot) in bricks.iter().zip(given) {
                let shown = index[Slots::at(brick.origin)];
                assert_eq!(shown, slot.map_or(0, |slot| slot + 1));
                if let Some(slot) = slot {
                    assert!(slot < LIMIT);
                    assert!(held.insert(slot, brick.origin).is_none(), "used twice");
                    lit.entry(chunk).or_default().push(brick.origin);
                } else {
                    was_full = true;
                    assert_eq!(held.len(), LIMIT as usize, "there was room");
                }
            }
            assert_eq!(index, slots.index());
            assert_eq!(index.iter().filter(|value| **value > 0).count(), held.len());
        }
        assert!(was_full);
    }

    #[test]
    fn the_index_has_room_for_all_land_that_is_kept() {
        // As far as columns are kept, on both sides of the camera.
        let across = 2 * 10 * SIZE / BRICK + 2;
        let mut places = HashSet::new();
        for x in 0..across {
            for z in 0..across {
                for y in 0..INDEX_HEIGHT {
                    let place = Slots::at(BRICK * IVec3::new(x + 50, y, z + 90));
                    assert!(places.insert(place));
                }
            }
        }
        assert!(
            places
                .iter()
                .all(|place| *place < Slots::new(1).index().len())
        );
    }
}
