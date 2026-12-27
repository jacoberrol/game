//! The land that the player has explored, how it looked, and the file that remembers it for the next game.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use game_core::position::PlotPos;
use game_core::{PLOT_SIZE, WORLD_SIZE};
use glam::{IVec2, Vec2};

use crate::game::bar;

/// Land is explored in squares of so many blocks.
pub const CELL: i32 = 4;
/// How many of them are along each side of the world.
pub const ACROSS: i32 = WORLD_SIZE as i32 / CELL;
/// How many of them are along each side of a plot.
pub const IN_PLOT: i32 = PLOT_SIZE as i32 / CELL;
const BYTES: usize = (ACROSS * ACROSS) as usize / 8;
/// What the file starts with. Another one is needed if the rest ever means something else.
const START: &[u8] = b"explored land 2\n";
/// Such a file has only what is explored, and nothing about how it looks.
const OLD_START: &[u8] = b"explored land 1\n";
/// A crash loses no more than this.
const SAVE_EVERY: Duration = Duration::from_secs(30);
/// More deposits are not saved, and a longer file is not read. All of the world needs 0.8 MB.
const MOST_DEPOSITS: usize = 1000;
const LONGEST_FILE: u64 = 2 << 20;

/// The color of a cell from above.
pub type Look = [u8; 3];
/// What stands for the look of a cell that has not been seen since looks are kept.
const UNSEEN: Look = [0; 3];

/// The items of deposits, and where the middle of each is.
pub type Deposits = Vec<(String, Vec2)>;

pub struct Explored {
    /// What is known about the world. Only this is saved.
    land: Known,
    /// Where the player last explored.
    last: Option<IVec2>,
    /// `None` if nothing is kept.
    path: Option<PathBuf>,
    /// Since when there is something new to save.
    changed: Option<Instant>,
}

#[derive(PartialEq)]
struct Known {
    /// One bit for each cell, row by row from the northwest.
    cells: Vec<u8>,
    /// For each cell in the same order. Only explored ones have a look.
    looks: Vec<Look>,
    /// By plot.
    deposits: BTreeMap<[i32; 2], Deposits>,
    /// The plots of the herds found so far.
    herds: BTreeSet<PlotPos>,
    /// Where new players start, once it is known.
    start: Option<Vec2>,
    /// The identity of the world. `None` in a file from before worlds had one.
    world: Option<u64>,
}

impl Known {
    fn nothing() -> Self {
        Self {
            cells: vec![0; BYTES],
            looks: vec![UNSEEN; BYTES * 8],
            deposits: BTreeMap::new(),
            herds: BTreeSet::new(),
            start: None,
            world: None,
        }
    }

    fn has(&self, index: usize) -> bool {
        self.cells[index / 8] & (1 << (index % 8)) != 0
    }

    /// The content of a file: what is explored, the look of each explored cell, and a line of text for
    /// everything else.
    fn write(&self) -> Vec<u8> {
        let mut bytes = [START, &self.cells].concat();
        let explored = (0..self.looks.len()).filter(|index| self.has(*index));
        bytes.extend(explored.flat_map(|index| self.looks[index]));
        let mut text = String::new();
        if let Some(world) = self.world {
            let _ = writeln!(text, "world {world}");
        }
        for plot in &self.herds {
            let _ = writeln!(text, "herd {} {}", plot.x(), plot.z());
        }
        if let Some(at) = self.start {
            let _ = writeln!(text, "start {} {}", at.x, at.y);
        }
        for (id, at) in self.deposits.values().flatten().take(MOST_DEPOSITS) {
            let _ = writeln!(text, "deposit {id} {} {}", at.x, at.y);
        }
        bytes.extend(text.into_bytes());
        bytes
    }

    /// `None` if the content is broken.
    fn read(bytes: &[u8]) -> Option<Self> {
        let mut known = Self::nothing();
        if let Some(cells) = bytes.strip_prefix(OLD_START) {
            known.cells = cells.to_vec();
            return (cells.len() == BYTES).then_some(known);
        }
        let (cells, mut rest) = bytes.strip_prefix(START)?.split_at_checked(BYTES)?;
        known.cells = cells.to_vec();
        for index in 0..known.looks.len() {
            if known.has(index) {
                (known.looks[index], rest) =
                    rest.split_first_chunk().map(|(look, rest)| (*look, rest))?;
            }
        }
        let text = str::from_utf8(rest).ok()?;
        if !text.is_empty() && !text.ends_with('\n') {
            return None;
        }
        for line in text.lines() {
            let mut words = line.split(' ');
            let id = match words.next()? {
                "world" => {
                    known.world = Some(words.next()?.parse().ok()?);
                    if words.next().is_some() {
                        return None;
                    }
                    continue;
                }
                "herd" => {
                    let mut number = || words.next()?.parse().ok();
                    known.herds.insert(PlotPos::new(number()?, number()?)?);
                    if words.next().is_some() {
                        return None;
                    }
                    continue;
                }
                "start" => None,
                "deposit" => Some(words.next()?.to_owned()),
                _ => return None,
            };
            let mut number = || words.next()?.parse().ok();
            let at = Vec2::new(number()?, number()?);
            let is_inside = |at: f32| (0.0..WORLD_SIZE as f32).contains(&at);
            if !(is_inside(at.x) && is_inside(at.y)) || words.next().is_some() {
                return None;
            }
            if let Some(id) = id {
                let plot = (at / PLOT_SIZE as f32).as_ivec2().to_array();
                known.deposits.entry(plot).or_default().push((id, at));
            } else {
                known.start = Some(at);
            }
        }
        Some(known)
    }
}

fn middle_of(plot: PlotPos) -> Vec2 {
    (Vec2::new(plot.x() as f32, plot.z() as f32) + 0.5) * PLOT_SIZE as f32
}

fn read_file(path: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(LONGEST_FILE)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

impl Explored {
    /// Reads the file. Without one, or if it is broken, nothing is explored.
    pub fn open(path: Option<PathBuf>) -> Self {
        let bytes = path.as_ref().and_then(|path| read_file(path).ok());
        Self {
            land: (bytes.and_then(|bytes| Known::read(&bytes))).unwrap_or_else(Known::nothing),
            last: None,
            path,
            changed: None,
        }
    }

    fn index(cell: IVec2) -> Option<usize> {
        let is_inside = cell.min_element() >= 0 && cell.max_element() < ACROSS;
        is_inside.then_some((cell.y * ACROSS + cell.x) as usize)
    }

    /// Whether this cell is explored. Nothing outside the world is.
    pub fn has(&self, cell: IVec2) -> bool {
        Self::index(cell).is_some_and(|index| self.land.has(index))
    }

    /// Whether the place of a block is explored.
    pub fn has_place(&self, place: IVec2) -> bool {
        self.has(place.div_euclid(IVec2::splat(CELL)))
    }

    /// How a cell looked when the player last saw it.
    pub fn look(&self, cell: IVec2) -> Option<Look> {
        let look = self.land.looks[Self::index(cell)?];
        (look != UNSEEN).then_some(look)
    }

    /// The deposits found so far.
    pub fn deposits(&self) -> impl Iterator<Item = &(String, Vec2)> {
        self.land.deposits.values().flatten()
    }

    /// The middle of the plot of each herd found so far.
    pub fn herds(&self) -> impl Iterator<Item = Vec2> {
        self.land.herds.iter().copied().map(middle_of)
    }

    /// Remembers the herds whose middle is explored. The others can be found later.
    pub fn meet(&mut self, herds: impl IntoIterator<Item = PlotPos>) {
        for plot in herds {
            if self.has_place(middle_of(plot).as_ivec2()) && self.land.herds.insert(plot) {
                self.changed.get_or_insert_with(Instant::now);
            }
        }
    }

    /// Where new players start, once the player has been in the world.
    pub fn start(&self) -> Option<Vec2> {
        self.land.start
    }

    /// The player enters the world with this identity, where new players start here. Returns whether
    /// everything is forgotten, because it was about another world.
    pub fn enter(&mut self, world: u64, start: Vec2) -> bool {
        let known = &self.land;
        let is_other = match known.world {
            Some(known) => known != world,
            None => known.start.is_some_and(|known| known != start),
        };
        if is_other {
            self.land = Known::nothing();
            self.last = None;
        }
        if (self.land.world, self.land.start) != (Some(world), Some(start)) {
            (self.land.world, self.land.start) = (Some(world), Some(start));
            self.changed.get_or_insert_with(Instant::now);
        }
        is_other
    }

    /// Remembers how the explored cells of a plot look, row by row, and its deposits in explored land.
    pub fn see(&mut self, plot: IVec2, looks: &[Option<Look>], deposits: &[(String, Vec2)]) {
        let mut is_new = false;
        for (at, look) in (0..).zip(looks) {
            let cell = plot * IN_PLOT + IVec2::new(at % IN_PLOT, at / IN_PLOT);
            if let (Some(index), Some(look)) = (Self::index(cell), look)
                && self.land.has(index)
            {
                // Black stands for no look.
                let look = if *look == UNSEEN { [1; 3] } else { *look };
                is_new |= self.land.looks[index] != look;
                self.land.looks[index] = look;
            }
        }
        let found = deposits
            .iter()
            .filter(|(_, at)| self.has_place(at.floor().as_ivec2()));
        let found: Vec<_> = found.cloned().collect();
        let old = self.land.deposits.get(&plot.to_array());
        if old.map_or(&[][..], |old| old) != found {
            is_new = true;
            if found.is_empty() {
                self.land.deposits.remove(&plot.to_array());
            } else {
                self.land.deposits.insert(plot.to_array(), found);
            }
        }
        if is_new {
            self.changed.get_or_insert_with(Instant::now);
        }
    }

    /// Explores all cells whose middle is this near, and saves now and then.
    pub fn explore(&mut self, here: Vec2, distance: f32, now: Instant) {
        let size = CELL as f32;
        let cell = (here / size).floor().as_ivec2();
        if self.last != Some(cell) {
            self.last = Some(cell);
            let reach = (distance / size).ceil() as i32;
            let away = move || -reach..=reach;
            for away in away().flat_map(|y| away().map(move |x| IVec2::new(x, y))) {
                let middle = ((cell + away).as_vec2() + 0.5) * size;
                if middle.distance_squared(here) <= distance * distance
                    && let Some(index) = Self::index(cell + away)
                    && !self.land.has(index)
                {
                    self.land.cells[index / 8] |= 1 << (index % 8);
                    self.changed.get_or_insert(now);
                }
            }
        }
        if (self.changed).is_some_and(|since| now.duration_since(since) >= SAVE_EVERY) {
            self.save();
        }
    }

    /// Writes the file if something is new.
    pub fn save(&mut self) {
        // Also if it fails, so that it is not tried again in every frame.
        if self.changed.take().is_some()
            && let Some(path) = &self.path
            && let Err(error) = bar::write(path, self.land.write())
        {
            eprintln!("cannot remember the explored land: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_cells() -> impl Iterator<Item = IVec2> {
        (0..ACROSS * ACROSS).map(|index| IVec2::new(index % ACROSS, index / ACROSS))
    }

    #[test]
    fn land_near_the_player_is_explored_and_stays_so() {
        let mut explored = Explored::open(None);
        let now = Instant::now();
        let places = [
            Vec2::new(1000.5, 900.5),
            Vec2::new(1060.5, 900.5),
            // In a corner of the world.
            Vec2::new(1.0, 2.0),
        ];
        for count in 1..=places.len() {
            explored.explore(places[count - 1], 100.0, now);
            for cell in all_cells() {
                let middle = (cell.as_vec2() + 0.5) * CELL as f32;
                let is_near = |place: &Vec2| place.distance(middle) <= 100.0;
                assert_eq!(
                    explored.has(cell),
                    places[..count].iter().any(is_near),
                    "{cell}"
                );
            }
        }
        for outside in [(-1, 0), (0, -1), (ACROSS, 0), (0, ACROSS)] {
            assert!(!explored.has(outside.into()));
        }
    }

    #[test]
    fn explored_land_is_remembered_unless_the_file_is_broken() {
        let folder = tempfile::TempDir::new().unwrap();
        let path = folder.path().join("maps/map.txt");
        let open = || Explored::open(Some(path.clone()));
        let here = Vec2::new(500.0, 700.0);
        let start = Instant::now();
        let mut explored = open();
        explored.explore(here, 100.0, start);
        assert!(!path.exists(), "not in every frame");
        explored.explore(here, 100.0, start + SAVE_EVERY);
        assert!(open().land == explored.land);
        // The rest when the game ends.
        explored.explore(here + 50.0, 100.0, start + SAVE_EVERY);
        assert!(open().land != explored.land);
        explored.save();
        assert!(open().land == explored.land);
        assert!(open().has_place(IVec2::new(500, 700)));

        explored.see(IVec2::new(15, 21), &[Some([9, 8, 7]); 64], &[]);
        explored.save();
        let bytes = std::fs::read(&path).unwrap();
        let longer = [&bytes[..], b"1"].concat();
        for broken in [&b""[..], &bytes[1..], &bytes[..bytes.len() - 1], &longer] {
            std::fs::write(&path, broken).unwrap();
            assert!(open().land == Known::nothing());
        }
    }

    #[test]
    fn looks_deposits_and_the_start_are_remembered_for_explored_land() {
        let folder = tempfile::TempDir::new().unwrap();
        let path = folder.path().join("map.txt");
        let here = Vec2::new(500.5, 700.5);
        let plot = IVec2::new(15, 21);
        let mut explored = Explored::open(Some(path.clone()));
        assert!(!explored.enter(7, here));
        explored.explore(here, 100.0, Instant::now());
        // Black is a color too. The second cell was not seen, and the other plot is not explored.
        let mut looks = vec![Some([0, 0, 0]), None];
        looks.resize(64, Some([90, 120, 40]));
        let deposit = ("coal_deposit".to_owned(), Vec2::new(500.0, 690.5));
        explored.see(plot, &looks, std::slice::from_ref(&deposit));
        let hidden = ("ore_deposit".to_owned(), Vec2::new(1610.0, 1610.0));
        explored.see(IVec2::splat(50), &looks, &[hidden]);
        // Only one of these is in explored land.
        let herds = [(14, 20), (50, 50)].map(|(x, z)| PlotPos::new(x, z).unwrap());
        explored.meet(herds);
        explored.save();

        let mut known = Explored::open(Some(path.clone()));
        assert!(known.land == explored.land);
        let corner = plot * IN_PLOT;
        assert_eq!(known.look(corner), Some([1; 3]));
        assert_eq!(known.look(corner + IVec2::X), None);
        assert_eq!(known.look(corner + 1), Some([90, 120, 40]));
        assert_eq!(known.look(IVec2::splat(50 * IN_PLOT + 1)), None);
        assert_eq!(known.start(), Some(here));
        assert!(known.deposits().eq([&deposit]));
        assert!(known.herds().eq([Vec2::new(464.0, 656.0)]));

        // The deposit is gone, and what was not seen this time keeps its look.
        known.see(plot, &[None; 64], &[]);
        assert_eq!(known.deposits().count(), 0);
        assert_eq!(known.look(corner + 1), Some([90, 120, 40]));

        let bytes = std::fs::read(&path).unwrap();
        for more in [
            "deposit coal 5 2048\n",
            "deposit coal NaN 5\n",
            "start 5\n",
            "world -1\n",
            "world 1 1\n",
            "herd 64 1\n",
            "herd 1\n",
            "herd 1 1 1\n",
            "x 1 1\n",
            "\n",
        ] {
            std::fs::write(&path, [&bytes, more.as_bytes()].concat()).unwrap();
            let broken = Explored::open(Some(path.clone()));
            assert!(broken.land == Known::nothing(), "{more}");
        }
    }

    #[test]
    fn another_world_at_the_same_address_starts_with_nothing_explored() {
        let folder = tempfile::TempDir::new().unwrap();
        let path = folder.path().join("map.txt");
        let here = Vec2::new(500.5, 700.5);
        let open = || Explored::open(Some(path.clone()));
        let mut explored = open();
        explored.enter(7, here);
        explored.explore(here, 100.0, Instant::now());
        explored.save();
        // The same world, also if the server is another one.
        let mut explored = open();
        assert!(!explored.enter(7, here));
        assert!(explored.has_place(here.as_ivec2()));

        assert!(explored.enter(8, here));
        assert!(!explored.has_place(here.as_ivec2()));
        // What is near is explored again, although the player did not move.
        explored.explore(here, 100.0, Instant::now());
        assert!(explored.has_place(here.as_ivec2()));
        explored.save();
        assert_eq!(open().land.world, Some(8));

        // A file from before worlds had an identity is about this one, unless its start differs.
        for (start, is_other) in [(None, false), (Some(here), false), (Some(here + 1.0), true)] {
            let mut explored = open();
            (explored.land.world, explored.land.start) = (None, start);
            assert_eq!(explored.enter(9, here), is_other);
            assert_eq!(explored.has_place(here.as_ivec2()), !is_other);
            assert_eq!(explored.start(), Some(here));
        }
    }

    #[test]
    fn a_file_from_before_looks_were_kept_still_says_what_is_explored() {
        let folder = tempfile::TempDir::new().unwrap();
        let path = folder.path().join("map.txt");
        let mut cells = vec![0; BYTES];
        cells[1] = 0b100;
        std::fs::write(&path, [OLD_START, &cells].concat()).unwrap();
        let mut explored = Explored::open(Some(path.clone()));
        let only = IVec2::new(10, 0);
        assert!(all_cells().all(|cell| explored.has(cell) == (cell == only)));
        assert_eq!(explored.look(only), None);
        explored.see(IVec2::new(1, 0), &[Some([5; 3]); 64], &[]);
        explored.save();
        let explored = Explored::open(Some(path));
        assert!(all_cells().all(|cell| explored.has(cell) == (cell == only)));
        assert_eq!(explored.look(only), Some([5; 3]));
    }
}
