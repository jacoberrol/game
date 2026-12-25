//! The page of a storage block: what the player carries next to what is stored, and buttons that
//! move items between them.

use egui::{Align2, Id, Painter, Pos2, Rect, Shape, Stroke, Ui, Vec2, pos2, vec2};
use game_core::catalog::{Catalog, ItemNumbers};
use game_core::inventory::Inventory;
use game_core::position::BlockPos;
use game_proto::MoveItems;

use crate::hud::Slot;
use crate::icons::Icons;
use crate::menu::{
    MISSING, PALE_INK, amount, draw_fold, draw_page, plain, press, scroll, show_picture, strong,
    thousands, total_text, width, write,
};
use crate::overlay::INK;
use crate::session::position;

/// Sizes in points.
const ROW: f32 = 50.0;
/// In a small window.
const LOW_ROW: f32 = 42.0;
const PICTURE: f32 = 38.0;
const BUTTON_HEIGHT: f32 = 32.0;
/// With less room than this for a name, there is no picture.
const LEAST_NAME: f32 = 40.0;
/// How wide the buttons for 1, 10 and all are.
const BUTTONS: [f32; 3] = [40.0, 48.0, 66.0];
const GAP: f32 = 7.0;
const ALL_BUTTONS: f32 = BUTTONS[0] + BUTTONS[1] + BUTTONS[2] + 2.0 * GAP;
/// Room for the uneven edges of buttons at the start of a list.
const EDGE: f32 = 2.0;
/// Between the bar for scrolling on the left and the line in the middle.
const BESIDE_FOLD: f32 = 28.0;
/// Between a list and its bar for scrolling.
const BESIDE: f32 = 4.0;

pub struct StoragePage {
    texture: egui::TextureId,
    block: BlockPos,
    carried: Side,
    stored: Side,
    /// What the player chose to move, until it is taken.
    chosen: Option<MoveItems>,
}

/// One of the two places that items move between.
struct Side {
    title: String,
    total: String,
    is_empty: bool,
    is_full: bool,
    /// With the numbers of the items.
    slots: Vec<(u16, Slot)>,
    /// How many more items the other side can hold.
    room: u32,
}

/// Where items go and how a side is laid out.
#[derive(Clone, Copy)]
struct Flow {
    /// What the buttons do.
    text: &'static str,
    direction: Vec2,
    /// The buttons are on the left of the items.
    buttons_first: bool,
    /// There is little height, so the title is only one line.
    is_low: bool,
}

impl StoragePage {
    pub fn new(
        icons: &Icons,
        catalog: &Catalog,
        numbers: &ItemNumbers,
        block: BlockPos,
        name: &str,
        carried: &Inventory,
        stored: &Inventory,
    ) -> Self {
        let side = |title: &str, inventory: &Inventory, other: &Inventory| Side {
            title: title.to_owned(),
            total: total_text(inventory),
            is_empty: inventory.total() == 0,
            is_full: inventory.room() == 0,
            slots: (catalog.items().iter())
                .filter(|item| inventory.count(&item.id) > 0)
                .filter_map(|item| {
                    let slot = Slot {
                        name: item.name.clone(),
                        count: inventory.count(&item.id),
                        picture: icons.part(&item.id)?,
                    };
                    Some((numbers.number(&item.id)?, slot))
                })
                .collect(),
            room: other.room(),
        };
        Self {
            texture: icons.texture,
            block,
            carried: side("Inventory", carried, stored),
            stored: side(name, stored, carried),
            chosen: None,
        }
    }

    /// Takes over what the player chose in the page before this one.
    pub fn keep_choice(&mut self, old: &mut Self) {
        self.chosen = old.chosen.take();
    }

    /// What the player chose to move since the last time.
    pub fn take_move(&mut self) -> Option<MoveItems> {
        self.chosen.take()
    }
}

/// Draws the page over everything.
pub fn draw(ui: &mut Ui, screen: Rect, page: &mut StoragePage) {
    let (inner, list_end, is_wide) = draw_page(ui, screen);
    let (put, take) = ("Put in", "Take out");
    let flow = |text, direction, buttons_first| Flow {
        text,
        direction,
        buttons_first,
        is_low: !is_wide && inner.height() < 480.0,
    };
    // The buttons are next to the other side, and their arrows point there.
    let (put_in, taken) = if is_wide {
        let middle = inner.center().x;
        draw_fold(ui.painter(), middle, inner);
        let left = inner.with_max_x(middle - BESIDE_FOLD).with_max_y(list_end);
        let right = inner.with_min_x(middle + 18.0).with_max_y(list_end);
        let (put, take) = (flow(put, Vec2::RIGHT, false), flow(take, Vec2::LEFT, true));
        (
            draw_side(ui, left, page.texture, &page.carried, put),
            draw_side(ui, right, page.texture, &page.stored, take),
        )
    } else {
        let middle = inner.center().y;
        let top = inner.with_max_y(middle - 4.0);
        let bottom = inner.with_min_y(middle + 4.0).with_max_y(list_end);
        let (put, take) = (flow(put, Vec2::DOWN, false), flow(take, Vec2::UP, false));
        (
            draw_side(ui, top, page.texture, &page.carried, put),
            draw_side(ui, bottom, page.texture, &page.stored, take),
        )
    };
    let chosen = [(put_in, true), (taken, false)].into_iter();
    let chosen = chosen.filter_map(|(chosen, put_in)| Some((chosen?, put_in)));
    for ((item, count), put_in) in chosen {
        page.chosen = Some(MoveItems {
            storage: Some(position(page.block)),
            item: item.into(),
            count,
            put_in,
        });
    }
}

/// Draws the items in one place, and returns the number of the item and how many of it the
/// player chose to move.
fn draw_side(
    ui: &mut Ui,
    area: Rect,
    texture: egui::TextureId,
    side: &Side,
    flow: Flow,
) -> Option<(u16, u32)> {
    let painter = ui.painter().clone();
    // The bar for scrolling is on the right of the list.
    let bar = 14.0 + BESIDE;
    let content = area.with_max_x(area.right() - bar);
    let (items, buttons) = split(content, flow);

    let top = area.top();
    let mut style = plain(14.0).colored(PALE_INK);
    if side.is_full {
        style = strong(14.0).colored(MISSING);
    }
    let (title_y, total_y, label_y, header) = if flow.is_low {
        (12.0, 13.0, 12.0, 26.0)
    } else {
        (17.0, 41.0, 39.0, 58.0)
    };
    let at = pos2(items.left(), top + title_y);
    let size = if flow.is_low { 19.0 } else { 22.0 };
    // Nothing else is in this line where the page is high enough.
    let room = if flow.is_low {
        items.width()
    } else {
        content.right() - at.x
    };
    let end = write(&painter, at, &side.title, strong(size), room);
    let left = if flow.is_low { end + 12.0 } else { at.x };
    let at = pos2(left, top + total_y);
    write(&painter, at, &side.total, style, items.right() - left);

    if !side.is_empty {
        let label = strong(16.0);
        let long = width(&painter, flow.text, label) + 28.0;
        let start = buttons.center().x - long / 2.0;
        let y = top + label_y;
        let (text_at, arrow_at) = if flow.direction == Vec2::LEFT {
            (start + 28.0, start + 9.0)
        } else {
            (start, start + long - 9.0)
        };
        write(&painter, pos2(text_at, y), flow.text, label, f32::INFINITY);
        draw_arrow(&painter, pos2(arrow_at, y), flow.direction);
    }

    let height = if flow.is_low { LOW_ROW } else { ROW };
    scroll(ui, area.with_min_y(top + header), flow.text, |ui| {
        let mut chosen = None;
        for (number, slot) in &side.slots {
            let (_, row) = ui.allocate_space(vec2(ui.available_width(), height));
            let row = row.with_max_x(content.right());
            let amount = draw_row(ui, row, texture, (*number, slot), side.room, flow);
            chosen = amount.map(|amount| (*number, amount)).or(chosen);
        }
        if side.is_empty {
            let (_, row) = ui.allocate_space(vec2(ui.available_width(), ROW));
            let at = pos2(items.left(), row.center().y);
            let style = plain(16.0).colored(PALE_INK);
            write(ui.painter(), at, "Empty", style, items.width());
        }
        chosen
    })
}

/// The parts of a row for the item and for the buttons.
fn split(row: Rect, flow: Flow) -> (Rect, Rect) {
    if flow.buttons_first {
        let (buttons, items) = row.split_left_right_at_x(row.left() + EDGE + ALL_BUTTONS);
        (
            items.with_min_x(items.left() + 12.0),
            buttons.with_min_x(row.left() + EDGE),
        )
    } else {
        let (items, buttons) = row.split_left_right_at_x(row.right() - ALL_BUTTONS);
        (items.with_max_x(items.right() - 10.0), buttons)
    }
}

/// Draws an item with its buttons, and returns how many the player chose to move.
fn draw_row(
    ui: &mut Ui,
    row: Rect,
    texture: egui::TextureId,
    (number, slot): (u16, &Slot),
    room: u32,
    flow: Flow,
) -> Option<u32> {
    let (item, buttons) = split(row, flow);
    let painter = ui.painter().clone();
    let picture = Align2::LEFT_CENTER.anchor_size(item.left_center(), Vec2::splat(PICTURE));
    let mut at = pos2(picture.right() + 8.0, row.center().y);
    if item.right() - at.x < LEAST_NAME {
        at.x = item.left();
    } else {
        show_picture(&painter, texture, slot, picture, 1.0);
    }
    let wide = item.right() - at.x;
    write(&painter, at - vec2(0.0, 9.0), &slot.name, plain(16.0), wide);
    let count = amount(slot.count);
    write(&painter, at + vec2(0.0, 10.0), &count, strong(16.0), wide);

    let most = slot.count.min(room);
    let all = if most == slot.count || most == 0 {
        "All".to_owned()
    } else {
        thousands(most)
    };
    let mut left = buttons.left();
    let mut chosen = None;
    let amounts = [(1, "1".to_owned()), (10, "10".to_owned()), (most, all)];
    for (index, ((amount, text), wide)) in amounts.into_iter().zip(BUTTONS).enumerate() {
        let at = pos2(left, row.center().y);
        let rect = Align2::LEFT_CENTER.anchor_size(at, vec2(wide, BUTTON_HEIGHT));
        left += wide + GAP;
        // With the item, so that a click is never for another one that has moved here.
        let id = Id::unique((flow.text, number, index));
        let is_possible = amount > 0 && amount <= most;
        let seed = number.into();
        if draw_button(ui, rect, id, &text, flow.direction, is_possible, seed) {
            chosen = Some(amount);
        }
    }
    chosen
}

/// Draws a button with an amount and a small arrow, and returns whether it was clicked. What is
/// not possible is only faint text.
fn draw_button(
    ui: &mut Ui,
    rect: Rect,
    id: Id,
    text: &str,
    direction: Vec2,
    is_possible: bool,
    seed: u32,
) -> bool {
    let ((rect, is_clicked), color) = if is_possible {
        (press(ui, rect, id, seed, false), INK)
    } else {
        ((rect, false), PALE_INK.gamma_multiply(0.5))
    };
    let painter = ui.painter();
    let style = strong(15.0).colored(color);
    let long = width(painter, text, style) + 13.0;
    let start = rect.center().x - long / 2.0;
    let (text_at, tip_at) = if direction == Vec2::LEFT {
        (start + 13.0, start + 3.0)
    } else {
        (start, start + long - 3.0)
    };
    let y = rect.center().y;
    write(painter, pos2(text_at, y), text, style, f32::INFINITY);
    draw_tip(
        painter,
        pos2(tip_at, y),
        direction,
        4.0,
        Stroke::new(2.0, color),
    );
    is_clicked
}

/// An arrow around this place.
fn draw_arrow(painter: &Painter, center: Pos2, direction: Vec2) {
    let line = Stroke::new(2.5, INK);
    let end = center + direction * 8.0;
    painter.line_segment([center - direction * 8.0, end], line);
    draw_tip(painter, end - direction * 2.5, direction, 5.0, line);
}

/// The tip of an arrow around this place.
fn draw_tip(painter: &Painter, center: Pos2, direction: Vec2, size: f32, line: Stroke) {
    let side = direction.rot90() * size;
    let back = center - direction * size / 2.0;
    let points = vec![back + side, center + direction * size / 2.0, back - side];
    painter.add(Shape::line(points, line));
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::menu::tests::Page;
    use crate::page;
    use crate::world::tests::{ITEMS, RECIPES};

    /// Clicks a button of an item: on the left or upper side, which puts it in, or on the other.
    pub fn click(page: &mut Page, put_in: bool, item: &str, button: &str) {
        let at = find_button(page, put_in, item, button);
        page.click_at(at);
    }

    fn find_button(page: &mut Page, put_in: bool, item: &str, button: &str) -> Pos2 {
        let texts = page.texts();
        let middle = page.size.x / 2.0;
        let find = |text: &str, y: Option<f32>| {
            let found = texts.iter().find(|(shown, at)| {
                shown == text
                    && (at.center().x < middle) == put_in
                    && y.is_none_or(|y| (at.center().y - y).abs() < 15.0)
            });
            let (_, at) = found.unwrap_or_else(|| panic!("no {text}: {texts:?}"));
            at.center()
        };
        let row = find(item, None).y;
        find(button, Some(row))
    }

    fn block() -> BlockPos {
        BlockPos::new(1, 2, 3).unwrap()
    }

    fn page(catalog: &Catalog, carried: &[(&str, u32)], stored: &[(&str, u32)]) -> Page {
        let bag = |limit, items: &[(&str, u32)]| {
            let items = items.iter().map(|&(id, count)| (id.to_owned(), count));
            Inventory::with_items(limit, items).unwrap()
        };
        let mut numbers = ItemNumbers::default();
        numbers.extend(catalog).unwrap();
        Page::of(page::Page::Storage(StoragePage::new(
            &Icons::not_drawn(catalog),
            catalog,
            &numbers,
            block(),
            "Chest",
            &bag(1000, carried),
            &bag(5000, stored),
        )))
    }

    fn take_move(page: &mut Page) -> Option<(u32, u32, bool)> {
        let page::Page::Storage(storage) = &mut page.page else {
            panic!("this is a storage");
        };
        let items = storage.take_move()?;
        assert_eq!(items.storage, Some(position(block())));
        Some((items.item, items.count, items.put_in))
    }

    #[test]
    fn a_click_moves_1_or_10_or_all_that_fits() {
        let catalog = Catalog::parse(ITEMS, RECIPES).unwrap();
        let mut numbers = ItemNumbers::default();
        numbers.extend(&catalog).unwrap();
        let [wood, coal] = ["wood", "coal"].map(|id| u32::from(numbers.number(id).unwrap()));
        let mut page = page(
            &catalog,
            &[("wood", 34), ("coal", 9)],
            &[("wood", 4000), ("coal", 988)],
        );
        let shown: Vec<_> = page.texts().into_iter().map(|(text, _)| text).collect();
        for text in [
            "Inventory",
            "43 / 1,000 items",
            "Chest",
            "4,988 / 5,000 items",
        ] {
            assert!(shown.iter().any(|shown| shown == text), "{shown:?}");
        }
        for (put_in, name, button, expected) in [
            (true, "Wood", "1", Some((wood, 1))),
            (true, "Wood", "10", Some((wood, 10))),
            (true, "Wood", "12", Some((wood, 12))),
            (true, "Coal", "1", Some((coal, 1))),
            // It is there, but only faintly.
            (true, "Coal", "10", None),
            (true, "Coal", "All", Some((coal, 9))),
            (false, "Wood", "1", Some((wood, 1))),
            (false, "Wood", "10", Some((wood, 10))),
            (false, "Wood", "957", Some((wood, 957))),
            (false, "Coal", "957", Some((coal, 957))),
        ] {
            click(&mut page, put_in, name, button);
            let expected = expected.map(|(item, count)| (item, count, put_in));
            assert_eq!(take_move(&mut page), expected, "{name} {button}");
            assert_eq!(take_move(&mut page), None);
        }
    }

    #[test]
    fn a_click_is_never_for_an_item_that_has_just_moved_there() {
        let catalog = Catalog::parse(ITEMS, RECIPES).unwrap();
        let mut shown = page(&catalog, &[("wood", 1), ("stone", 9)], &[]);
        let at = find_button(&mut shown, true, "Wood", "1");
        shown.button(at, true);
        // Before the button is released, the wood runs out.
        shown.page = page(&catalog, &[("stone", 9)], &[]).page;
        assert_eq!(find_button(&mut shown, true, "Stone", "1"), at);
        shown.button(at, false);
        assert_eq!(take_move(&mut shown), None);
        shown.click_at(at);
        assert!(take_move(&mut shown).is_some());
    }

    #[test]
    fn a_full_side_takes_nothing_and_an_empty_one_says_so() {
        let catalog = Catalog::parse(ITEMS, RECIPES).unwrap();
        let mut full = page(&catalog, &[("wood", 1000)], &[("coal", 5000)]);
        for (put_in, name) in [(true, "Wood"), (false, "Coal")] {
            for button in ["1", "10", "All"] {
                click(&mut full, put_in, name, button);
                assert_eq!(take_move(&mut full), None, "{name} {button}");
            }
        }
        let count = |page: &mut Page| {
            let texts = page.texts();
            texts.iter().filter(|(text, _)| text == "Empty").count()
        };
        assert_eq!(count(&mut full), 0);
        assert_eq!(count(&mut page(&catalog, &[("wood", 1)], &[])), 1);
        assert_eq!(count(&mut page(&catalog, &[], &[])), 2);
    }

    #[test]
    fn nothing_overlaps_in_windows_of_all_sizes() {
        let long = "Wood that has a much longer name than all other items";
        let items = ITEMS.replace("\"Wood\"", &format!("\"{long}\""));
        assert!(items.contains(long));
        let catalog = Catalog::parse(&items, RECIPES).unwrap();
        let carried = ["wood", "stone", "ore", "fiber", "coal"].map(|id| (id, 40));
        let stored = ["wood", "stone_brick", "metal_block", "coal"].map(|id| (id, 1240));
        for (wide, high) in [
            (1280.0, 720.0),
            (2560.0, 1440.0),
            (760.0, 500.0),
            (640.0, 360.0),
            (384.0, 700.0),
            (300.0, 640.0),
        ] {
            let mut page = page(&catalog, &carried, &stored);
            page.size = vec2(wide, high);
            page.assert_nothing_overlaps();
        }
    }
}
