//! The menu for crafting: one page with what the player carries and what can be made from it.

use std::num::NonZeroU32;

use egui::{Align2, Color32, Id, Painter, Pos2, Rect, Ui, Vec2, pos2, vec2};
use game_core::catalog::{Catalog, Recipe};
use game_core::inventory::{Inventory, InventoryError};
use game_proto::Craft;

use crate::screens::hud::{self, Slot, paper};
use crate::screens::icons::Icons;
use crate::screens::page::{
    Groups, MISSING, PALE_INK, Style, amount, draw_fold, draw_groups, draw_header, draw_page,
    group, plain, press, scroll, strong, total_text, width, write,
};

/// Behind what can be made now.
const READY: Color32 = Color32::from_rgb(255, 230, 172);

/// Sizes in points.
const PICTURE: f32 = 46.0;
const SMALL_PICTURE: f32 = 22.0;
/// The part of a wide page for what the player carries.
const CARRIED_WIDTH: f32 = 220.0;
const LINE: f32 = 25.0;
const BUTTON_HEIGHT: f32 = 34.0;
/// With less room than this for costs next to the buttons, the buttons are below.
const LEAST_COSTS: f32 = 130.0;

const FULL: &str = "Inventory full";

pub struct Menu {
    /// What everything else here was made from.
    inventory: Inventory,
    carried: Vec<Slot>,
    groups: Groups<Entry>,
    pub search: String,
    /// What the player chose to make, until it is taken.
    craft: Option<Craft>,
}

/// A recipe.
struct Entry {
    /// Its place in the catalog.
    recipe: u32,
    made: Slot,
    costs: Vec<Cost>,
    /// How many times it can be made at once now: once and as often as possible.
    offers: Vec<NonZeroU32>,
    /// It cannot be made only because there is no room.
    lacks_room: bool,
}

struct Cost {
    /// What is needed to make it once.
    needed: Slot,
    has: u32,
}

impl Menu {
    pub fn new(icons: &Icons, catalog: &Catalog, inventory: &Inventory, search: String) -> Self {
        let mut groups = group((0..).zip(catalog.recipes()).filter_map(|(index, recipe)| {
            let item = catalog.item(&recipe.output.item)?;
            if item.retired {
                return None;
            }
            // In the order of the items, like what the player carries.
            let costs = catalog.items().iter().filter_map(|item| {
                let count = recipe.inputs.get(&item.id)?.get();
                Some(Cost {
                    needed: Slot::new(icons, item, count)?,
                    has: inventory.count(&item.id),
                })
            });
            let (offers, lacks_room) = offers(catalog, recipe, inventory);
            let entry = Entry {
                recipe: index,
                made: Slot::new(icons, item, recipe.output.count.get())?,
                costs: costs.collect(),
                offers,
                lacks_room,
            };
            Some((item, entry))
        }));
        groups.sort_by_key(|(category, _)| {
            (catalog.items().iter()).position(|item| item.category == *category)
        });
        let carried = hud::contents(icons, catalog, inventory).map(|(_, slot)| slot);
        Self {
            carried: carried.collect(),
            inventory: inventory.clone(),
            groups,
            search,
            craft: None,
        }
    }

    /// Shows what the player carries now.
    pub fn follow(&mut self, icons: &Icons, catalog: &Catalog, inventory: &Inventory) {
        if self.inventory != *inventory {
            *self = Self {
                craft: self.craft.take(),
                ..Self::new(icons, catalog, inventory, std::mem::take(&mut self.search))
            };
        }
    }

    /// What the player chose to make since the last time.
    pub fn take_craft(&mut self) -> Option<Craft> {
        self.craft.take()
    }
}

/// How many times to offer a recipe, and whether only the room for it is missing.
fn offers(catalog: &Catalog, recipe: &Recipe, inventory: &Inventory) -> (Vec<NonZeroU32>, bool) {
    let once = (inventory.clone()).craft(catalog, recipe, NonZeroU32::MIN);
    let mut offers = Vec::new();
    if once.is_ok() {
        offers.push(NonZeroU32::MIN);
    }
    let most = inventory.most_crafts(catalog, recipe);
    offers.extend(most.filter(|most| most.get() > 1));
    let lacks_room = offers.is_empty() && once == Err(InventoryError::Full);
    (offers, lacks_room)
}

/// Draws the crafting page over everything.
pub fn draw(ui: &mut Ui, screen: Rect, menu: &mut Menu) {
    let (inner, list_end, is_wide) = draw_page(ui, screen);
    let recipes = if is_wide {
        let (left, right) = inner.split_left_right_at_x(inner.left() + CARRIED_WIDTH);
        draw_carried(ui, left.with_max_y(list_end), menu);
        draw_fold(ui.painter(), left.right() + 23.0, inner);
        right.with_min_x(right.left() + 46.0)
    } else {
        inner
    };
    let below = draw_header(ui, recipes, "Crafting", "", &mut menu.search);
    let list = recipes.with_min_y(below).with_max_y(list_end);
    let craft = scroll(ui, list, "recipes", |ui| {
        // What was searched for comes first, because there is not much room.
        let is_searching = !menu.search.trim().is_empty();
        if !is_wide && !is_searching {
            draw_carried_together(ui, menu);
        }
        let craft = draw_recipes(ui, menu);
        if !is_wide && is_searching {
            draw_carried_together(ui, menu);
        }
        craft
    });
    menu.craft = craft.or(menu.craft);
}

/// What the player carries, on the left of a wide page.
fn draw_carried(ui: &mut Ui, area: Rect, menu: &Menu) {
    let at = area.left_top() + vec2(0.0, 17.0);
    write(ui.painter(), at, "Inventory", strong(22.0), area.width());
    let at = area.left_top() + vec2(0.0, 43.0);
    let (text, style) = (total_text(&menu.inventory), plain(14.0).colored(PALE_INK));
    write(ui.painter(), at, &text, style, area.width());
    scroll(ui, area.with_min_y(area.top() + 60.0), "carried", |ui| {
        for slot in &menu.carried {
            let (_, row) = ui.allocate_space(vec2(ui.available_width(), 34.0));
            let picture = Align2::LEFT_CENTER.anchor_size(row.left_center(), Vec2::splat(28.0));
            slot.draw_picture(ui.painter(), picture, 1.0);
            let (count, style) = (amount(slot.count), strong(16.0));
            let count_at = row.right() - width(ui.painter(), &count, style) - 2.0;
            let at = pos2(count_at, row.center().y);
            write(ui.painter(), at, &count, style, f32::INFINITY);
            let at = pos2(picture.right() + 10.0, row.center().y);
            let room = count_at - at.x - 8.0;
            write(ui.painter(), at, &slot.name, plain(16.0), room);
        }
    });
}

/// What the player carries in as few lines as possible, for a small page.
fn draw_carried_together(ui: &mut Ui, menu: &Menu) {
    let (_, row) = ui.allocate_space(vec2(ui.available_width(), 28.0));
    let painter = ui.painter().clone();
    let at = row.left_center();
    let end = write(&painter, at, "Inventory", strong(17.0), row.width());
    let at = pos2(end + 12.0, at.y + 1.0);
    let style = plain(14.0).colored(PALE_INK);
    write(
        &painter,
        at,
        &total_text(&menu.inventory),
        style,
        row.right() - at.x,
    );
    let texts: Vec<_> = (menu.carried.iter())
        .map(|slot| {
            (
                slot,
                format!("{} {}", amount(slot.count), slot.name),
                plain(15.0),
            )
        })
        .collect();
    if !texts.is_empty() {
        let height = items_height(&painter, &texts, row.width());
        let (_, place) = ui.allocate_space(vec2(row.width(), height));
        draw_items(&painter, &texts, place.min, row.width());
    }
    ui.add_space(4.0);
}

type ItemText<'a> = (&'a Slot, String, Style);

/// Where to put small pictures with text next to them, in lines, and how wide each is.
fn item_places(painter: &Painter, items: &[ItemText], room: f32) -> Vec<(Vec2, f32)> {
    let mut at = Vec2::ZERO;
    let place = |(_, text, style): &ItemText| {
        let wide = (SMALL_PICTURE + 5.0 + width(painter, text, *style)).min(room);
        if at.x > 0.0 && at.x + wide > room {
            at = vec2(0.0, at.y + LINE);
        }
        let place = (at, wide);
        at.x += wide + 16.0;
        place
    };
    items.iter().map(place).collect()
}

fn items_height(painter: &Painter, items: &[ItemText], room: f32) -> f32 {
    let places = item_places(painter, items, room);
    places.last().map_or(0.0, |(at, _)| at.y + LINE)
}

fn draw_items(painter: &Painter, items: &[ItemText], corner: Pos2, room: f32) {
    let places = item_places(painter, items, room);
    for ((slot, text, style), (at, wide)) in items.iter().zip(places) {
        let middle = corner + at + vec2(0.0, LINE / 2.0);
        let picture = Align2::LEFT_CENTER.anchor_size(middle, Vec2::splat(SMALL_PICTURE));
        slot.draw_picture(painter, picture, 1.0);
        let before = SMALL_PICTURE + 5.0;
        let start = middle + vec2(before, 0.0);
        write(painter, start, text, *style, wide - before);
    }
}

fn draw_recipes(ui: &mut Ui, menu: &Menu) -> Option<Craft> {
    let mut craft = None;
    let has = |entry: &Entry, matches: &dyn Fn(&str) -> bool| {
        matches(&entry.made.name) || entry.costs.iter().any(|cost| matches(&cost.needed.name))
    };
    draw_groups(ui, &menu.groups, &menu.search, has, |ui, found| {
        for entry in found {
            craft = draw_entry(ui, entry).or(craft);
            ui.add_space(6.0);
        }
    });
    craft
}

fn draw_entry(ui: &mut Ui, entry: &Entry) -> Option<Craft> {
    let painter = ui.painter().clone();
    let is_ready = !entry.offers.is_empty();
    let buttons: Vec<_> = (entry.offers.iter())
        .map(|times| {
            let count = u64::from(entry.made.count) * u64::from(times.get());
            let text = format!("Craft {count}");
            // Mostly the same, so that the buttons are below each other.
            let least: f32 = if times.get() == 1 { 78.0 } else { 98.0 };
            let wide = least.max(width(&painter, &text, strong(15.0)) + 24.0);
            (*times, text, wide)
        })
        .collect();
    let full = strong(15.0).colored(MISSING);
    let right_width = if entry.lacks_room {
        width(&painter, FULL, full) + 16.0
    } else {
        buttons.iter().map(|(.., wide)| wide + 8.0).sum()
    };
    let costs: Vec<_> = (entry.costs.iter())
        .map(|Cost { needed, has }| {
            let Slot { name, count, .. } = needed;
            if has < count {
                let text = format!("{has} of {count} {name}");
                (needed, text, strong(15.0).colored(MISSING))
            } else {
                (needed, format!("{count} {name}"), plain(15.0))
            }
        })
        .collect();

    let start = 10.0 + PICTURE + 14.0;
    let all = ui.available_width() - start - 10.0;
    let is_below = right_width > 0.0 && all - right_width < LEAST_COSTS;
    let (room, more) = if is_below {
        (all, BUTTON_HEIGHT + 8.0)
    } else {
        (all - right_width, 0.0)
    };
    let height = 34.0 + items_height(&painter, &costs, room) + 7.0;
    let (_, place) = ui.allocate_space(vec2(ui.available_width(), height + more));
    if !ui.is_rect_visible(place) {
        return None;
    }

    if is_ready {
        paper(&painter, place.shrink(2.0), 12.0, READY, 1.8, entry.recipe);
    }
    let top = place.with_max_y(place.top() + height);
    let middle = top.left_center() + vec2(10.0, 0.0);
    let picture = Align2::LEFT_CENTER.anchor_size(middle, Vec2::splat(PICTURE));
    let strength = if is_ready { 1.0 } else { 0.6 };
    entry.made.draw_picture(&painter, picture, strength);
    let corner = place.min + vec2(start, 0.0);
    let style = if is_ready {
        strong(18.0)
    } else {
        plain(18.0).colored(PALE_INK)
    };
    let at = corner + vec2(0.0, 20.0);
    write(&painter, at, &entry.made.name, style, room);
    let at = corner + vec2(0.0, 34.0);
    draw_items(&painter, &costs, at, room);

    let mut at = pos2(place.right() - right_width - 4.0, top.center().y);
    if is_below {
        at = pos2(corner.x, top.bottom() + BUTTON_HEIGHT / 2.0 - 2.0);
    }
    if entry.lacks_room {
        write(&painter, at, FULL, full, f32::INFINITY);
    }
    let mut craft = None;
    for (times, text, wide) in buttons {
        let rect = Align2::LEFT_CENTER.anchor_size(at, vec2(wide, BUTTON_HEIGHT));
        if draw_button(ui, rect, &text, entry.recipe, times.get() == 1) {
            craft = Some(Craft {
                recipe: entry.recipe,
                times: times.get(),
            });
        }
        at.x += wide + 8.0;
    }
    craft
}

/// Draws the button that makes a recipe once or as often as possible, and returns whether it was
/// clicked.
fn draw_button(ui: &mut Ui, rect: Rect, text: &str, recipe: u32, is_once: bool) -> bool {
    let (rect, is_clicked) = press(ui, rect, Id::unique((recipe, is_once)), recipe, is_once);
    let painter = ui.painter();
    let style = strong(15.0);
    let left = rect.center().x - width(painter, text, style) / 2.0;
    let at = pos2(left, rect.center().y);
    write(painter, at, text, style, f32::INFINITY);
    is_clicked
}

#[cfg(test)]
pub mod tests {
    use egui::epaint::ClippedShape;
    use egui::{Context, Event, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton};
    use egui::{FontId, RawInput, Shape, TouchPhase};
    use game_core::catalog::ITEMS;

    use super::*;
    use crate::screens::map::Map;
    use crate::screens::page::{self, is_typing, thousands};

    /// A page without a window.
    pub struct Page {
        pub context: Context,
        pub size: Vec2,
        pub page: page::Page,
        /// Only used by the page for land.
        pub map: Map,
    }

    impl Page {
        pub fn new(catalog: &Catalog, inventory: &Inventory, search: &str) -> Self {
            let icons = Icons::not_drawn(catalog);
            let menu = Menu::new(&icons, catalog, inventory, search.to_owned());
            Self::of(page::Page::Crafting(menu))
        }

        pub fn of(page: page::Page) -> Self {
            Self {
                context: Context::default(),
                size: vec2(1280.0, 720.0),
                page,
                map: Map::new(None),
            }
        }

        pub fn menu(&mut self) -> &mut Menu {
            match &mut self.page {
                page::Page::Crafting(menu) => menu,
                _ => panic!("this is no crafting menu"),
            }
        }

        /// Draws once and returns everything that was drawn.
        pub fn shapes(&mut self, events: Vec<Event>) -> Vec<ClippedShape> {
            let screen = Rect::from_min_size(Pos2::ZERO, self.size);
            let input = RawInput {
                screen_rect: Some(screen),
                // Long enough that scrolling soon ends.
                predicted_dt: 0.1,
                events,
                ..RawInput::default()
            };
            let (page, map) = (&mut self.page, &mut self.map);
            let mut output = (self.context).run_ui(input, |ui| page.draw(ui, screen, map));
            output.textures_delta.clear();
            output.shapes
        }

        /// Draws once and returns the texts that can be seen, and where.
        pub fn draw(&mut self, events: Vec<Event>) -> Vec<(String, Rect)> {
            let mut texts = Vec::new();
            for clipped in self.shapes(events) {
                if let Shape::Text(text) = clipped.shape {
                    let rect = text.galley.rect.translate(text.pos.to_vec2());
                    let content = text.galley.text().to_owned();
                    // Bold text is there twice.
                    let is_new = |(other, at): &(String, Rect)| {
                        *other != content || at.min.distance(rect.min) > 2.0
                    };
                    if clipped.clip_rect.contains_rect(rect) && texts.iter().all(is_new) {
                        texts.push((content, rect));
                    }
                }
            }
            texts
        }

        pub fn texts(&mut self) -> Vec<(String, Rect)> {
            // How much space there is to scroll is only known after drawing once.
            self.draw(Vec::new());
            self.draw(Vec::new())
        }

        pub fn has(&mut self, text: &str) -> bool {
            self.texts().iter().any(|(shown, _)| shown == text)
        }

        pub fn click_at(&mut self, at: Pos2) {
            self.draw(vec![Event::PointerMoved(at)]);
            for pressed in [true, false] {
                self.button(at, pressed);
            }
        }

        pub fn button(&mut self, at: Pos2, pressed: bool) {
            self.draw(vec![Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::default(),
            }]);
        }

        pub fn drag(&mut self, from: Pos2, to: Pos2) {
            self.draw(vec![Event::PointerMoved(from)]);
            self.button(from, true);
            self.draw(vec![Event::PointerMoved(from.lerp(to, 0.5))]);
            self.draw(vec![Event::PointerMoved(to)]);
            self.button(to, false);
        }

        /// Clicks the first place with this text.
        pub fn click(&mut self, text: &str) {
            let texts = self.texts();
            let found = texts.iter().find(|(shown, _)| shown == text);
            let (_, at) = found.unwrap_or_else(|| panic!("no {text}: {texts:?}"));
            self.click_at(at.center());
        }

        /// Scrolls through a page to check that every text can be read.
        pub fn assert_nothing_overlaps(&mut self) {
            let wide = self.size.x;
            for _ in 0..12 {
                let texts = self.texts();
                assert!(texts.len() > 5);
                for (index, (text, rect)) in texts.iter().enumerate() {
                    let inside = Rect::from_min_size(Pos2::ZERO, self.size).shrink(12.0);
                    assert!(inside.contains_rect(*rect), "{wide}: {text} at {rect:?}");
                    for (other, at) in &texts[..index] {
                        // Lines have a little space above and below the letters.
                        let overlaps = at.shrink(2.0).intersects(rect.shrink(2.0));
                        assert!(!overlaps, "{wide}: {text} over {other}");
                    }
                }
                self.scroll(150.0);
            }
        }

        pub fn scroll(&mut self, down: f32) {
            let over = (self.size * vec2(0.6, 0.6)).to_pos2();
            self.draw(vec![
                Event::PointerMoved(over),
                Event::MouseWheel {
                    unit: MouseWheelUnit::Point,
                    delta: vec2(0.0, -down),
                    phase: TouchPhase::Move,
                    source: MouseWheelSource::Wheel,
                    modifiers: Modifiers::default(),
                },
            ]);
            // It takes a while.
            for _ in 0..8 {
                self.draw(Vec::new());
            }
        }
    }

    fn bag(limit: u32, items: &[(&str, u32)]) -> Inventory {
        let items = items.iter().map(|&(id, count)| (id.to_owned(), count));
        Inventory::with_items(limit, items).unwrap()
    }

    fn catalog() -> Catalog {
        Catalog::parse(&ITEMS).unwrap()
    }

    /// Where a recipe is in the catalog.
    fn number(catalog: &Catalog, output: &str) -> u32 {
        let mut recipes = catalog.recipes().iter();
        recipes
            .position(|recipe| recipe.output.item == output)
            .unwrap() as u32
    }

    #[test]
    fn categories_come_in_the_order_of_the_items() {
        let recipe = "[[recipe]]\ncount = 1\ninputs.ore = 1";
        let files = [("first", recipe), ("second", recipe), ("ore", "raw = true")];
        let files =
            files.map(|(id, more)| (id, format!("name = \"\"\ncategory = \"{id}\"\n{more}")));
        let catalog = Catalog::parse(&files).unwrap();
        let menu = Menu::new(
            &Icons::not_drawn(&catalog),
            &catalog,
            &bag(9, &[]),
            String::new(),
        );
        let categories = menu.groups.iter().map(|(category, _)| category);
        assert!(categories.eq(["first", "second"]));
    }

    #[test]
    fn a_click_makes_it_once_or_as_often_as_possible() {
        let catalog = catalog();
        let recipe = number(&catalog, "glass");
        let mut page = Page::new(&catalog, &bag(1000, &[("stone", 21), ("coal", 6)]), "glass");
        for (button, times) in [("Craft 4", 1), ("Craft 20", 5)] {
            page.click(button);
            assert_eq!(page.menu().take_craft(), Some(Craft { recipe, times }));
            // Once for each click.
            page.draw(Vec::new());
            assert_eq!(page.menu().take_craft(), None);
        }

        // It follows what the player carries, and keeps the search and what was chosen.
        page.click("Craft 4");
        let icons = Icons::not_drawn(&catalog);
        let now = bag(1000, &[("stone", 7), ("coal", 6)]);
        page.menu().follow(&icons, &catalog, &now);
        assert_eq!(page.menu().take_craft(), Some(Craft { recipe, times: 1 }));
        assert!(page.has("Craft 4") && !page.has("Craft 20") && !page.has("Planks"));
        assert!(page.has("13 / 1,000 items"));
    }

    #[test]
    fn no_more_is_offered_than_fits_and_what_is_missing_is_shown() {
        let catalog = catalog();
        // Glass takes 5 and gives 4. Planks take 1 and give 4.
        let mut full = bag(50, &[("wood", 10), ("stone", 40)]);
        let mut page = Page::new(&catalog, &full, "planks");
        let texts = page.texts();
        let has = |text: &str| texts.iter().any(|(shown, _)| shown == text);
        assert!(has("Inventory full") && has("1 Wood"), "{texts:?}");
        assert!(!texts.iter().any(|(text, _)| text.starts_with("Craft ")));

        full = bag(50, &[("wood", 10), ("stone", 33)]);
        let mut page = Page::new(&catalog, &full, "planks");
        assert!(page.has("Craft 4") && page.has("Craft 8") && !page.has("Inventory full"));

        // It says what is missing, not that it would not fit either.
        let mut page = Page::new(&catalog, &bag(3, &[("stone", 3)]), "glass");
        assert!(page.has("3 of 4 Stone") && page.has("0 of 1 Coal"));
        assert!(!page.has("Inventory full"));
    }

    #[test]
    fn the_search_finds_names_categories_and_ingredients() {
        let catalog = catalog();
        let mut page = Page::new(&catalog, &bag(1000, &[]), "");
        assert!(!is_typing(&page.context));
        page.click("Search");
        assert!(is_typing(&page.context));
        let mut names = |search: &str| {
            page.menu().search.clear();
            page.draw(vec![Event::Text(search.to_owned())]);
            assert_eq!(page.menu().search, search);
            let texts = page.texts();
            let items = catalog.items().iter().filter(|item| !item.raw);
            let shown = |name: &str| texts.iter().any(|(text, _)| text == name);
            items.filter(|item| shown(&item.name)).count()
        };
        let uses = |id: &str| {
            let with = |recipe: &&Recipe| recipe.inputs.contains_key(id);
            catalog.recipes().iter().filter(with).count()
        };
        assert_eq!(names("Stone brick"), 1);
        assert_eq!(names("fIBER"), uses("fiber"));
        assert_eq!(names("storag"), 1);
        assert_eq!(names("nothing like it"), 0);
        assert!(page.has("No matches"));

        let mut page = Page::new(&many(), &bag(1000, &[]), "things");
        assert!(page.has("Things") && page.has("Thing 1"));
    }

    /// Many recipes, and a retired one in front of them.
    fn many() -> Catalog {
        let mud = "name = \"Mud\"\ncategory = \"earth\"\nraw = true";
        let mut items = vec![("mud".to_owned(), mud.to_owned())];
        for number in 0..=200 {
            let text = format!(
                "name = \"Thing {number}\"\ncategory = \"things\"\nretired = {}\n\
                 [[recipe]]\ncount = 1\ninputs = {{ mud = 1 }}",
                number == 0
            );
            items.push((format!("thing_{number}"), text));
        }
        Catalog::parse(&items).unwrap()
    }

    #[test]
    fn two_hundred_recipes_can_be_reached_by_scrolling() {
        let catalog = many();
        for size in [vec2(1280.0, 720.0), vec2(320.0, 640.0)] {
            let mut page = Page::new(&catalog, &bag(1000, &[("mud", 1)]), "");
            page.size = size;
            let mut seen = std::collections::BTreeSet::new();
            for _ in 0..120 {
                let texts = page.texts();
                let names = texts.into_iter().map(|(text, _)| text);
                seen.extend(names.filter(|text| text.starts_with("Thing ")));
                page.scroll(300.0);
            }
            // Not the retired one.
            assert_eq!(seen.len(), 200);
            assert!(!seen.contains("Thing 0"));

            // The last button at the end is that of the last recipe.
            let texts = page.texts();
            let mut buttons = texts.iter().filter(|(text, _)| text == "Craft 1");
            let last = buttons.next_back().unwrap().1.center();
            page.click_at(last);
            let craft = Craft {
                recipe: 200,
                times: 1,
            };
            assert_eq!(page.menu().take_craft(), Some(craft));
        }
    }

    #[test]
    fn nothing_overlaps_in_windows_of_all_sizes() {
        let [long, longer] = ["Wood from far away", "Planks that have a much longer name"];
        let items = ITEMS.iter().map(|(id, text)| {
            let text = (text.replace("\"Wood\"", &format!("\"{long}\"")))
                .replace("\"Planks\"", &format!("\"{longer} than all other items\""));
            (id, text)
        });
        let catalog = Catalog::parse(&items.collect::<Vec<_>>()).unwrap();
        assert_eq!(catalog.item("wood").unwrap().name, long);
        assert!(catalog.item("planks").unwrap().name.starts_with(longer));
        let carried = [
            ("wood", 34),
            ("stone", 52),
            ("ore", 13),
            ("fiber", 3),
            ("coal", 9),
        ];
        for (wide, high) in [
            (1280.0, 720.0),
            (2560.0, 1440.0),
            (760.0, 500.0),
            (640.0, 360.0),
            (384.0, 700.0),
            (300.0, 640.0),
        ] {
            let mut page = Page::new(&catalog, &bag(1000, &carried), "");
            page.size = vec2(wide, high);
            page.assert_nothing_overlaps();
        }
    }

    #[test]
    fn everything_without_limit_can_be_crafted_once() {
        let catalog = catalog();
        let mut page = Page::new(&catalog, &Inventory::endless(&catalog), "glass");
        page.click("Craft 4");
        let recipe = number(&catalog, "glass");
        assert_eq!(page.menu().take_craft(), Some(Craft { recipe, times: 1 }));
        let texts = page.texts();
        let has = |text: &str| texts.iter().any(|(shown, _)| shown == text);
        assert!(has("Every item, without limit") && has("∞"), "{texts:?}");
        assert_eq!(
            texts
                .iter()
                .filter(|(text, _)| text.starts_with("Craft "))
                .count(),
            1
        );
        // The sign is in the font.
        let font = FontId::proportional(16.0);
        assert!(page.context.fonts_mut(|fonts| fonts.has_glyph(&font, '∞')));
    }

    #[test]
    fn large_numbers_are_easy_to_read() {
        let texts = [0, 999, 1000, 1_234_567, u32::MAX].map(thousands);
        let expected = ["0", "999", "1,000", "1,234,567", "4,294,967,295"];
        assert_eq!(texts, expected);
    }
}
