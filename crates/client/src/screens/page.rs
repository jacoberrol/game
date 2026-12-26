//! What all pages over the view have in common, such as the crafting menu, the inventory and
//! storages: how they open, close and follow the game, and the parts that they are drawn from.

use std::time::Instant;

use egui::ecolor::gamma_u8_from_linear_f32;
use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Align2, Color32, Context, CursorIcon, FontId, Galley, Id, Mesh, Painter, Pos2, Rect, Rgba,
    ScrollArea, Sense, Shape, Stroke, TextEdit, Ui, UiBuilder, Vec2, Visuals, pos2, vec2,
};
use game_core::catalog::Item;
use game_core::inventory::Inventory;

use crate::control::Controls;
use crate::game::bar::Bar;
use crate::game::session::{Game, Hands, StorageUse};
use crate::screens::hud::{CHOSEN, WORN, bold_width, paper};
use crate::screens::icons::Icons;
use crate::screens::inventory::{self, InventoryPage};
use crate::screens::land::{self, LandPage};
use crate::screens::map::Map;
use crate::screens::menu::{self, Menu};
use crate::screens::overlay::{INK, PAPER};
use crate::screens::storage::{self, StoragePage};

/// For text that matters less.
pub const PALE_INK: Color32 = Color32::from_rgb(118, 97, 98);
/// For what is missing.
pub const MISSING: Color32 = Color32::from_rgb(168, 58, 38);

/// Sizes in points.
const LARGEST: Vec2 = vec2(940.0, 640.0);
/// With less room than this, the parts of a page are not next to each other.
const WIDE: f32 = 700.0;
/// Free space after the end of a list.
const AFTER_LIST: f32 = 16.0;
/// How much of a list fades out where it goes on.
const FADE: f32 = 26.0;
const HIDDEN: f32 = 7.0;

/// What a page shows, by category.
pub type Groups<T> = Vec<(String, Vec<T>)>;

pub enum Page {
    Crafting(Menu),
    Inventory(Box<InventoryPage>),
    Storage(StoragePage),
    Land(Box<LandPage>),
}

/// What the keys are for while a page is open. All but `Typing` have a key in the window that
/// opens and closes the page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PageKeys {
    /// They write into a field.
    Typing,
    Inventory,
    Land,
    /// For whatever is in front of the player, or otherwise for crafting.
    Other,
}

/// What [`follow`] did. The mouse has to follow that.
#[derive(Debug, PartialEq, Eq)]
pub enum Change {
    Nothing,
    Opened,
    Closed,
}

impl Page {
    /// The page that a key opens.
    pub fn new(keys: PageKeys, game: &Game, icons: &Icons, bar: &Bar) -> Self {
        let (catalog, inventory) = (&game.catalog, &game.inventory);
        match keys {
            PageKeys::Inventory => {
                Self::Inventory(Box::new(InventoryPage::new(icons, catalog, inventory, bar)))
            }
            PageKeys::Land => Self::Land(Box::new(LandPage::new(game))),
            _ => Self::Crafting(Menu::new(icons, catalog, inventory, String::new())),
        }
    }

    /// Starts again in a new game, where items, recipes and pictures can be others. Only the
    /// search stays.
    pub fn restart(&mut self, game: &Game, icons: &Icons, bar: &Bar) {
        let (catalog, inventory) = (&game.catalog, &game.inventory);
        match self {
            Self::Crafting(menu) => {
                let search = std::mem::take(&mut menu.search);
                *menu = Menu::new(icons, catalog, inventory, search);
            }
            Self::Inventory(page) => {
                let search = std::mem::take(&mut page.search);
                **page = InventoryPage::new(icons, catalog, inventory, bar);
                page.search = search;
            }
            // It closes, or follows the game anyway.
            Self::Storage(_) => {}
            Self::Land(page) => **page = LandPage::new(game),
        }
    }

    pub fn keys(&self, context: &Context) -> PageKeys {
        match self {
            Self::Storage(_) => PageKeys::Other,
            _ if is_typing(context) => PageKeys::Typing,
            Self::Inventory(_) => PageKeys::Inventory,
            Self::Land(_) => PageKeys::Land,
            Self::Crafting(_) => PageKeys::Other,
        }
    }

    /// The page for land is drawn around the map.
    pub fn draw(&mut self, ui: &mut Ui, screen: Rect, map: &mut Map) {
        match self {
            Self::Crafting(menu) => menu::draw(ui, screen, menu),
            Self::Inventory(page) => inventory::draw(ui, screen, page),
            Self::Storage(page) => storage::draw(ui, screen, page),
            Self::Land(page) => land::draw(ui, screen, page, map),
        }
    }

    /// Hands over what the player chose since the last time.
    pub fn choose(&mut self, hands: &mut Hands) {
        match self {
            Self::Crafting(menu) => hands.craft = menu.take_craft().or(hands.craft),
            Self::Storage(page) => {
                hands.storage = page.take_move().map(StorageUse::Move).or(hands.storage);
            }
            Self::Land(page) => hands.land = page.take_choice().or(hands.land),
            Self::Inventory(_) => {}
        }
    }
}

/// Opens a page. The player stops, because the keys are for the page now.
pub fn open(page: &mut Option<Page>, new: Page, controls: &mut Controls) {
    *page = Some(new);
    controls.release();
}

/// Shows what the player carries now, does to the bar what the player chose, and opens and closes
/// the page of a storage when the server says so.
pub fn follow(
    page: &mut Option<Page>,
    game: &mut Game,
    icons: &Icons,
    bar: &mut Bar,
    controls: &mut Controls,
) -> Change {
    match page {
        Some(Page::Crafting(menu)) => menu.follow(icons, &game.catalog, &game.inventory),
        Some(Page::Inventory(page)) => {
            page.change(bar);
            page.follow(icons, &game.catalog, &game.inventory, bar);
        }
        Some(Page::Land(page)) => page.follow(game, Instant::now()),
        Some(Page::Storage(_)) | None => {
            let Some((block, name, stored)) = game.storage() else {
                return match page.take() {
                    Some(_) => Change::Closed,
                    None => Change::Nothing,
                };
            };
            let (catalog, numbers, carried) = (&game.catalog, &game.numbers, &game.inventory);
            let mut new = StoragePage::new(icons, catalog, numbers, block, name, carried, stored);
            if let Some(Page::Storage(old)) = page {
                new.chosen = old.take_move();
                *old = new;
                return Change::Nothing;
            }
            open(page, Page::Storage(new), controls);
            return Change::Opened;
        }
    }
    // The player no longer waits for it.
    game.close_storage();
    Change::Nothing
}

/// Whether keys write into the search field.
pub fn is_typing(context: &Context) -> bool {
    context.memory(|memory| memory.has_focus(search_field()))
}

/// The same in all pages.
pub fn search_field() -> Id {
    Id::unique("search")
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
    let is_wide = size.x >= WIDE;
    let inner = draw_sheet(ui, page, vec2(if is_wide { 26.0 } else { 16.0 }, 16.0));
    // Lists go on to the edge of the page, but not over its line.
    (inner, page.bottom() - 3.0, is_wide)
}

/// Draws a sheet of paper to write on, and returns the room inside its margins.
pub fn draw_sheet(ui: &mut Ui, sheet: Rect, margin: Vec2) -> Rect {
    let painter = ui.painter();
    let shadow = sheet.translate(vec2(0.0, 5.0)).expand(1.0);
    painter.rect_filled(shadow, 21.0, INK.gamma_multiply(0.35));
    paper(painter, sheet, 20.0, PAPER, 2.8, 1);
    *ui.visuals_mut() = visuals();
    ui.spacing_mut().item_spacing = Vec2::ZERO;
    sheet.shrink2(margin)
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

fn faint_line() -> Stroke {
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
    ui.put(text, text_field(search, search_field()).hint_text(hint));
    field.bottom() + 8.0
}

/// One line to write into, without anything around it.
pub fn text_field(text: &mut String, id: Id) -> TextEdit<'_> {
    TextEdit::singleline(text)
        .id(id)
        .frame(egui::Frame::NONE)
        .margin(egui::Margin::ZERO)
        .font(FontId::proportional(16.0))
        .align(Align2::LEFT_CENTER)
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

/// Collects what a page shows by the category of the items, in the order in which they come.
pub fn group<'a, T>(entries: impl Iterator<Item = (&'a Item, T)>) -> Groups<T> {
    let mut groups: Groups<T> = Vec::new();
    for (Item { category, .. }, entry) in entries {
        match groups.iter_mut().find(|(name, _)| name == category) {
            Some((_, entries)) => entries.push(entry),
            None => groups.push((category.clone(), vec![entry])),
        }
    }
    groups
}

/// Draws what the search finds, or says that there is nothing. It finds whole categories, and
/// each entry for which `has` says that one of its names matches. `draw` draws those of one
/// category.
pub fn draw_groups<T>(
    ui: &mut Ui,
    groups: &Groups<T>,
    search: &str,
    has: impl Fn(&T, &dyn Fn(&str) -> bool) -> bool,
    mut draw: impl FnMut(&mut Ui, &[&T]),
) {
    let wanted = search.trim().to_lowercase();
    let matches = |name: &str| name.to_lowercase().contains(&wanted);
    let mut is_empty = true;
    for (category, entries) in groups {
        let is_found = |entry: &&T| matches(category) || has(entry, &matches);
        let found: Vec<_> = entries.iter().filter(is_found).collect();
        if !found.is_empty() {
            is_empty = false;
            draw_category(ui, category);
            draw(ui, &found);
        }
    }
    if is_empty {
        draw_line(ui, "No matches", plain(16.0));
    }
}

/// Draws a text in place of a list.
pub fn draw_line(ui: &mut Ui, text: &str, style: Style) {
    let (_, row) = ui.allocate_space(vec2(ui.available_width(), 60.0));
    write(ui.painter(), row.left_center(), text, style, row.width());
}

fn draw_category(ui: &mut Ui, category: &str) {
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

/// Text on at most so many lines, to be painted by the caller.
pub fn wrap(
    painter: &Painter,
    text: &str,
    style: Style,
    room: f32,
    lines: usize,
) -> std::sync::Arc<Galley> {
    let font = FontId::proportional(style.size);
    let mut job = LayoutJob::simple(text.to_owned(), font, style.color, room);
    job.wrap.max_rows = lines;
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
