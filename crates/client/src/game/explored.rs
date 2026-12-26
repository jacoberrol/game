//! The land that the player has explored, and the file that remembers it for the next game.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use game_core::WORLD_SIZE;
use glam::{IVec2, Vec2};

use crate::game::bar;

/// Land is explored in squares of so many blocks.
pub const CELL: i32 = 4;
/// How many of them are along each side of the world.
const ACROSS: i32 = WORLD_SIZE as i32 / CELL;
const BYTES: usize = (ACROSS * ACROSS) as usize / 8;
/// What the file starts with. Another one is needed if the rest ever means something else.
const START: &[u8] = b"explored land 1\n";
/// A crash loses no more than this.
const SAVE_EVERY: Duration = Duration::from_secs(30);

pub struct Explored {
    /// One bit for each cell, row by row from the northwest.
    cells: Vec<u8>,
    /// Where the player last explored.
    last: Option<IVec2>,
    /// `None` if nothing is kept.
    path: Option<PathBuf>,
    /// Since when there is something new to save.
    changed: Option<Instant>,
}

impl Explored {
    /// Reads the file. Without one, or if it is broken, nothing is explored.
    pub fn open(path: Option<PathBuf>) -> Self {
        let bytes = path.as_ref().and_then(|path| std::fs::read(path).ok());
        let cells = bytes.and_then(|bytes| Some(bytes.strip_prefix(START)?.to_vec()));
        Self {
            cells: (cells.filter(|cells| cells.len() == BYTES)).unwrap_or_else(|| vec![0; BYTES]),
            last: None,
            path,
            changed: None,
        }
    }

    fn index(cell: IVec2) -> Option<(usize, u8)> {
        let is_inside = cell.min_element() >= 0 && cell.max_element() < ACROSS;
        let index = (cell.y * ACROSS + cell.x) as usize;
        is_inside.then(|| (index / 8, 1 << (index % 8)))
    }

    /// Whether this cell is explored. Nothing outside the world is.
    pub fn has(&self, cell: IVec2) -> bool {
        Self::index(cell).is_some_and(|(byte, bit)| self.cells[byte] & bit != 0)
    }

    /// Whether the place of a block is explored.
    pub fn has_place(&self, place: IVec2) -> bool {
        self.has(place.div_euclid(IVec2::splat(CELL)))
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
                    && let Some((byte, bit)) = Self::index(cell + away)
                    && self.cells[byte] & bit == 0
                {
                    self.cells[byte] |= bit;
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
            && let Err(error) = bar::write(path, [START, &self.cells].concat())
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
        assert!(open().cells == explored.cells);
        // The rest when the game ends.
        explored.explore(here + 50.0, 100.0, start + SAVE_EVERY);
        assert!(open().cells != explored.cells);
        explored.save();
        assert!(open().cells == explored.cells);
        assert!(open().has_place(IVec2::new(500, 700)));

        let bytes = std::fs::read(&path).unwrap();
        let longer = [&bytes[..], b"1"].concat();
        for broken in [&b""[..], &bytes[1..], &bytes[..bytes.len() - 1], &longer] {
            std::fs::write(&path, broken).unwrap();
            assert!(all_cells().all(|cell| !open().has(cell)));
        }
    }
}
