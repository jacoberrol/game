//! The page of a storage block: what the player carries next to what is stored, and buttons that
//! move items between them.

use egui::{Align2, Id, Painter, Pos2, Rect, Shape, Stroke, Ui, Vec2, pos2, vec2};
use game_core::catalog::Catalog;
use game_core::inventory::Inventory;

use crate::hud::Slot;
use crate::icons::Icons;
use crate::menu::{
    MISSING, PALE_INK, draw_fold, draw_page, plain, press, scroll, show_picture, strong, thousands,
    total_text, width, write,
};
use crate::overlay::INK;

/// Sizes in points.
const ROW: f32 = 50.0;
/// In a small window.
const LOW_ROW: f32 = 42.0;
const PICTURE: f32 = 38.0;
const BUTTON_HEIGHT: f32 = 32.0;
/// How wide the buttons for 1, 10 and all are.
const BUTTONS: [f32; 3] = [40.0, 48.0, 66.0];
const GAP: f32 = 7.0;
const ALL_BUTTONS: f32 = BUTTONS[0] + BUTTONS[1] + BUTTONS[2] + 2.0 * GAP;
/// Room for the uneven edges of buttons at the start of a list.
const EDGE: f32 = 2.0;
/// Between a list and its bar for scrolling.
const BESIDE: f32 = 4.0;

pub struct StoragePage {
    texture: egui::TextureId,
    carried: Side,
    stored: Side,
}

/// One of the two places that items move between.
struct Side {
    title: String,
    total: String,
    is_full: bool,
    slots: Vec<Slot>,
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
        name: &str,
        carried: &Inventory,
        stored: &Inventory,
    ) -> Self {
        let room = |inventory: &Inventory| inventory.limit().saturating_sub(inventory.total());
        let side = |title: &str, inventory: &Inventory, other: &Inventory| Side {
            title: title.to_owned(),
            total: total_text(inventory),
            is_full: room(inventory) == 0,
            slots: (catalog.items().iter())
                .filter(|item| inventory.count(&item.id) > 0)
                .filter_map(|item| {
                    Some(Slot {
                        name: item.name.clone(),
                        count: inventory.count(&item.id),
                        picture: icons.part(&item.id)?,
                    })
                })
                .collect(),
            room: room(other),
        };
        Self {
            texture: icons.texture,
            carried: side("Inventory", carried, stored),
            stored: side(name, stored, carried),
        }
    }
}

/// Draws the page over everything.
pub fn draw(ui: &mut Ui, screen: Rect, page: &StoragePage) {
    let (inner, list_end, is_wide) = draw_page(ui, screen);
    let (put, take) = ("Put in", "Take out");
    let flow = |text, direction, buttons_first| Flow {
        text,
        direction,
        buttons_first,
        is_low: !is_wide,
    };
    // The buttons are next to the other side, and their arrows point there.
    if is_wide {
        let middle = inner.center().x;
        draw_fold(ui.painter(), middle, inner);
        let left = inner.with_max_x(middle - 18.0).with_max_y(list_end);
        let right = inner.with_min_x(middle + 18.0).with_max_y(list_end);
        draw_side(ui, left, page, &page.carried, flow(put, Vec2::RIGHT, false));
        draw_side(ui, right, page, &page.stored, flow(take, Vec2::LEFT, true));
    } else {
        let middle = inner.center().y;
        let top = inner.with_max_y(middle - 4.0);
        let bottom = inner.with_min_y(middle + 4.0).with_max_y(list_end);
        draw_side(ui, top, page, &page.carried, flow(put, Vec2::DOWN, false));
        draw_side(ui, bottom, page, &page.stored, flow(take, Vec2::UP, false));
    }
}

fn draw_side(ui: &mut Ui, area: Rect, page: &StoragePage, side: &Side, flow: Flow) {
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
    let end = write(&painter, at, &side.title, strong(size), items.width());
    let left = if flow.is_low { end + 12.0 } else { at.x };
    let at = pos2(left, top + total_y);
    write(&painter, at, &side.total, style, items.right() - left);

    if !side.slots.is_empty() {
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
    scroll(ui, area.with_min_y(top + header), &side.title, |ui| {
        for (index, slot) in (0..).zip(&side.slots) {
            let (_, row) = ui.allocate_space(vec2(ui.available_width(), height));
            let row = row.with_max_x(content.right());
            draw_row(ui, row, page.texture, slot, side.room, flow, index);
        }
        if side.slots.is_empty() {
            let (_, row) = ui.allocate_space(vec2(ui.available_width(), ROW));
            let at = pos2(items.left(), row.center().y);
            let style = plain(16.0).colored(PALE_INK);
            write(ui.painter(), at, "Empty", style, items.width());
        }
    });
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

fn draw_row(
    ui: &mut Ui,
    row: Rect,
    texture: egui::TextureId,
    slot: &Slot,
    room: u32,
    flow: Flow,
    index: u32,
) {
    let (item, buttons) = split(row, flow);
    let painter = ui.painter().clone();
    let picture = Align2::LEFT_CENTER.anchor_size(item.left_center(), Vec2::splat(PICTURE));
    show_picture(&painter, texture, slot, picture, 1.0);
    let at = pos2(picture.right() + 8.0, row.center().y);
    let wide = item.right() - at.x;
    write(&painter, at - vec2(0.0, 9.0), &slot.name, plain(16.0), wide);
    let count = thousands(slot.count);
    write(&painter, at + vec2(0.0, 10.0), &count, strong(16.0), wide);

    let most = slot.count.min(room);
    let all = if most == slot.count || most == 0 {
        "All".to_owned()
    } else {
        thousands(most)
    };
    let mut left = buttons.left();
    let amounts = [(1, "1".to_owned()), (10, "10".to_owned()), (most, all)];
    for ((amount, text), wide) in amounts.into_iter().zip(BUTTONS) {
        let at = pos2(left, row.center().y);
        let rect = Align2::LEFT_CENTER.anchor_size(at, vec2(wide, BUTTON_HEIGHT));
        left += wide + GAP;
        let id = Id::unique((flow.text, index, left as u32));
        let is_possible = amount > 0 && amount <= most;
        draw_button(ui, rect, id, &text, flow.direction, is_possible, index);
    }
}

/// Draws a button with an amount and a small arrow. What is not possible is only faint text.
fn draw_button(
    ui: &mut Ui,
    rect: Rect,
    id: Id,
    text: &str,
    direction: Vec2,
    is_possible: bool,
    seed: u32,
) {
    let (rect, color) = if is_possible {
        (press(ui, rect, id, seed, false).0, INK)
    } else {
        (rect, PALE_INK.gamma_multiply(0.5))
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
