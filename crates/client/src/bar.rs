//! The items that a player can choose from, in places that number keys and the wheel choose.

use game_core::catalog::{Catalog, Item};
use game_core::inventory::Inventory;

/// How many places are shown at once, one for each number key.
pub const PLACES: usize = 9;

/// Items keep their place while the player has any, so that the keys for them stay the same.
#[derive(Default)]
pub struct Bar {
    /// Item IDs.
    items: Vec<Option<String>>,
    chosen: usize,
}

/// Whether the bar has a place for an item.
fn belongs(item: &Item) -> bool {
    item.block.is_some()
}

impl Bar {
    /// Follows what the player carries. New items get the first free places.
    pub fn update(&mut self, catalog: &Catalog, inventory: &Inventory) {
        let has = |id: &str| inventory.count(id) > 0;
        for place in &mut self.items {
            place.take_if(|id| !has(id));
        }
        for item in catalog.items() {
            let is_there = self.items.iter().flatten().any(|id| *id == item.id);
            if is_there || !belongs(item) || !has(&item.id) {
                continue;
            }
            let id = Some(item.id.clone());
            match self.items.iter_mut().find(|place| place.is_none()) {
                Some(place) => *place = id,
                None => self.items.push(id),
            }
        }
    }

    /// The chosen item, unless its place is empty.
    pub fn item(&self) -> Option<&str> {
        self.items.get(self.chosen)?.as_deref()
    }

    /// The items in the places that are shown, and which of them is chosen.
    pub fn shown(&self) -> ([Option<&str>; PLACES], usize) {
        let first = self.first();
        let item = |place: usize| self.items.get(first + place)?.as_deref();
        (std::array::from_fn(item), self.chosen - first)
    }

    /// Chooses one of the places that are shown. Returns whether that is another one.
    pub fn choose(&mut self, place: usize) -> bool {
        let before = self.chosen;
        self.chosen = self.first() + place.min(PLACES - 1);
        self.chosen != before
    }

    /// Goes on by some places, and from the last to the first. With many items, this also
    /// changes which are shown. Returns whether that is another place.
    pub fn go_on(&mut self, places: i32) -> bool {
        let before = self.chosen;
        let used = self.items.iter().rposition(Option::is_some);
        let count = (used.map_or(1, |last| last + 1)).next_multiple_of(PLACES);
        self.chosen = (self.chosen as i32 + places).rem_euclid(count as i32) as usize;
        self.chosen != before
    }

    fn first(&self) -> usize {
        self.chosen / PLACES * PLACES
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Blocks `b0` to `b11`, and a tool.
    fn catalog() -> Catalog {
        let item = |id: &str| {
            format!("[[item]]\nid = \"{id}\"\nname = \"{id}\"\ncategory = \"\"\ntexture = \"\"\n")
        };
        let blocks = (0..12).map(|n| item(&format!("b{n}")) + "block.solid = true\n");
        Catalog::parse(&(item("tool") + &blocks.collect::<String>()), "recipe = []").unwrap()
    }

    fn update(bar: &mut Bar, items: &[&str]) {
        let items = items.iter().map(|id| (id.to_string(), 2));
        bar.update(&catalog(), &Inventory::with_items(100, items).unwrap());
    }

    #[test]
    fn items_that_can_be_placed_keep_their_places() {
        let mut bar = Bar::default();
        assert_eq!(bar.item(), None);
        update(&mut bar, &["b1", "tool", "b3"]);
        assert_eq!(bar.shown().0[..3], [Some("b1"), Some("b3"), None]);

        update(&mut bar, &["b3"]);
        assert_eq!(bar.shown().0[..3], [None, Some("b3"), None]);
        assert_eq!(bar.item(), None);

        update(&mut bar, &["b0", "b2", "b3"]);
        assert_eq!(bar.shown().0[..3], [Some("b0"), Some("b3"), Some("b2")]);
        assert_eq!(bar.item(), Some("b0"));
    }

    #[test]
    fn keys_and_the_wheel_choose() {
        let mut bar = Bar::default();
        assert!(bar.go_on(-1));
        assert_eq!(bar.shown().1, 8);
        // The same place again.
        assert!(!bar.go_on(0));
        assert!(!bar.choose(8));

        let ids: Vec<_> = (0..12).map(|n| format!("b{n}")).collect();
        update(
            &mut bar,
            &ids.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        bar.go_on(1);
        assert_eq!(bar.item(), Some("b9"));
        assert_eq!(
            bar.shown().0[..4],
            [Some("b9"), Some("b10"), Some("b11"), None]
        );
        assert!(bar.choose(2));
        assert_eq!(bar.item(), Some("b11"));
        bar.go_on(7);
        assert_eq!(bar.item(), Some("b0"));
        bar.go_on(-1);
        assert_eq!((bar.shown().1, bar.item()), (8, None));
    }
}
