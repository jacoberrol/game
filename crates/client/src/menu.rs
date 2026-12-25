//! The menu for crafting: one page with what the player carries and what can be made from it.

use std::num::NonZeroU32;

use egui::ecolor::gamma_u8_from_linear_f32;
use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Align2, Color32, CursorIcon, FontId, Galley, Id, Mesh, Painter, Pos2, Rect, Rgba, ScrollArea,
    Sense, Shape, Stroke, TextEdit, Ui, UiBuilder, Vec2, Visuals, pos2, vec2,
};
use game_core::catalog::{Catalog, Recipe};
use game_core::inventory::{Inventory, InventoryError};
use game_proto::Craft;

use crate::hud::{CHOSEN, Slot, WORN, bold_width, paper};
use crate::icons::Icons;
use crate::overlay::{INK, PAPER};

/// Behind what can be made now.
const READY: Color32 = Color32::from_rgb(255, 230, 172);
/// For text that matters less.
pub const PALE_INK: Color32 = Color32::from_rgb(118, 97, 98);
/// For what is missing.
pub const MISSING: Color32 = Color32::from_rgb(168, 58, 38);

/// Sizes in points.
const LARGEST: Vec2 = vec2(940.0, 640.0);
const PICTURE: f32 = 46.0;
const SMALL_PICTURE: f32 = 22.0;
/// The part of a wide page for what the player carries.
const CARRIED_WIDTH: f32 = 220.0;
/// With less room than this, what the player carries is above the recipes.
const WIDE: f32 = 700.0;
const LINE: f32 = 25.0;
const BUTTON_HEIGHT: f32 = 34.0;
/// With less room than this for costs next to the buttons, the buttons are below.
const LEAST_COSTS: f32 = 130.0;
/// Free space after the end of a list.
const AFTER_LIST: f32 = 16.0;
/// How much of a list fades out where it goes on.
const FADE: f32 = 26.0;
const HIDDEN: f32 = 7.0;

const FULL: &str = "Inventory full";

pub struct Menu {
    texture: egui::TextureId,
    /// What everything else here was made from.
    inventory: Inventory,
    carried: Vec<Slot>,
    /// By category.
    groups: Vec<(String, Vec<Entry>)>,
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
        let slot = |id: &str, count| {
            Some(Slot {
                name: catalog.item(id)?.name.clone(),
                count,
                picture: icons.part(id)?,
            })
        };
        let carried = (catalog.items().iter())
            .filter(|item| inventory.count(&item.id) > 0)
            .filter_map(|item| slot(&item.id, inventory.count(&item.id)));

        let mut groups: Vec<(String, Vec<Entry>)> = Vec::new();
        for item in catalog.items() {
            if !(groups.iter()).any(|(category, _)| *category == item.category) {
                groups.push((item.category.clone(), Vec::new()));
            }
        }
        for (index, recipe) in (0..).zip(catalog.recipes()) {
            let output = &recipe.output;
            let Some(item) = catalog.item(&output.item).filter(|item| !item.retired) else {
                continue;
            };
            // In the order of the items, like what the player carries.
            let inputs =
                (catalog.items().iter()).filter_map(|item| recipe.inputs.get_key_value(&item.id));
            let costs = inputs.filter_map(|(id, count)| {
                Some(Cost {
                    needed: slot(id, count.get())?,
                    has: inventory.count(id),
                })
            });
            let (offers, lacks_room) = offers(catalog, recipe, inventory);
            let entry = slot(&item.id, output.count.get()).map(|made| Entry {
                recipe: index,
                made,
                costs: costs.collect(),
                offers,
                lacks_room,
            });
            let group = groups.iter_mut().find(|(name, _)| *name == item.category);
            if let (Some((_, entries)), Some(entry)) = (group, entry) {
                entries.push(entry);
            }
        }
        Self {
            texture: icons.texture,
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
            let craft = self.craft.take();
            *self = Self::new(icons, catalog, inventory, std::mem::take(&mut self.search));
            self.craft = craft;
        }
    }

    /// What the player chose to make since the last time.
    pub fn take_craft(&mut self) -> Option<Craft> {
        self.craft.take()
    }
}

/// Whether keys write into the search field.
pub fn is_typing(context: &egui::Context) -> bool {
    context.memory(|memory| memory.has_focus(search_field()))
}

/// The same in all pages.
pub fn search_field() -> Id {
    Id::unique("search")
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

/// Draws an empty page over everything. Returns the room inside, where lists end, and whether
/// the page is wide enough for two parts next to each other.
pub fn draw_page(ui: &mut Ui, screen: Rect) -> (Rect, f32, bool) {
    let painter = ui.painter();
    painter.rect_filled(screen, 0.0, INK.gamma_multiply(0.45));
    let around = if screen.size().min_elem() < 480.0 {
        10.0
    } else {
        26.0
    };
    let size = LARGEST.min(screen.size() - Vec2::splat(2.0 * around));
    let page = Align2::CENTER_CENTER.align_size_within_rect(size, screen);
    let shadow = page.translate(vec2(0.0, 5.0)).expand(1.0);
    painter.rect_filled(shadow, 21.0, INK.gamma_multiply(0.35));
    paper(painter, page, 20.0, PAPER, 2.8, 1);

    *ui.visuals_mut() = visuals();
    ui.spacing_mut().item_spacing = Vec2::ZERO;
    let is_wide = size.x >= WIDE;
    let inner = page.shrink2(vec2(if is_wide { 26.0 } else { 16.0 }, 16.0));
    // Lists go on to the edge of the page, but not over its line.
    (inner, page.bottom() - 3.0, is_wide)
}

/// Draws the line between two parts of a page.
pub fn draw_fold(painter: &Painter, x: f32, inner: Rect) {
    let points = (0..=60).map(|step| {
        let y = egui::lerp(inner.top() + 6.0..=inner.bottom() - 6.0, step as f32 / 60.0);
        pos2(x + (y * 0.05).sin() + (y * 0.021).sin(), y)
    });
    painter.add(Shape::line(points.collect(), faint_line()));
}

fn visuals() -> Visuals {
    let mut visuals = Visuals::light();
    visuals.override_text_color = Some(INK);
    visuals.panel_fill = PAPER;
    visuals.window_fill = PAPER;
    visuals.selection.bg_fill = CHOSEN;
    visuals.selection.stroke = Stroke::new(1.0, INK);
    visuals.text_cursor.stroke = Stroke::new(2.0, INK);
    // The bar for scrolling, which has nothing behind it.
    visuals.extreme_bg_color = Color32::TRANSPARENT;
    for (widget, color) in [
        (&mut visuals.widgets.inactive, INK.gamma_multiply(0.45)),
        (&mut visuals.widgets.hovered, INK.gamma_multiply(0.65)),
        (&mut visuals.widgets.active, INK),
    ] {
        widget.bg_fill = color;
        widget.fg_stroke.color = color;
    }
    visuals
}

pub fn faint_line() -> Stroke {
    Stroke::new(1.5, INK.gamma_multiply(0.35))
}

/// Draws the title with a note and the search field, and returns where the room below them starts.
pub fn draw_header(ui: &mut Ui, area: Rect, title: &str, note: &str, search: &mut String) -> f32 {
    let is_narrow = area.width() < 330.0;
    let size = vec2(if is_narrow { area.width() } else { 200.0 }, 32.0);
    let down = vec2(0.0, if is_narrow { 36.0 } else { 0.0 });
    let field = Align2::RIGHT_TOP.anchor_size(area.right_top() + down, size);
    let mut at = area.left_top() + vec2(0.0, 17.0);
    at.x = write(ui.painter(), at, title, strong(22.0), area.width()) + 14.0;
    let end = if is_narrow {
        area.right()
    } else {
        field.left() - 14.0
    };
    let style = plain(14.0).colored(PALE_INK);
    if width(ui.painter(), note, style) <= end - at.x {
        write(
            ui.painter(),
            at + vec2(0.0, 2.0),
            note,
            style,
            f32::INFINITY,
        );
    }
    paper(ui.painter(), field, 12.0, WORN, 1.6, 7);

    let glass = field.left_center() + vec2(17.0, -1.5);
    let line = Stroke::new(2.0, PALE_INK);
    ui.painter().circle_stroke(glass, 5.0, line);
    let handle = [glass + Vec2::splat(3.8), glass + Vec2::splat(8.5)];
    ui.painter().line_segment(handle, line);

    let text = Rect::from_min_max(field.min + vec2(33.0, 5.0), field.max - vec2(10.0, 4.0));
    let hint = egui::RichText::new("Search").color(PALE_INK);
    let edit = TextEdit::singleline(search)
        .id(search_field())
        .frame(egui::Frame::NONE)
        .margin(egui::Margin::ZERO)
        .font(FontId::proportional(16.0))
        .align(Align2::LEFT_CENTER)
        .hint_text(hint);
    ui.put(text, edit);
    field.bottom() + 8.0
}

/// Shows something in a place that may be too small for it.
pub fn scroll<R>(ui: &mut Ui, area: Rect, name: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let builder = UiBuilder::new().max_rect(area);
    let scope = ui.scope_builder(builder, |ui| {
        let style = &mut ui.spacing_mut().scroll;
        *style = egui::style::ScrollStyle::solid();
        style.bar_width = 6.0;
        style.bar_inner_margin = 8.0;
        let area = ScrollArea::vertical().id_salt(name).auto_shrink(false);
        let shown = area.show(ui, |ui| {
            let result = add(ui);
            ui.add_space(AFTER_LIST);
            result
        });
        let (rect, above) = (shown.inner_rect, shown.state.clamped_offset().y);
        if above > 0.5 {
            fade(ui.painter(), rect.top(), 1.0, rect);
        }
        if shown.content_size.y - above > rect.height() + 0.5 {
            fade(ui.painter(), rect.bottom(), -1.0, rect);
        }
        shown.inner
    });
    scope.inner
}

/// Lets what is in `area` disappear behind paper towards its edge at `end`. The area is `inward`
/// from there, which is 1 or -1.
fn fade(painter: &Painter, end: f32, inward: f32, area: Rect) {
    const STEPS: u32 = 16;
    let paper = Rgba::from(PAPER);
    let mut mesh = Mesh::default();
    // The last bit is only paper, and a little longer because pixels are rounded, so that no
    // piece of a letter is left at the edge.
    for step in 0..=STEPS + 1 {
        // In small steps at first, where the mix would be too dark between them.
        let part = (step as f32 / STEPS as f32).min(1.0).powi(2);
        // The graphics card mixes linear colors. The usual colors of egui would look gray here.
        let [r, g, b] = [paper.r(), paper.g(), paper.b()]
            .map(|channel| gamma_u8_from_linear_f32(channel * part));
        let color = Color32::from_rgba_premultiplied(r, g, b, (part * 255.0) as u8);
        let away = if step > STEPS {
            -1.0
        } else {
            HIDDEN + FADE * (1.0 - part)
        };
        let y = end + inward * away;
        mesh.colored_vertex(pos2(area.left(), y), color);
        mesh.colored_vertex(pos2(area.right(), y), color);
        if step > 0 {
            let last = 2 * step + 1;
            mesh.add_triangle(last - 3, last - 2, last - 1);
            mesh.add_triangle(last - 2, last - 1, last);
        }
    }
    painter.add(mesh);
}

pub fn total_text(inventory: &Inventory) -> String {
    if inventory.is_endless() {
        return "Every item, without limit".to_owned();
    }
    let [total, limit] = [inventory.total(), inventory.limit()].map(thousands);
    format!("{total} / {limit} items")
}

/// A count of items, or a sign for no end.
pub fn amount(count: u32) -> String {
    if count == Inventory::ENDLESS {
        "∞".to_owned()
    } else {
        thousands(count)
    }
}

/// `1234567` becomes `1,234,567`.
pub fn thousands(number: u32) -> String {
    let digits = number.to_string();
    let mut text = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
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
            show_picture(ui.painter(), menu.texture, slot, picture, 1.0);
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
        draw_items(&painter, menu.texture, &texts, place.min, row.width());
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

fn draw_items(
    painter: &Painter,
    texture: egui::TextureId,
    items: &[ItemText],
    corner: Pos2,
    room: f32,
) {
    let places = item_places(painter, items, room);
    for ((slot, text, style), (at, wide)) in items.iter().zip(places) {
        let middle = corner + at + vec2(0.0, LINE / 2.0);
        let picture = Align2::LEFT_CENTER.anchor_size(middle, Vec2::splat(SMALL_PICTURE));
        show_picture(painter, texture, slot, picture, 1.0);
        let before = SMALL_PICTURE + 5.0;
        let start = middle + vec2(before, 0.0);
        write(painter, start, text, *style, wide - before);
    }
}

fn draw_recipes(ui: &mut Ui, menu: &Menu) -> Option<Craft> {
    let mut craft = None;
    let mut is_empty = true;
    let wanted = menu.search.trim().to_lowercase();
    let matches = |name: &str| name.to_lowercase().contains(&wanted);
    for (category, entries) in &menu.groups {
        let is_found = |entry: &&Entry| {
            matches(category)
                || matches(&entry.made.name)
                || (entry.costs.iter()).any(|cost| matches(&cost.needed.name))
        };
        let mut found = entries.iter().filter(is_found).peekable();
        if found.peek().is_none() {
            continue;
        }
        is_empty = false;
        draw_category(ui, category);
        for entry in found {
            craft = draw_entry(ui, menu.texture, entry).or(craft);
            ui.add_space(6.0);
        }
    }
    if is_empty {
        draw_no_matches(ui);
    }
    craft
}

pub fn draw_no_matches(ui: &mut Ui) {
    let (_, row) = ui.allocate_space(vec2(ui.available_width(), 60.0));
    let at = row.left_center();
    write(ui.painter(), at, "No matches", plain(16.0), row.width());
}

pub fn draw_category(ui: &mut Ui, category: &str) {
    let mut letters = category.chars();
    let first = letters.next().into_iter().flat_map(char::to_uppercase);
    let name: String = first.chain(letters).collect();
    let (_, row) = ui.allocate_space(vec2(ui.available_width(), 32.0));
    let at = row.left_center();
    let end = write(ui.painter(), at, &name, strong(17.0), row.width());
    let steps = ((row.right() - end) / 8.0) as u32;
    let points = (2..steps).map(|step| {
        let x = end + step as f32 * 8.0;
        pos2(x, row.center().y + 2.0 + (x * 0.06).sin())
    });
    let line = Shape::line(points.collect(), faint_line());
    ui.painter().add(line);
}

fn draw_entry(ui: &mut Ui, texture: egui::TextureId, entry: &Entry) -> Option<Craft> {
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
    show_picture(&painter, texture, &entry.made, picture, strength);
    let corner = place.min + vec2(start, 0.0);
    let style = if is_ready {
        strong(18.0)
    } else {
        plain(18.0).colored(PALE_INK)
    };
    let at = corner + vec2(0.0, 20.0);
    write(&painter, at, &entry.made.name, style, room);
    let at = corner + vec2(0.0, 34.0);
    draw_items(&painter, texture, &costs, at, room);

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

/// Draws a button without anything on it. Returns where it is now and whether it was clicked.
/// The `seed` is for the shape of its edge.
pub fn press(ui: &mut Ui, rect: Rect, id: Id, seed: u32, is_main: bool) -> (Rect, bool) {
    let response =
        (ui.interact(rect, id, Sense::click())).on_hover_cursor(CursorIcon::PointingHand);
    let is_pressed = response.is_pointer_button_down_on();
    let is_hovered = response.hovered() || response.has_focus();
    // Rises to the pointer, and is pushed down into the page.
    let (fill, line, up) = match (is_pressed, is_hovered, is_main) {
        (true, _, true) => (Color32::from_rgb(226, 170, 80), 2.0, -2.0),
        (true, _, false) => (Color32::from_rgb(222, 199, 160), 2.0, -2.0),
        (_, true, true) => (Color32::from_rgb(255, 222, 122), 2.8, 1.5),
        (_, true, false) => (Color32::WHITE, 2.8, 1.5),
        (_, _, true) => (CHOSEN, 2.0, 0.0),
        (_, _, false) => (PAPER, 2.0, 0.0),
    };
    let painter = ui.painter();
    if !is_pressed {
        let shadow = rect.translate(vec2(0.0, 2.0 + up)).expand(1.0);
        painter.rect_filled(shadow, 12.0, INK.gamma_multiply(0.35));
    }
    let rect = rect.translate(vec2(0.0, -up));
    paper(painter, rect, 11.0, fill, line, seed);
    (rect, response.clicked())
}

pub fn show_picture(
    painter: &Painter,
    texture: egui::TextureId,
    slot: &Slot,
    place: Rect,
    strength: f32,
) {
    let tint = Color32::WHITE.gamma_multiply(strength);
    painter.image(texture, place, slot.picture, tint);
}

/// How text looks.
#[derive(Clone, Copy)]
pub struct Style {
    size: f32,
    color: Color32,
    /// Drawn twice, like in the bar.
    strong: bool,
}

pub fn plain(size: f32) -> Style {
    Style {
        size,
        color: INK,
        strong: false,
    }
}

pub fn strong(size: f32) -> Style {
    Style {
        strong: true,
        ..plain(size)
    }
}

impl Style {
    pub fn colored(self, color: Color32) -> Self {
        Self { color, ..self }
    }
}

/// One line of text, cut off if it is wider than `room`.
fn layout(painter: &Painter, text: &str, style: Style, room: f32) -> std::sync::Arc<Galley> {
    let font = FontId::proportional(style.size);
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, style.color);
    job.wrap = TextWrapping::truncate_at_width(room.max(0.0));
    painter.layout_job(job)
}

pub fn width(painter: &Painter, text: &str, style: Style) -> f32 {
    let bold = if style.strong {
        bold_width(painter, style.size)
    } else {
        0.0
    };
    // Rounding must not cut it off where it just fits.
    layout(painter, text, style, f32::INFINITY).size().x + bold + 0.5
}

/// Writes a line that starts at the middle of its left side, and returns where it ends.
pub fn write(painter: &Painter, at: Pos2, text: &str, style: Style, room: f32) -> f32 {
    let bold = bold_width(painter, style.size);
    let room = if style.strong { room - bold } else { room };
    let galley = layout(painter, text, style, room);
    let rect = Align2::LEFT_CENTER.anchor_size(at, galley.size());
    if style.strong {
        painter.galley(rect.min + vec2(bold, 0.0), galley.clone(), style.color);
    }
    painter.galley(rect.min, galley, style.color);
    rect.right()
}

#[cfg(test)]
pub mod tests {
    use egui::{Context, Event, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton};
    use egui::{RawInput, TouchPhase};

    use super::*;
    use crate::page;
    use crate::world::tests::{ITEMS, RECIPES};

    /// A page without a window.
    pub struct Page {
        pub context: Context,
        pub size: Vec2,
        pub page: page::Page,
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
            }
        }

        pub fn menu(&mut self) -> &mut Menu {
            match &mut self.page {
                page::Page::Crafting(menu) => menu,
                _ => panic!("this is no crafting menu"),
            }
        }

        /// Draws once and returns the texts that can be seen, and where.
        pub fn draw(&mut self, events: Vec<Event>) -> Vec<(String, Rect)> {
            let screen = Rect::from_min_size(Pos2::ZERO, self.size);
            let input = RawInput {
                screen_rect: Some(screen),
                // Long enough that scrolling soon ends.
                predicted_dt: 0.1,
                events,
                ..RawInput::default()
            };
            let mut output = self.context.run_ui(input, |ui| self.page.draw(ui, screen));
            output.textures_delta.clear();
            let mut texts = Vec::new();
            for clipped in output.shapes {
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
        Catalog::parse(ITEMS, RECIPES).unwrap()
    }

    /// Where a recipe is in the catalog.
    fn number(catalog: &Catalog, output: &str) -> u32 {
        let mut recipes = catalog.recipes().iter();
        recipes
            .position(|recipe| recipe.output.item == output)
            .unwrap() as u32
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
        let mut items = "[[item]]\nid = \"mud\"\nname = \"Mud\"\ncategory = \"earth\"\n\
                         texture = \"\"\nraw = true\n"
            .to_owned();
        let mut recipes = String::new();
        for number in 0..=200 {
            items += &format!(
                "[[item]]\nid = \"thing_{number}\"\nname = \"Thing {number}\"\n\
                 category = \"things\"\ntexture = \"\"\nretired = {}\n",
                number == 0
            );
            recipes += &format!(
                "[[recipe]]\noutput = {{ item = \"thing_{number}\", count = 1 }}\n\
                 inputs = {{ mud = 1 }}\n"
            );
        }
        Catalog::parse(&items, &recipes).unwrap()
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
        let items = (ITEMS.replace("\"Wood\"", &format!("\"{long}\"")))
            .replace("\"Planks\"", &format!("\"{longer} than all other items\""));
        assert!(items.contains(long) && items.contains(longer));
        let catalog = Catalog::parse(&items, RECIPES).unwrap();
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
