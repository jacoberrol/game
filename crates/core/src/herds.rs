//! Herds of animals: where the animals can stand and walk, and how players shear them.
//!
//! An animal stands in the middle of a place, which is a block with room above it. The server
//! chooses where it goes. How it gets there follows from its [`Walk`] and the time alone, so the
//! client shows it in the same place.

use std::ops::RangeInclusive;

use serde::Deserialize;

use crate::block::Facing;
use crate::catalog::{Catalog, ItemCounts};
use crate::movement::Space;
use crate::position::{BlockPos, PlotPos};
use crate::random::Random;
use crate::{PLOT_SIZE, TICKS_PER_SECOND, WORLD_HEIGHT};

/// The most animals in one herd.
pub const MAX_ANIMALS: u32 = 32;
/// The most places in one walk.
pub const MAX_WALK: usize = 7;

/// The numbers in `data/herds.toml`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub animals: u32,
    /// What an animal gives when it is shorn.
    pub gives: ItemCounts,
    shear_seconds: f64,
    pub regrow_minutes: u32,
    /// In blocks per second.
    pub walk_speed: f64,
    rest_seconds: Rest,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Rest {
    least: f64,
    most: f64,
}

impl Settings {
    /// Parses the text of `herds.toml` and checks it against the catalog.
    pub fn parse(text: &str, catalog: &Catalog) -> Result<Self, String> {
        let settings: Self =
            toml::from_str(text).map_err(|error| format!("invalid herd settings: {error}"))?;
        let Rest { least, most } = settings.rest_seconds;
        // Not a number is in no range.
        for (ok, rule) in [
            (
                (1..=MAX_ANIMALS).contains(&settings.animals),
                "animals must be from 1 to 32",
            ),
            (
                (settings.gives.keys()).all(|item| catalog.item(item).is_some()),
                "gives must name items",
            ),
            (
                (0.05..=60.0).contains(&settings.shear_seconds),
                "shear_seconds must be from 0.05 to 60",
            ),
            (
                (0.1..=10.0).contains(&settings.walk_speed),
                "walk_speed must be from 0.1 to 10",
            ),
            (
                (0.5..=600.0).contains(&least) && (least..=600.0).contains(&most),
                "rest_seconds must be from 0.5 to 600, and least at most as large as most",
            ),
        ] {
            if !ok {
                return Err(format!("invalid herd settings: {rule}"));
            }
        }
        Ok(settings)
    }

    /// How many inputs in a row it takes to shear an animal.
    pub fn shear_steps(&self) -> u32 {
        (self.shear_seconds * f64::from(TICKS_PER_SECOND)).round() as u32
    }

    /// How many steps an animal stays in its place.
    pub fn rest_steps(&self, random: &mut Random) -> u64 {
        let Rest { least, most } = self.rest_seconds;
        let seconds = least + (most - least) * f64::from(random.fraction());
        (seconds * f64::from(TICKS_PER_SECOND)) as u64
    }
}

/// The way of an animal, from the first of its places to the last, where it stays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Walk {
    /// Each is beside the one before, and at most one block higher or lower. Never empty.
    places: Vec<BlockPos>,
    /// Where the animal looks in the last place.
    facing: Facing,
}

/// Where an animal is at a moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stand {
    /// The middle of the feet.
    pub position: [f64; 3],
    pub facing: Facing,
}

impl Walk {
    /// `None` if these places are no way.
    pub fn new(places: Vec<BlockPos>, facing: Facing) -> Option<Self> {
        let is_step = |pair: &[BlockPos]| {
            facing_from(pair[0], pair[1]).is_some() && pair[0].y().abs_diff(pair[1].y()) <= 1
        };
        let is_way = (1..=MAX_WALK).contains(&places.len()) && places.windows(2).all(is_step);
        is_way.then_some(Self { places, facing })
    }

    pub fn standing(place: BlockPos, facing: Facing) -> Self {
        let places = vec![place];
        Self { places, facing }
    }

    pub fn places(&self) -> &[BlockPos] {
        &self.places
    }

    pub fn facing(&self) -> Facing {
        self.facing
    }

    /// The last place.
    pub fn end(&self) -> BlockPos {
        self.places[self.places.len() - 1]
    }

    /// How many blocks it is long, seen from above.
    pub fn length(&self) -> f64 {
        (self.places.len() - 1) as f64
    }

    /// Where the animal is after so many blocks of the way.
    pub fn at(&self, way: f64) -> Stand {
        let way = way.clamp(0.0, self.length());
        let index = way as usize;
        let middle = |place: BlockPos| {
            [
                f64::from(place.x()) + 0.5,
                f64::from(place.y()),
                f64::from(place.z()) + 0.5,
            ]
        };
        let from = middle(self.places[index]);
        let Some(&next) = self.places.get(index + 1) else {
            return Stand {
                position: from,
                facing: self.facing,
            };
        };
        let to = middle(next);
        let part = way.fract();
        // It is up before its front reaches a higher block, and goes down once its back is past the
        // edge.
        const JUMP: f64 = 0.35;
        let rise = if to[1] > from[1] {
            part / JUMP
        } else {
            1.0 - (1.0 - part) / JUMP
        };
        let rise = rise.clamp(0.0, 1.0);
        let rise = rise * rise * (3.0 - 2.0 * rise);
        let between = |axis: usize, part: f64| from[axis] + (to[axis] - from[axis]) * part;
        Stand {
            position: [between(0, part), between(1, rise), between(2, part)],
            facing: facing_from(self.places[index], next).unwrap_or(self.facing),
        }
    }
}

/// The way from a place to one beside it, however high that is.
fn facing_from(from: BlockPos, to: BlockPos) -> Option<Facing> {
    let along = |from: u32, to: u32| to as i32 - from as i32;
    Facing::of_side([along(from.x(), to.x()), 0, along(from.z(), to.z())])
}

/// The sides of an animal from the middle of its feet: its back, its front, a side, and its top.
const BACK: f64 = 0.75;
const FRONT: f64 = 1.05;
const SIDE: f64 = 0.4;
const TOP: f64 = 1.1;

/// How far away a look from the eyes meets something with these corners. 0 if the eyes are inside.
pub(crate) fn meets(
    eye: [f64; 3],
    direction: [f64; 3],
    low: [f64; 3],
    high: [f64; 3],
) -> Option<f64> {
    let (mut start, mut end) = (0.0_f64, f64::INFINITY);
    for axis in 0..3 {
        if direction[axis] == 0.0 {
            if !(low[axis]..=high[axis]).contains(&eye[axis]) {
                return None;
            }
            continue;
        }
        let [one, other] = [low[axis], high[axis]].map(|side| (side - eye[axis]) / direction[axis]);
        start = start.max(one.min(other));
        end = end.min(one.max(other));
    }
    (start <= end).then_some(start)
}

impl Stand {
    /// How far away a look from the eyes meets the animal, which counts as larger by `margin` on
    /// all sides, and the place of the animal itself that is nearest to where it does.
    pub(crate) fn meets(
        &self,
        eye: [f64; 3],
        direction: [f64; 3],
        margin: f64,
    ) -> Option<(f64, [f64; 3])> {
        let [x, _, z] = self.facing.direction().map(f64::from);
        // As the animal sees it: to its left or right, up, and ahead.
        let turned = |[right, up, back]: [f64; 3]| [right * z - back * x, up, right * x + back * z];
        let from = turned([0, 1, 2].map(|axis| eye[axis] - self.position[axis]));
        let direction = turned(direction);
        let (low, high) = ([-SIDE, 0.0, -BACK], [SIDE, TOP, FRONT]);
        let larger = [
            low.map(|side| side - margin),
            high.map(|side| side + margin),
        ];
        let away = meets(from, direction, larger[0], larger[1])?;
        let [side, up, ahead] = [0, 1, 2]
            .map(|axis| (from[axis] + direction[axis] * away).clamp(low[axis], high[axis]));
        let nearest = [side * z + ahead * x, up, ahead * z - side * x];
        let nearest = [0, 1, 2].map(|axis| nearest[axis] + self.position[axis]);
        Some((away, nearest))
    }
}

/// The land of one herd. `space` tells how one could move through the place of a block, which is
/// solid where the land is not loaded.
pub struct Meadow<F> {
    pub plot: PlotPos,
    pub space: F,
}

fn moved(place: BlockPos, [x, y, z]: [i32; 3]) -> Option<BlockPos> {
    let [from_x, from_y, from_z] = [place.x(), place.y(), place.z()].map(|at| at as i32);
    BlockPos::new(from_x + x, from_y + y, from_z + z)
}

/// Whether two animals in these places would be in each other's way.
fn is_close(one: BlockPos, other: BlockPos) -> bool {
    one.x().abs_diff(other.x()) <= 1
        && one.z().abs_diff(other.z()) <= 1
        && one.y().abs_diff(other.y()) <= 2
}

impl<F: Fn(BlockPos) -> Space> Meadow<F> {
    fn is(&self, place: BlockPos, by: [i32; 3], space: Space) -> bool {
        moved(place, by).is_some_and(|place| (self.space)(place) == space)
    }

    /// Whether an animal has ground and room here, whatever is around it.
    fn fits(&self, place: BlockPos) -> bool {
        // Above the world, nothing is in the way.
        let is_top = place.y() == WORLD_HEIGHT - 1;
        place.plot() == self.plot
            && self.is(place, [0, 0, 0], Space::Free)
            && (is_top || self.is(place, [0, 1, 0], Space::Free))
            && self.is(place, [0, -1, 0], Space::Solid)
    }

    /// Whether the head of an animal in this place is not in a block.
    pub fn can_face(&self, place: BlockPos, facing: Facing) -> bool {
        self.is(place, facing.direction(), Space::Free)
    }

    /// Whether an animal can stay here.
    fn is_place(&self, place: BlockPos) -> bool {
        self.fits(place) && Facing::ALL.iter().any(|way| self.can_face(place, *way))
    }

    /// The place beside this one, if an animal can walk there.
    fn step(&self, from: BlockPos, way: Facing) -> Option<BlockPos> {
        let [x, _, z] = way.direction();
        let to = [0, 1, -1].into_iter().find_map(|y| {
            let to = moved(from, [x, y, z])?;
            self.fits(to).then_some(to)
        })?;
        // Also room for the head on the way, which is above the lower one of the places.
        let (low, high) = if to.y() > from.y() {
            (from, to)
        } else {
            (to, from)
        };
        let has_room = low.y() == high.y()
            || moved(low, [0, 2, 0]).is_none_or(|above| (self.space)(above) == Space::Free);
        has_room.then_some(to)
    }

    /// The same way, but it ends at the next place after so many blocks where the animal can stay.
    pub fn stopped(&self, walk: &Walk, way: f64) -> Walk {
        let places = &walk.places;
        let next = (way.max(0.0).ceil() as usize).min(places.len() - 1);
        let stop = (next..places.len() - 1).find_map(|last| {
            // Where it looks on the way there, or if it has not left, where it was about to go.
            let step = last.max(1);
            let facing = facing_from(places[step - 1], places[step])?;
            let facing = self.turned(places[last], facing);
            self.can_face(places[last], facing).then(|| Walk {
                places: places[..=last].to_vec(),
                facing,
            })
        });
        stop.unwrap_or_else(|| walk.clone())
    }

    /// Whether an animal can go on with its walk after so many blocks of it.
    pub fn allows(&self, walk: &Walk, way: f64) -> bool {
        let places = &walk.places[(way.max(0.0) as usize).min(walk.places.len() - 1)..];
        let is_open = |pair: &[BlockPos]| {
            facing_from(pair[0], pair[1])
                .is_some_and(|facing| self.step(pair[0], facing) == Some(pair[1]))
        };
        places.iter().all(|&place| self.fits(place))
            && places.windows(2).all(is_open)
            && self.can_face(walk.end(), walk.facing)
    }

    /// The nearest place in the plot where an animal can stay, if possible away from the others.
    /// `None` only if the land is built up to the top of the world everywhere.
    pub fn nearest(&self, to: BlockPos, others: &[BlockPos]) -> Option<BlockPos> {
        let within = |at: u32, reach: u32, low: u32, high: u32| -> RangeInclusive<u32> {
            at.saturating_sub(reach).max(low)..=(at + reach).min(high)
        };
        let [low_x, low_z] = [self.plot.x(), self.plot.z()].map(|plot| plot * PLOT_SIZE);
        // Larger and larger, because most have to go only a few blocks.
        [2, 6, 16, WORLD_HEIGHT].into_iter().find_map(|reach| {
            let last = PLOT_SIZE - 1;
            let columns = within(to.z(), reach, low_z, low_z + last)
                .flat_map(|z| within(to.x(), reach, low_x, low_x + last).map(move |x| (x, z)));
            let places = columns.flat_map(|(x, z)| {
                within(to.y(), reach, 1, WORLD_HEIGHT - 1)
                    .filter_map(move |y| BlockPos::new(x as i32, y as i32, z as i32))
            });
            let distance = |place: BlockPos| {
                place.x().abs_diff(to.x()).pow(2)
                    + place.y().abs_diff(to.y()).pow(2)
                    + place.z().abs_diff(to.z()).pow(2)
            };
            places
                // Farther away in the corners, something else can be nearer.
                .filter(|&place| reach == WORLD_HEIGHT || distance(place) <= reach * reach)
                .filter(|&place| self.is_place(place))
                .min_by_key(|&place| {
                    let is_crowded = others.iter().any(|&other| is_close(place, other));
                    (is_crowded, distance(place))
                })
        })
    }

    /// Where an animal looks that stays here: this way if it can.
    pub fn turned(&self, place: BlockPos, facing: Facing) -> Facing {
        let mut ways = [facing].into_iter().chain(Facing::ALL);
        ways.find(|&way| self.can_face(place, way))
            .unwrap_or(facing)
    }

    /// Chooses a way for an animal, so that the herd stays together. `others` are the places of the
    /// other animals, and `players` those of players, who also are in the way. `None` if it finds no
    /// way now.
    pub fn walk(
        &self,
        from: BlockPos,
        others: &[BlockPos],
        players: &[BlockPos],
        random: &mut Random,
    ) -> Option<Walk> {
        /// How far from the middle of the others animals go, in blocks.
        const SPREAD: f32 = 7.0;
        let count = others.len().max(1) as f32;
        let middle = |axis: fn(BlockPos) -> u32| match others {
            [] => axis(from) as f32,
            _ => others.iter().map(|&other| axis(other) as f32).sum::<f32>() / count,
        };
        let mut near = |at: f32| at + random.between(-SPREAD, SPREAD);
        let goal = [near(middle(BlockPos::x)), near(middle(BlockPos::z))];
        let distance = |place: BlockPos| {
            (place.x() as f32 - goal[0]).abs() + (place.z() as f32 - goal[1]).abs()
        };

        let mut places = vec![from];
        while places.len() < MAX_WALK {
            let last = places[places.len() - 1];
            let ways = Facing::ALL
                .into_iter()
                .filter_map(|way| self.step(last, way));
            let is_taken = |place| {
                let mut taken = others.iter().chain(players);
                places.contains(&place) || taken.any(|&taken| taken == place)
            };
            let ways = ways.filter(|&place| !is_taken(place));
            // Not always the shortest way.
            let ways = ways.map(|place| (distance(place) + random.between(0.0, 1.5), place));
            let Some((left, next)) = ways.min_by(|(one, _), (other, _)| one.total_cmp(other))
            else {
                break;
            };
            if left > distance(last) + 1.5 {
                break;
            }
            places.push(next);
        }
        // It ends where the animal has room.
        while let [.., before, last] = places[..] {
            let facing = facing_from(before, last)?;
            let mut taken = others.iter().chain(players);
            let is_crowded = taken.any(|&taken| is_close(last, taken));
            if !is_crowded && self.can_face(last, facing) {
                return Some(Walk { places, facing });
            }
            places.pop();
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::catalog::ITEMS;

    const HERDS: &str = include_str!("../../../data/herds.toml");

    fn place(x: i32, y: i32, z: i32) -> BlockPos {
        BlockPos::new(x, y, z).unwrap()
    }

    /// Flat land up to a height of 10, with more solid blocks on it, and without some below.
    fn meadow<'a>(
        built: &'a HashSet<BlockPos>,
        dug: &'a HashSet<BlockPos>,
    ) -> Meadow<impl Fn(BlockPos) -> Space + 'a> {
        Meadow {
            plot: PlotPos::new(1, 1).unwrap(),
            space: |pos: BlockPos| {
                let is_solid = built.contains(&pos) || pos.y() < 10 && !dug.contains(&pos);
                if is_solid { Space::Solid } else { Space::Free }
            },
        }
    }

    fn check(meadow: &Meadow<impl Fn(BlockPos) -> Space>, walk: &Walk) {
        assert!(meadow.allows(walk, 0.0), "{walk:?}");
        assert_eq!(
            Walk::new(walk.places.clone(), walk.facing).as_ref(),
            Some(walk)
        );
        for &place in &walk.places {
            assert_eq!(place.plot(), meadow.plot);
        }
        // The body never enters a block, and nothing jumps.
        let mut last = walk.at(0.0).position;
        for part in 0..=(walk.length() * 50.0) as u32 {
            let [x, y, z] = walk.at(f64::from(part) / 50.0).position;
            for y in [y + 0.01, y + 1.0] {
                let [x, y, z] = [x, y, z].map(|at| at as i32);
                assert_eq!((meadow.space)(place(x, y, z)), Space::Free, "{walk:?}");
            }
            let away = (x - last[0]).abs() + (y - last[1]).abs() + (z - last[2]).abs();
            assert!(away < 0.12, "{away}");
            last = [x, y, z];
        }
        let end = walk.end();
        assert_eq!(last[1], f64::from(end.y()));
    }

    #[test]
    fn the_settings_are_checked() {
        let catalog = Catalog::parse(&ITEMS).unwrap();
        let settings = Settings::parse(HERDS, &catalog).unwrap();
        assert_eq!(settings.shear_steps(), 40);
        for (from, to) in [
            ("animals = 6", "animals = 0"),
            ("animals = 6", "animals = 33"),
            ("fiber = 4", "cheese = 4"),
            ("shear_seconds = 2.0", "shear_seconds = nan"),
            ("walk_speed = 1.1", "walk_speed = 0.0"),
            ("least = 4.0", "least = 15.0"),
            ("animals = 6", "animals = 6\nlegs = 4"),
        ] {
            assert!(HERDS.contains(from));
            assert!(
                Settings::parse(&HERDS.replace(from, to), &catalog).is_err(),
                "{to}"
            );
        }
    }

    #[test]
    fn animals_walk_over_steps_but_not_through_walls_or_up_two_blocks() {
        // A step of one block, a wall, a roof, a pit and a hole, around the middle.
        let block = |x, y, z| place(32 + x, y, 32 + z);
        let mut built = HashSet::new();
        let mut dug = HashSet::new();
        for at in 0..32 {
            built.extend((0..8).map(|x| block(x, 10, at)));
            built.extend([10, 11, 12].map(|y| block(at, y, 20)));
            built.extend((20..26).map(|x| block(x, 11, at)));
            dug.extend((12..15).map(|x| block(x, 9, at)));
        }
        dug.extend([7, 8, 9].map(|y| block(10, y, 10)));
        let meadow = meadow(&built, &dug);
        let mut random = Random::from_text("a walk");
        let mut heights = HashSet::new();
        let mut crossed = 0;
        let mut at = block(9, 10, 5);
        for _ in 0..3000 {
            let others = [block(9, 10, 16)];
            if let Some(walk) = meadow.walk(at, &others, &[], &mut random) {
                assert_eq!(walk.places[0], at);
                check(&meadow, &walk);
                assert!(!is_close(walk.end(), others[0]));
                at = walk.end();
                heights.insert(at.y());
                crossed += u32::from(at.z() > 52);
            }
        }
        assert_eq!(heights, HashSet::from([9, 10, 11]));
        assert_eq!(crossed, 0, "through the wall");
    }

    #[test]
    fn a_herd_stays_together_and_in_its_plot() {
        let (built, dug) = (HashSet::new(), HashSet::new());
        let meadow = meadow(&built, &dug);
        let mut random = Random::from_text("a herd");
        let mut herd: Vec<_> = (0..6).map(|n| place(40 + 3 * n, 10, 48)).collect();
        for turn in 0..6000 {
            let from = herd.remove(0);
            let walk = meadow.walk(from, &herd, &[], &mut random);
            if let Some(walk) = &walk {
                check(&meadow, walk);
            }
            herd.push(walk.map_or(from, |walk| walk.end()));
            if turn > 100 {
                let across = |axis: fn(BlockPos) -> u32| {
                    let all = || herd.iter().map(|&place| axis(place));
                    all().max().unwrap() - all().min().unwrap()
                };
                assert!(across(BlockPos::x).max(across(BlockPos::z)) < 26);
            }
        }
    }

    #[test]
    fn the_nearest_place_is_beside_or_on_top_of_what_is_built() {
        let none = HashSet::new();
        let at = place(40, 10, 40);
        assert_eq!(meadow(&none, &none).nearest(at, &[]), Some(at));

        let one = HashSet::from([at]);
        let near = meadow(&one, &none).nearest(at, &[]).unwrap();
        // On top is as near as beside.
        assert_eq!(
            near.y().abs_diff(10) + near.x().abs_diff(40) + near.z().abs_diff(40),
            1
        );

        // The whole plot is full, up to a height that differs.
        let all = (32..64).flat_map(|x| (32..64).map(move |z| (x, z)));
        let full: HashSet<_> = all
            .flat_map(|(x, z)| (10..20 + (x + z) % 3).map(move |y| place(x, y, z)))
            .collect();
        let near = meadow(&full, &none).nearest(at, &[]).unwrap();
        assert!((20..=22).contains(&near.y()), "{near:?}");
        assert_eq!(near.plot(), at.plot());
    }

    #[test]
    fn an_animal_stops_or_turns_where_something_is_built() {
        let none = HashSet::new();
        let places: Vec<_> = (0..4).map(|x| place(40 + x, 10, 40)).collect();
        let walk = Walk::new(places.clone(), Facing::East).unwrap();
        assert!(meadow(&none, &none).allows(&walk, 0.0));
        // On the way, at the end, and in front of the end.
        for ahead in 1..=4 {
            let built = HashSet::from([place(40 + ahead, 10, 40)]);
            assert!(!meadow(&built, &none).allows(&walk, 0.0), "{ahead}");
        }
        // Behind it, nothing matters any more.
        let built = HashSet::from([places[0]]);
        assert!(meadow(&built, &none).allows(&walk, 1.5));

        let open = meadow(&none, &none);
        assert_eq!(open.stopped(&walk, 1.5).places, places[..3]);
        assert_eq!(open.stopped(&walk, 1.5).at(1.5), walk.at(1.5));
        let standing = Walk::standing(places[0], Facing::East);
        assert_eq!(open.stopped(&walk, 0.0), standing);
        assert_eq!(open.stopped(&walk, 9.0), walk);

        // Where it turns at a wall, it does not look into that.
        let turning = [(40, 40), (41, 40), (41, 41), (41, 42)].map(|(x, z)| place(x, 10, z));
        let turning = Walk::new(turning.into(), Facing::South).unwrap();
        let built = HashSet::from([place(42, 10, 40)]);
        let at_wall = meadow(&built, &none);
        assert!(at_wall.allows(&turning, 0.0));
        let stopped = at_wall.stopped(&turning, 0.5);
        assert_eq!(stopped.end(), turning.places[1]);
        assert!(at_wall.can_face(stopped.end(), stopped.facing));
        assert_eq!(at_wall.stopped(&stopped, 0.7), stopped);
        // In a pit where it can look nowhere, it goes on.
        let pit = [(40, 10), (41, 9), (42, 10)].map(|(x, y)| place(x, y, 40));
        let through = Walk::new(pit.into(), Facing::East).unwrap();
        let sides = [(40, 40), (42, 40), (41, 39), (41, 41)].map(|(x, z)| place(x, 9, z));
        let built = HashSet::from(sides);
        let in_pit = meadow(&built, &none);
        assert_eq!(in_pit.stopped(&through, 0.5), through);

        let built = HashSet::from([place(41, 10, 40)]);
        let meadow = meadow(&built, &none);
        assert_ne!(meadow.turned(places[0], Facing::East), Facing::East);
        assert_eq!(meadow.turned(places[0], Facing::North), Facing::North);
    }

    #[test]
    fn a_look_meets_the_body_and_the_head() {
        let stand = |facing| Stand {
            position: [10.0, 5.0, 10.0],
            facing,
        };
        // From above, where the head is and where the tail is not.
        let down = [0.0, -1.0, 0.0];
        for facing in Facing::ALL {
            let [x, _, z] = facing.direction().map(f64::from);
            let from = |ahead: f64| [10.0 + x * ahead, 9.0, 10.0 + z * ahead];
            let stand = stand(facing);
            let (head, _) = stand.meets(from(1.0), down, 0.0).unwrap();
            assert!((head - 2.9).abs() < 1e-9, "{head}");
            assert_eq!(stand.meets(from(-1.0), down, 0.0), None);
            // The nearest place of the animal is the end of its back.
            let (_, nearest) = stand.meets(from(-1.0), down, 0.3).unwrap();
            let back = [10.0 - x * 0.75, 6.1, 10.0 - z * 0.75];
            assert!((0..3).all(|axis| (nearest[axis] - back[axis]).abs() < 1e-9));
            // Away from it.
            assert_eq!(stand.meets(from(0.0), [0.0, 1.0, 0.0], 0.0), None);
        }
        assert_eq!(Walk::new(Vec::new(), Facing::East), None);
        assert_eq!(
            Walk::new(vec![place(1, 1, 1), place(1, 3, 2)], Facing::East),
            None
        );
    }
}
