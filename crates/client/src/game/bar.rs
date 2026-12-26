//! The items that a player can place quickly, in places that number keys and the wheel choose.

use std::collections::BTreeSet;
use std::env::var_os;
use std::fs;
use std::path::{Path, PathBuf};

use game_core::catalog::{Catalog, Item};
use game_core::inventory::Inventory;
use game_core::random;

/// How many places there are, one for each number key.
pub const PLACES: usize = 10;

/// The player decides what is in each place. An item stays there when it runs out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bar {
    /// Item IDs, each at most once.
    places: [Option<String>; PLACES],
    /// Every item that the player had while using this bar. Only a new one gets a place by itself.
    known: BTreeSet<String>,
    chosen: usize,
}

/// Whether an item can be in the bar.
pub fn belongs(item: &Item) -> bool {
    item.block.is_some()
}

impl Bar {
    /// Follows what the player carries. New kinds of items get the first free places.
    pub fn update(&mut self, catalog: &Catalog, inventory: &Inventory) {
        for place in &mut self.places {
            place.take_if(|id| !catalog.item(id).is_some_and(belongs));
        }
        let mut new: Vec<_> = (catalog.items().iter())
            .filter(|item| belongs(item) && inventory.count(&item.id) > 0)
            .filter(|item| !self.known.contains(&item.id))
            .map(|item| &item.id)
            .collect();
        if inventory.is_endless() {
            // There are too many for the bar, and players build with what is made for that.
            let is_made =
                |id: &str| (catalog.recipes().iter()).any(|recipe| recipe.output.item == id);
            new.sort_by_key(|id| !is_made(id));
        }
        for id in new {
            self.known.insert(id.clone());
            if self.place_of(id).is_none()
                && let Some(place) = self.places.iter_mut().find(|place| place.is_none())
            {
                *place = Some(id.clone());
            }
        }
    }

    /// The items in all places.
    pub fn places(&self) -> impl Iterator<Item = Option<&str>> {
        self.places.iter().map(Option::as_deref)
    }

    /// Which place is chosen.
    pub fn chosen(&self) -> usize {
        self.chosen
    }

    /// The chosen item, unless its place is empty.
    pub fn item(&self) -> Option<&str> {
        self.places[self.chosen].as_deref()
    }

    /// Where an item is.
    pub fn place_of(&self, item: &str) -> Option<usize> {
        self.places().position(|id| id == Some(item))
    }

    /// Chooses a place. Returns whether that is another one.
    pub fn choose(&mut self, place: usize) -> bool {
        let before = std::mem::replace(&mut self.chosen, place.min(PLACES - 1));
        self.chosen != before
    }

    /// Goes on by some places, and from the last to the first. Returns whether that is another
    /// place.
    pub fn go_on(&mut self, places: i32) -> bool {
        let place = (self.chosen as i32 + places).rem_euclid(PLACES as i32);
        self.choose(place as usize)
    }

    /// Puts an item in a place. If it is in another one, the two are swapped.
    pub fn put(&mut self, place: usize, item: String) {
        match self.place_of(&item) {
            Some(other) => self.swap(place, other),
            None => self.places[place] = Some(item),
        }
    }

    pub fn swap(&mut self, place: usize, other: usize) {
        self.places.swap(place, other);
    }

    pub fn empty(&mut self, place: usize) {
        self.places[place] = None;
    }

    /// One line for each place, and then one for each known item.
    fn text(&self) -> String {
        let places = self.places().map(Option::unwrap_or_default);
        let lines = places.chain(self.known.iter().map(String::as_str));
        lines.map(|line| format!("{line}\n")).collect()
    }

    /// Reads [`text`](Self::text), or returns `None` if it is something else.
    fn parse(text: &str) -> Option<Self> {
        let mut bar = Self::default();
        let mut lines = text.strip_suffix('\n')?.split('\n');
        for place in 0..PLACES {
            let id = lines.next()?;
            if !id.is_empty() {
                if bar.place_of(id).is_some() {
                    return None;
                }
                bar.places[place] = Some(id.to_owned());
            }
        }
        bar.known = lines.map(str::to_owned).collect();
        Some(bar)
    }
}

/// Keeps a bar in a file of the client, because it is only a convenience for this player.
pub struct BarFile {
    /// `None` if nothing is kept.
    path: Option<PathBuf>,
    /// What is in the file, as far as is known.
    saved: Bar,
}

impl BarFile {
    /// Reads the file. Without one, or if it is broken, the bar is new.
    pub fn open(path: Option<PathBuf>) -> (Self, Bar) {
        let text = path.as_ref().and_then(|path| fs::read_to_string(path).ok());
        let bar = text.and_then(|text| Bar::parse(&text)).unwrap_or_default();
        let saved = bar.clone();
        (Self { path, saved }, bar)
    }

    /// Writes the bar if something was put in other places.
    pub fn follow(&mut self, bar: &Bar) {
        let is_same = bar.places == self.saved.places && bar.known == self.saved.known;
        if is_same {
            return;
        }
        // Also if it fails, so that it is not tried again and again.
        self.saved = bar.clone();
        if let Some(path) = &self.path
            && let Err(error) = write(path, bar.text())
        {
            eprintln!("cannot remember the bar: {error}");
        }
    }
}

/// Replaces the file at once, so that it is never half written.
pub fn write(path: &Path, content: impl AsRef<[u8]>) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let new = path.with_extension("new");
    fs::write(&new, content)?;
    fs::rename(new, path)
}

/// Where the client keeps its files. `None` if the system does not say where programs keep their
/// data.
pub fn folder() -> Option<PathBuf> {
    let home = || var_os("HOME").map(PathBuf::from);
    let folder = if cfg!(target_os = "macos") {
        home()?.join("Library/Application Support")
    } else if cfg!(windows) {
        var_os("APPDATA")?.into()
    } else {
        let folder = var_os("XDG_DATA_HOME").map(PathBuf::from);
        folder.or_else(|| Some(home()?.join(".local/share")))?
    };
    Some(folder.join("game-client"))
}

/// The file in a folder for a player in a world, which can be any text that names it.
pub fn path(folder_name: &str, world: &str, player: &str) -> Option<PathBuf> {
    let name = random::hash(&format!("{world}\n{player}"));
    Some(folder()?.join(folder_name).join(format!("{name:016x}.txt")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Blocks `b0` to `b11`, of which the last can be made, and a tool.
    fn catalog() -> Catalog {
        let item = |id: &str, more: &str| {
            (
                id.to_owned(),
                format!("name = \"{id}\"\ncategory = \"\"\n{more}"),
            )
        };
        let mut items = vec![item("tool", "raw = true")];
        items.extend((0..12).map(|n| item(&format!("b{n}"), "block.solid = true\n")));
        items[12].1 += "[[recipe]]\ncount = 1\ninputs = { tool = 1 }";
        Catalog::parse(&items).unwrap()
    }

    fn update(bar: &mut Bar, items: &[&str]) {
        let items = items.iter().map(|id| (id.to_string(), 2));
        bar.update(&catalog(), &Inventory::with_items(100, items).unwrap());
    }

    /// The items in the places, with `-` for an empty one, up to the last that is not.
    fn shown(bar: &Bar) -> String {
        let places: Vec<_> = bar.places().map(|id| id.unwrap_or("-")).collect();
        places.join(" ").trim_end_matches([' ', '-']).to_owned()
    }

    #[test]
    fn new_items_get_a_free_place_and_everything_else_stays() {
        let mut bar = Bar::default();
        update(&mut bar, &["b1", "tool", "b3"]);
        assert_eq!(shown(&bar), "b1 b3");
        assert_eq!(bar.item(), Some("b1"));

        // What ran out keeps its place.
        update(&mut bar, &["b3"]);
        update(&mut bar, &["b0", "b3"]);
        assert_eq!(shown(&bar), "b1 b3 b0");

        // What the player took out does not come back, also not after it ran out.
        bar.empty(1);
        update(&mut bar, &["b3"]);
        update(&mut bar, &[]);
        update(&mut bar, &["b3"]);
        assert_eq!(shown(&bar), "b1 - b0");
        update(&mut bar, &["b2", "b3"]);
        assert_eq!(shown(&bar), "b1 b2 b0");

        let all: Vec<_> = (0..12).map(|n| format!("b{n}")).collect();
        update(
            &mut bar,
            &all.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        assert_eq!(shown(&bar), "b1 b2 b0 b4 b5 b6 b7 b8 b9 b10");
        // There was no place for it at the time, and the player can still put it there.
        bar.empty(4);
        update(&mut bar, &["b11"]);
        assert_eq!(shown(&bar), "b1 b2 b0 b4 - b6 b7 b8 b9 b10");
    }

    #[test]
    fn with_everything_the_bar_starts_with_what_can_be_made() {
        let mut bar = Bar::default();
        bar.update(&catalog(), &Inventory::endless(&catalog()));
        assert_eq!(shown(&bar), "b11 b0 b1 b2 b3 b4 b5 b6 b7 b8");
    }

    #[test]
    fn an_item_is_put_swapped_and_taken_out() {
        let mut bar = Bar::default();
        update(&mut bar, &["b1", "b2", "b3"]);
        bar.put(1, "b5".to_owned());
        assert_eq!(shown(&bar), "b1 b5 b3");
        // It is only in one place, and what was there is not lost.
        bar.put(0, "b3".to_owned());
        assert_eq!(shown(&bar), "b3 b5 b1");
        bar.put(9, "b3".to_owned());
        assert_eq!(shown(&bar), "- b5 b1 - - - - - - b3");
        bar.swap(1, 2);
        bar.put(2, "b5".to_owned());
        assert_eq!(shown(&bar), "- b1 b5 - - - - - - b3");
    }

    #[test]
    fn keys_and_the_wheel_choose_one_of_ten_places() {
        let mut bar = Bar::default();
        update(&mut bar, &["b1", "b2"]);
        assert!(bar.go_on(-1));
        assert_eq!((bar.chosen(), bar.item()), (9, None));
        // The same place again.
        assert!(!bar.go_on(0) && !bar.choose(9) && !bar.go_on(20));
        assert!(bar.go_on(2));
        assert_eq!(bar.item(), Some("b2"));
    }

    #[test]
    fn the_bar_is_the_same_after_opening_it_again() {
        let folder = tempfile::TempDir::new().unwrap();
        let path = folder.path().join("new folder/bar.txt");
        let open = || BarFile::open(Some(path.clone()));
        let (mut file, mut bar) = open();
        assert_eq!(bar, Bar::default());
        update(&mut bar, &["b1", "b2", "b3"]);
        bar.swap(0, 7);
        bar.empty(1);
        file.follow(&bar);

        let (_, mut again) = open();
        assert_eq!(again, bar);
        // It also knows what was taken out.
        update(&mut again, &["b1", "b2", "b3"]);
        assert_eq!(again, bar);

        let text = fs::read_to_string(&path).unwrap();
        let twice = text.replacen("\n\n", "\nb3\n", 1);
        for broken in ["", "b1\n", &text[..8], &twice, "\u{0}\u{1}"] {
            fs::write(&path, broken).unwrap();
            assert_eq!(open().1, Bar::default(), "{broken:?}");
        }
        // Items that are gone or cannot be placed leave free places.
        fs::write(
            &path,
            text.replacen("\n\n", "\ntool\n", 1)
                .replacen("\n\n", "\ngone\n", 1),
        )
        .unwrap();
        let (_, mut bar) = open();
        assert_ne!(bar, Bar::default());
        update(&mut bar, &["b4"]);
        assert!(
            bar.places()
                .all(|id| id != Some("tool") && id != Some("gone"))
        );
        assert_eq!(bar.item(), Some("b4"));
    }

    #[test]
    fn each_player_and_world_has_a_file() {
        let paths =
            [("a", "b"), ("a", "c"), ("b", "b")].map(|(world, name)| path("bars", world, name));
        assert!(paths[0] != paths[1] && paths[0] != paths[2] && paths[1] != paths[2]);
        assert_eq!(paths[0], path("bars", "a", "b"));
        assert_ne!(paths[0], path("maps", "a", "b"));
    }
}
