//! The page with everything that the player carries, and the bar below it, which the player fills
//! from there.

use egui::{
    Align2, Color32, CursorIcon, Id, LayerId, Order, Painter, Pos2, Rect, Sense, Ui, Vec2, pos2,
    vec2,
};
use game_core::catalog::Catalog;
use game_core::inventory::Inventory;

use crate::bar::{self, Bar};
use crate::hud::{self, Slot, WORN, bar_size, paper, place_rect};
use crate::icons::Icons;
use crate::menu::{
    PALE_INK, amount, draw_category, draw_header, draw_no_matches, draw_page, plain, scroll,
    show_picture, strong, total_text, width, write,
};
use crate::overlay::INK;

/// Sizes in points.
const PICTURE: f32 = 50.0;
const TILE_HEIGHT: f32 = 92.0;
/// Tiles are at least this wide, and share what is left.
const LEAST_TILE: f32 = 98.0;
const GAP: f32 = 7.0;
/// The line above the bar that says what to do.
const HINT: f32 = 28.0;
/// Lower pages do not have it.
const LEAST_HEIGHT: f32 = 260.0;
/// The most that the bar takes of the height of the page.
const MOST_HEIGHT: f32 = 0.2;
const NOT_A_BLOCK: &str = "not a block";

pub struct InventoryPage {
    texture: egui::TextureId,
    /// What everything else here was made from.
    inventory: Inventory,
    bar: Bar,
    /// By category.
    groups: Vec<(String, Vec<Entry>)>,
    places: Vec<Option<Slot>>,
    pub search: String,
    /// The item under the pointer.
    pointed: Option<String>,
    dragged: Option<Dragged>,
    /// What the player did with the bar, until it is done.
    changes: Vec<Change>,
}

/// A kind of item that the player carries.
struct Entry {
    id: String,
    slot: Slot,
    /// Only blocks go in the bar, because everything else cannot be placed.
    is_block: bool,
    /// Where it is in the bar.
    place: Option<usize>,
}

#[derive(Clone, Debug, PartialEq)]
enum Dragged {
    Item(String),
    /// What is in a place of the bar.
    Place(usize),
}

#[derive(Debug, PartialEq)]
enum Change {
    Choose(usize),
    Put(usize, String),
    Swap(usize, usize),
    Empty(usize),
}

impl InventoryPage {
    pub fn new(icons: &Icons, catalog: &Catalog, inventory: &Inventory, bar: &Bar) -> Self {
        let mut groups: Vec<(String, Vec<Entry>)> = Vec::new();
        for item in catalog.items() {
            let count = inventory.count(&item.id);
            let Some(picture) = icons.part(&item.id).filter(|_| count > 0) else {
                continue;
            };
            let entry = Entry {
                id: item.id.clone(),
                slot: Slot {
                    name: item.name.clone(),
                    count,
                    picture,
                },
                is_block: bar::belongs(item),
                place: bar.place_of(&item.id),
            };
            match groups.iter_mut().find(|(name, _)| *name == item.category) {
                Some((_, entries)) => entries.push(entry),
                None => groups.push((item.category.clone(), vec![entry])),
            }
        }
        // What can go in the bar comes first.
        groups.sort_by_key(|(_, entries)| !entries.iter().any(|entry| entry.is_block));
        Self {
            texture: icons.texture,
            groups,
            places: hud::slots(bar, icons, catalog, inventory),
            inventory: inventory.clone(),
            bar: bar.clone(),
            search: String::new(),
            pointed: None,
            dragged: None,
            changes: Vec::new(),
        }
    }

    /// Shows what the player carries now and what is in the bar.
    pub fn follow(&mut self, icons: &Icons, catalog: &Catalog, inventory: &Inventory, bar: &Bar) {
        if self.inventory != *inventory || self.bar != *bar {
            *self = Self {
                search: std::mem::take(&mut self.search),
                pointed: self.pointed.take(),
                dragged: self.dragged.take(),
                changes: std::mem::take(&mut self.changes),
                ..Self::new(icons, catalog, inventory, bar)
            };
        }
    }

    /// Does what the player chose since the last time.
    pub fn change(&mut self, bar: &mut Bar) {
        for change in self.changes.drain(..) {
            match change {
                Change::Choose(place) => _ = bar.choose(place),
                Change::Put(place, item) => bar.put(place, item),
                Change::Swap(place, other) => bar.swap(place, other),
                Change::Empty(place) => bar.empty(place),
            }
        }
    }

    /// The key of a place was pressed. It gets the item under the pointer, or is chosen.
    pub fn press(&mut self, place: usize) {
        self.changes.push(match &self.pointed {
            Some(item) if self.is_block(item) => Change::Put(place, item.clone()),
            _ => Change::Choose(place),
        });
    }

    fn entry(&self, item: &str) -> Option<&Entry> {
        let mut entries = self.groups.iter().flat_map(|(_, entries)| entries);
        entries.find(|entry| entry.id == item)
    }

    fn is_block(&self, item: &str) -> bool {
        self.entry(item).is_some_and(|entry| entry.is_block)
    }

    fn dragged_slot(&self) -> Option<&Slot> {
        match self.dragged.as_ref()? {
            Dragged::Item(item) => Some(&self.entry(item)?.slot),
            Dragged::Place(place) => self.places[*place].as_ref(),
        }
    }
}

/// Draws the page over everything.
pub fn draw(ui: &mut Ui, screen: Rect, page: &mut InventoryPage) {
    let (inner, _, _) = draw_page(ui, screen);
    let size = bar_size(page.places.len());
    let scale = (inner.width() / size.x)
        .min(MOST_HEIGHT * inner.height() / size.y)
        .min(1.0);
    let bar = Align2::CENTER_BOTTOM.anchor_size(inner.center_bottom(), size * scale);
    // In a very low window, items need the room more.
    let high = if inner.height() < LEAST_HEIGHT {
        0.0
    } else {
        HINT
    };
    let hint = (inner.with_min_y(bar.top() - high)).with_max_y(bar.top());

    let total = total_text(&page.inventory);
    let below = draw_header(ui, inner, "Inventory", &total, &mut page.search);
    let list = inner.with_min_y(below).with_max_y(hint.top());
    page.pointed = None;
    scroll(ui, list, "inventory", |ui| draw_items(ui, page));
    if high > 0.0 {
        draw_hint(ui.painter(), hint, page);
    }
    draw_bar(ui, bar, scale, page);
    drop_dragged(ui, bar, scale, page);
}

fn draw_items(ui: &mut Ui, page: &mut InventoryPage) {
    let wanted = page.search.trim().to_lowercase();
    let matches = |name: &str| name.to_lowercase().contains(&wanted);
    let wide = ui.available_width();
    let columns = ((wide + GAP) / (LEAST_TILE + GAP)).floor().max(1.0);
    let tile = vec2((wide + GAP) / columns - GAP, TILE_HEIGHT);
    let (mut pointed, mut dragged) = (None, None);
    let mut is_empty = true;
    for (category, entries) in &page.groups {
        let is_found = |entry: &&Entry| matches(category) || matches(&entry.slot.name);
        let found: Vec<_> = entries.iter().filter(is_found).collect();
        if found.is_empty() {
            continue;
        }
        is_empty = false;
        draw_category(ui, category);
        for row in found.chunks(columns as usize) {
            let (_, place) = ui.allocate_space(vec2(wide, TILE_HEIGHT + GAP));
            if !ui.is_rect_visible(place) {
                continue;
            }
            for (column, entry) in (0_u8..).zip(row) {
                let away = vec2(f32::from(column) * (tile.x + GAP), 0.0);
                let rect = Rect::from_min_size(place.min + away, tile);
                let response = ui.interact(
                    rect,
                    Id::unique(("inventory", &entry.id)),
                    Sense::click_and_drag(),
                );
                let is_pointed = response.hovered() && page.dragged.is_none();
                if is_pointed {
                    pointed = Some(entry.id.clone());
                }
                if entry.is_block {
                    if response.drag_started() {
                        dragged = Some(Dragged::Item(entry.id.clone()));
                    }
                    if response.clicked() {
                        let place = page.bar.chosen();
                        page.changes.push(Change::Put(place, entry.id.clone()));
                    }
                    response.on_hover_cursor(CursorIcon::Grab);
                }
                draw_item(ui.painter(), rect, page.texture, entry, is_pointed);
            }
        }
    }
    if is_empty {
        if page.inventory.total() == 0 {
            let (_, row) = ui.allocate_space(vec2(wide, 60.0));
            let style = plain(16.0).colored(PALE_INK);
            write(ui.painter(), row.left_center(), "Empty", style, wide);
        } else {
            draw_no_matches(ui);
        }
    }
    page.pointed = pointed;
    page.dragged = dragged.or(page.dragged.take());
}

/// Draws an item: a block on paper of its own, and anything else faintly without it.
fn draw_item(
    painter: &Painter,
    rect: Rect,
    texture: egui::TextureId,
    entry: &Entry,
    is_pointed: bool,
) {
    let slot = &entry.slot;
    let (strength, color) = if entry.is_block {
        let seed = (rect.left() + rect.top()) as u32;
        let (fill, line) = if is_pointed {
            (Color32::WHITE, 2.6)
        } else {
            (WORN, 1.4)
        };
        paper(painter, rect.shrink(2.0), 12.0, fill, line, seed);
        (1.0, INK)
    } else {
        (0.6, PALE_INK)
    };
    let top = rect.center_top() + vec2(0.0, 8.0);
    let picture = Align2::CENTER_TOP.anchor_size(top, Vec2::splat(PICTURE));
    show_picture(painter, texture, slot, picture, strength);

    let room = rect.width() - 10.0;
    let count = amount(slot.count);
    let style = strong(hud::count_size(slot.count, 16.0)).colored(color);
    let left = rect.right() - 9.0 - width(painter, &count, style);
    let at = pos2(left, picture.bottom() - 12.0);
    write(painter, at, &count, style, f32::INFINITY);
    if let Some(place) = entry.place {
        let at = rect.min + vec2(10.0, 15.0);
        write(painter, at, hud::key(place), strong(14.0), f32::INFINITY);
    }
    let centered = |text: &str, y: f32, size: f32| {
        let style = plain(size).colored(color);
        let long = width(painter, text, style).min(room);
        let at = pos2(rect.center().x - long / 2.0, rect.top() + y);
        write(painter, at, text, style, long);
    };
    if entry.is_block {
        centered(&slot.name, 74.0, 14.0);
    } else {
        centered(&slot.name, 68.0, 14.0);
        centered(NOT_A_BLOCK, 83.0, 12.0);
    }
}

/// Says what can be done, or more about the item under the pointer.
fn draw_hint(painter: &Painter, area: Rect, page: &InventoryPage) {
    let pale = plain(14.0).colored(PALE_INK);
    let mut at = area.left_center();
    let entry = page.pointed.as_ref().and_then(|item| page.entry(item));
    let texts = if let Some(entry) = entry {
        let end = write(painter, at, &entry.slot.name, strong(15.0), area.width());
        at.x = end + 10.0;
        if entry.is_block {
            [
                "Press 1 to 9 or 0 to put it in that place",
                "Press 1 to 9 or 0",
            ]
        } else {
            [
                "It cannot be placed, so it does not go in the bar",
                "Cannot be placed",
            ]
        }
    } else {
        [
            "Drag items into the bar and out of it. A click puts one in the chosen place",
            "Drag items into the bar and out of it",
        ]
    };
    let room = area.right() - at.x;
    let [long, short] = texts;
    let text = if width(painter, long, pale) <= room {
        long
    } else {
        short
    };
    write(painter, at, text, pale, room);
}

fn draw_bar(ui: &mut Ui, bar: Rect, scale: f32, page: &mut InventoryPage) {
    for index in 0..page.places.len() {
        let rect = place_rect(bar, scale, index);
        let id = Id::unique(("inventory place", index));
        let response = ui.interact(rect, id, Sense::click_and_drag());
        if response.clicked() {
            page.changes.push(Change::Choose(index));
        }
        if page.places[index].is_some() {
            if response.drag_started() {
                page.dragged = Some(Dragged::Place(index));
            }
            response.on_hover_cursor(CursorIcon::Grab);
        }
    }
    let (places, chosen) = (&page.places, page.bar.chosen());
    hud::draw_places(ui.painter(), page.texture, places, chosen, bar, scale);
}

/// Shows what is dragged at the pointer, and puts it where it is let go.
fn drop_dragged(ui: &mut Ui, bar: Rect, scale: f32, page: &mut InventoryPage) {
    if page.dragged.is_none() {
        return;
    }
    let (at, is_down) = ui.input(|input| {
        let pointer = &input.pointer;
        (pointer.latest_pos(), pointer.primary_down())
    });
    let place_at = |at: Pos2| {
        let mut places = 0..page.places.len();
        // The space between two places belongs to both.
        places.find(|&index| {
            place_rect(bar, scale, index)
                .expand(3.0 * scale)
                .contains(at)
        })
    };
    let target = at.and_then(place_at);
    if is_down {
        if let Some(target) = target {
            let rect = place_rect(bar, scale, target).expand(3.0 * scale);
            let line = egui::Stroke::new(3.0, INK);
            let radius = 13.0 * scale;
            (ui.painter()).rect_stroke(rect, radius, line, egui::StrokeKind::Middle);
        }
        if let (Some(at), Some(slot)) = (at, page.dragged_slot()) {
            let layer = LayerId::new(Order::Tooltip, Id::unique("dragged item"));
            let painter = ui.ctx().layer_painter(layer);
            let rect = Rect::from_center_size(at, Vec2::splat(PICTURE * 1.1));
            show_picture(&painter, page.texture, slot, rect, 1.0);
        }
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        return;
    }
    let change = match (page.dragged.take(), target) {
        (Some(Dragged::Item(item)), Some(place)) => Some(Change::Put(place, item)),
        (Some(Dragged::Place(from)), Some(to)) => Some(Change::Swap(from, to)),
        // Only out of the bar, and not if the pointer has left the window.
        (Some(Dragged::Place(from)), None) if at.is_some_and(|at| !bar.contains(at)) => {
            Some(Change::Empty(from))
        }
        _ => None,
    };
    page.changes.extend(change);
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use egui::Event;

    use super::*;
    use crate::menu::tests::Page;
    use crate::page;
    use crate::world::tests::{ITEMS, RECIPES};

    /// The page and what it is about.
    struct Game {
        catalog: Catalog,
        inventory: Inventory,
        bar: Bar,
        page: Page,
    }

    impl Game {
        fn new(catalog: Catalog, inventory: Inventory) -> Self {
            let mut bar = Bar::default();
            bar.update(&catalog, &inventory);
            let icons = Icons::not_drawn(&catalog);
            let open = InventoryPage::new(&icons, &catalog, &inventory, &bar);
            Self {
                page: Page::of(page::Page::Inventory(Box::new(open))),
                catalog,
                inventory,
                bar,
            }
        }

        fn carrying(items: &[(&str, u32)]) -> Self {
            let items = items.iter().map(|&(id, count)| (id.to_owned(), count));
            let inventory = Inventory::with_items(1000, items).unwrap();
            Self::new(Catalog::parse(ITEMS, RECIPES).unwrap(), inventory)
        }

        fn page(&mut self) -> &mut InventoryPage {
            match &mut self.page.page {
                page::Page::Inventory(page) => page,
                _ => panic!("this is no inventory"),
            }
        }

        /// Does what was chosen, as the window does, and returns the first places.
        fn bar(&mut self) -> Vec<Option<&str>> {
            let icons = Icons::not_drawn(&self.catalog);
            let page::Page::Inventory(page) = &mut self.page.page else {
                panic!("this is no inventory");
            };
            page.change(&mut self.bar);
            page.follow(&icons, &self.catalog, &self.inventory, &self.bar);
            self.bar.places().take(4).collect()
        }

        /// Where an item is in the list.
        fn item(&mut self, name: &str) -> Pos2 {
            let texts = self.page.texts();
            let found = texts.iter().find(|(text, _)| text == name);
            found
                .unwrap_or_else(|| panic!("no {name}: {texts:?}"))
                .1
                .center()
        }
    }

    /// Where a place of the bar is, by its key in the lowest line of keys.
    fn place(game: &mut Game, place: usize) -> Pos2 {
        let texts = game.page.texts();
        let keys = texts.iter().filter(|(text, _)| text == hud::key(place));
        let low = keys.max_by(|(_, a), (_, b)| a.top().total_cmp(&b.top()));
        low.unwrap().1.center() + vec2(20.0, 20.0)
    }

    const CARRIED: [(&str, u32); 4] = [("planks", 9), ("glass", 40), ("lantern", 12), ("wood", 60)];

    #[test]
    fn items_are_dragged_into_the_bar_swapped_and_taken_out() {
        let mut game = Game::carrying(&CARRIED);
        let [planks, glass, lantern] = ["planks", "glass", "lantern"].map(Some);
        assert_eq!(game.bar(), [planks, glass, lantern, None]);
        let places = [0, 1, 2, 3].map(|index| place(&mut game, index));
        let item = game.item("Planks");

        game.page.drag(item, places[3]);
        assert_eq!(game.bar(), [None, glass, lantern, planks]);
        game.page.drag(places[3], places[1]);
        assert_eq!(game.bar(), [None, planks, lantern, glass]);
        // An empty place has nothing to drag, and nothing happens beside the places.
        game.page.drag(places[0], places[1]);
        game.page.drag(item, item + vec2(200.0, 0.0));
        game.page.drag(places[1], places[1] + vec2(0.0, 40.0));
        game.page.drag(places[1], places[1]);
        assert_eq!(game.bar(), [None, planks, lantern, glass]);
        // Out of the bar.
        game.page.drag(places[2], item);
        assert_eq!(game.bar(), [None, planks, None, glass]);

        // What cannot be placed stays where it is.
        let wood = game.item("Wood");
        game.page.drag(wood, places[0]);
        game.page.click_at(wood);
        assert_eq!(game.bar(), [None, planks, None, glass]);
        assert!(game.page.has(NOT_A_BLOCK));
    }

    #[test]
    fn a_click_or_a_number_puts_an_item_in_a_place() {
        let mut game = Game::carrying(&CARRIED);
        let [planks, glass, lantern] = ["planks", "glass", "lantern"].map(Some);
        let at = place(&mut game, 3);
        game.page.click_at(at);
        game.bar();
        assert_eq!(game.bar.chosen(), 3);
        game.page.click("Glass");
        assert_eq!(game.bar(), [planks, None, lantern, glass]);

        let at = game.item("Lantern");
        game.page.draw(vec![Event::PointerMoved(at)]);
        game.page().press(1);
        assert_eq!(game.bar(), [planks, lantern, None, glass]);
        assert_eq!(game.bar.chosen(), 3);
        // Otherwise it chooses the place.
        for at in [game.item("Wood"), Pos2::ZERO] {
            game.bar.choose(0);
            game.page.draw(vec![Event::PointerMoved(at)]);
            game.page().press(2);
            assert_eq!(game.bar(), [planks, lantern, None, glass]);
            assert_eq!(game.bar.chosen(), 2);
        }
    }

    #[test]
    fn the_search_finds_names_and_categories() {
        let mut game = Game::carrying(&CARRIED);
        let mut names = |search: &str| {
            search.clone_into(&mut game.page().search);
            let texts = game.page.texts();
            let shown = |name: &&str| texts.iter().any(|(text, _)| text == name);
            let names = ["Planks", "Glass", "Lantern", "Wood", "No matches"];
            names.into_iter().filter(shown).collect::<Vec<_>>()
        };
        assert_eq!(names("GLA"), ["Glass"]);
        assert_eq!(names("light"), ["Lantern"]);
        assert_eq!(names("nothing"), ["No matches"]);
        assert_eq!(names(""), ["Planks", "Glass", "Lantern", "Wood"]);
        // Then a number is part of a name.
        let keys = |page: &Page| page.page.keys(&page.context);
        assert_eq!(keys(&game.page), page::PageKeys::Inventory);
        game.page.click("Search");
        assert_eq!(keys(&game.page), page::PageKeys::Typing);
        game.page.click("Planks");
        assert_eq!(keys(&game.page), page::PageKeys::Inventory);
        assert!(Game::carrying(&[]).page.has("Empty"));
    }

    #[test]
    fn two_hundred_items_can_be_reached_and_read_in_windows_of_all_sizes() {
        let mut items = String::new();
        for number in 0..200 {
            let long = ["", " with a long name"][number % 2];
            let block = ["", "block.solid = true\n"][number / 2 % 2];
            items += &format!(
                "[[item]]\nid = \"i{number}\"\nname = \"Item {number}{long}\"\n\
                 category = \"c{}\"\ntexture = \"\"\n{block}",
                number % 7
            );
        }
        let catalog = Catalog::parse(&items, "recipe = []").unwrap();
        for (wide, high) in [
            (1280.0, 720.0),
            (640.0, 360.0),
            (384.0, 700.0),
            (300.0, 640.0),
        ] {
            let mut game = Game::new(catalog.clone(), Inventory::endless(&catalog));
            game.page.size = vec2(wide, high);
            game.page.assert_nothing_overlaps();

            let mut game = Game::new(catalog.clone(), Inventory::endless(&catalog));
            game.page.size = vec2(wide, high);
            let mut seen = BTreeSet::new();
            for _ in 0..180 {
                let texts = game.page.texts().into_iter().map(|(text, _)| text);
                seen.extend(texts.filter(|text| text.starts_with("Item ")));
                game.page.scroll(80.0);
            }
            assert_eq!(seen.len(), 200, "{wide}");
        }
    }
}
