//! The page for land, with a map of the plots around the player, and the sign that tells whose
//! land the player walked onto.

use std::collections::HashMap;
use std::time::Instant;

use egui::{
    Align2, Color32, ColorImage, CursorIcon, Id, Painter, Pos2, Rect, Rgba, Sense, Shape, Stroke,
    StrokeKind, TextureHandle, TextureOptions, Ui, Vec2, pos2, vec2,
};
use game_core::PLOT_SIZE;
use game_core::block::BlockState;
use game_core::catalog::{Catalog, Color, ItemNumbers, Pattern};
use game_core::position::PlotPos;
use game_draw::{Terrain, colored_look};
use glam::{IVec2, Vec3, Vec3Swizzles};

use crate::hud::{WORN, paper, reason};
use crate::notices::strength;
use crate::overlay::{INK, PAPER};
use crate::page::{MISSING, draw_sheet, plain, press, strong, width, write};
use crate::session::{Game, LandUse, plot_place};

/// Whose land it is, for the player who looks at it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Land {
    Own,
    Other,
    /// Of nobody.
    Open,
}

impl Land {
    /// On the map and in its legend.
    fn color(self) -> Color32 {
        match self {
            Self::Own => Color32::from_rgb(0xf4, 0xc4, 0x5c),
            Self::Other => Color32::from_rgb(0xa8, 0x50, 0x3c),
            Self::Open => Color32::from_rgb(0xf4, 0xe6, 0xcb),
        }
    }
}

/// Every plot that belongs to someone, counted in plots, with a number for each owner.
pub type Owners = HashMap<IVec2, (u32, Land)>;

/// How many plots the map shows along each side.
const ACROSS: i32 = 7;
const SIZE: i32 = PLOT_SIZE as i32;
/// How many plots to draw on the map in one frame. The others follow.
const TILES: usize = 4;

/// Sizes in points.
const LARGEST_MAP: f32 = 364.0;
const HEADER: f32 = 36.0;
const LEGEND: f32 = 32.0;
const CHOSEN: f32 = 48.0;
const REFUSAL: f32 = 30.0;

pub struct LandPage {
    /// The plot in the upper left corner of the map.
    corner: IVec2,
    /// Where the player is, and where they look.
    player: (Vec3, f32),
    /// Only of land that is here.
    owners: Owners,
    /// The plots of the map that are here, and the number of their last change when they were
    /// drawn.
    drawn: HashMap<IVec2, Option<u64>>,
    /// Pictures of plots that are not on the map yet.
    tiles: Vec<(IVec2, ColorImage)>,
    map: Option<TextureHandle>,
    /// The color of each block number on the map. `None` for what is not shown.
    colors: HashMap<u16, Option<Color>>,
    chosen: IVec2,
    /// The owner of the chosen plot.
    owner: Option<String>,
    /// The player has to say again that they give up the chosen plot.
    asks: bool,
    choice: Option<LandUse>,
    /// Why the server refused the last choice for the chosen plot, and how strongly to show it.
    refusal: Option<(&'static str, f32)>,
    /// The player went on, so the refusal is over.
    went_on: bool,
}

/// The plot of a place.
fn plot_at(position: Vec3) -> IVec2 {
    (position.xz() / PLOT_SIZE as f32).floor().as_ivec2()
}

/// How each block looks from far above.
fn map_colors(catalog: &Catalog, numbers: &ItemNumbers) -> HashMap<u16, Option<Color>> {
    let color = |id: &str| {
        let look = catalog.item(id)?.block.as_ref()?.look.as_ref();
        let look = colored_look(look, id);
        (look.pattern != Some(Pattern::Plant)).then(|| look.colors[0])
    };
    numbers
        .entries()
        .map(|(number, id)| (number, color(id)))
        .collect()
}

impl LandPage {
    /// The plot of the player is chosen.
    pub fn new(game: &Game) -> Self {
        let mut page = Self::at(game.place(), map_colors(&game.catalog, &game.numbers));
        page.show(game, Instant::now());
        page
    }

    fn at(player: (Vec3, f32), colors: HashMap<u16, Option<Color>>) -> Self {
        let plot = plot_at(player.0);
        Self {
            corner: plot - ACROSS / 2,
            player,
            owners: Owners::new(),
            drawn: HashMap::new(),
            tiles: Vec::new(),
            map: None,
            colors,
            chosen: plot,
            owner: None,
            asks: false,
            choice: None,
            refusal: None,
            went_on: false,
        }
    }

    /// For pictures, with land that is made up.
    pub fn sample(
        player: (Vec3, f32),
        world: (&Terrain, &Catalog, &ItemNumbers),
        owners: &Owners,
        chosen: IVec2,
        owner: Option<&str>,
        refusal: Option<&'static str>,
    ) -> Self {
        let (terrain, catalog, numbers) = world;
        let mut page = Self::at(player, map_colors(catalog, numbers));
        page.show_land(terrain, owners, usize::MAX);
        page.chosen = chosen;
        page.owner = owner.map(str::to_owned);
        page.refusal = refusal.map(|text| (text, 1.0));
        page
    }

    /// Shows what is there now.
    pub fn follow(&mut self, game: &mut Game, now: Instant) {
        let changed_hands = game.owner_name(self.chosen) != self.owner.as_deref();
        if std::mem::take(&mut self.went_on) || changed_hands {
            game.refused_land = None;
        }
        self.show(game, now);
    }

    fn show(&mut self, game: &Game, now: Instant) {
        self.player = game.place();
        let corner = plot_at(self.player.0) - ACROSS / 2;
        if corner != self.corner {
            self.corner = corner;
            self.drawn.clear();
            self.tiles.clear();
            self.map = None;
        }
        self.show_land(&game.terrain, game.owners(), TILES);
        self.asks &= self.land(self.chosen) == Land::Own;
        self.owner = game.owner_name(self.chosen).map(str::to_owned);
        self.refusal = (game.refused_land)
            .filter(|(plot, ..)| plot_place(*plot) == self.chosen)
            .map(|(_, why, at)| (reason(why), strength(at, now)))
            .filter(|(_, strength)| *strength > 0.0);
    }

    fn choose(&mut self, land: Option<LandUse>) {
        self.choice = land;
        self.go_on();
    }

    /// What the server refused before is no longer of interest.
    fn go_on(&mut self) {
        (self.refusal, self.went_on) = (None, true);
    }

    fn plots(&self) -> impl Iterator<Item = IVec2> + use<> {
        let corner = self.corner;
        (0..ACROSS * ACROSS).map(move |index| corner + IVec2::new(index % ACROSS, index / ACROSS))
    }

    /// Draws at most `limit` plots that are new or changed, the nearest first.
    fn show_land(&mut self, terrain: &Terrain, owners: &Owners, limit: usize) {
        let is_here = |plot: &IVec2| terrain.last_change(*plot).is_some();
        let here = plot_at(self.player.0);
        let mut plots: Vec<_> = self.plots().collect();
        plots.sort_by_key(|plot| plot.distance_squared(here));
        self.owners = (plots.iter().filter(|plot| is_here(plot)))
            .filter_map(|plot| Some((*plot, *owners.get(plot)?)))
            .collect();
        let outdated = (plots.into_iter())
            .map(|plot| (plot, terrain.last_change(plot)))
            .filter(|(plot, change)| self.drawn.get(plot) != Some(change));
        for (plot, change) in outdated.take(limit).collect::<Vec<_>>() {
            self.tiles.push((plot, self.tile(terrain, plot)));
            self.drawn.insert(plot, change);
        }
    }

    /// One pixel for each block, with light and shade at steps. The light comes from the north.
    fn tile(&self, terrain: &Terrain, plot: IVec2) -> ColorImage {
        let top = |place: IVec2| {
            (terrain.blocks_below_sky(place)).find_map(|(y, block)| {
                let color = self.colors.get(&BlockState::of(block).number)?;
                color.map(|color| (y, color))
            })
        };
        let pixels = (0..SIZE).flat_map(|x| {
            let mut north = top(plot * SIZE + IVec2::new(x, -1));
            (0..SIZE).map(move |z| {
                let here = top(plot * SIZE + IVec2::new(x, z));
                let step = here
                    .zip(north)
                    .map_or(0, |((here, _), (north, _))| here - north);
                north = here;
                let Some((_, Color(color))) = here else {
                    // Stripes where the land is not known.
                    let is_dark = (x + z).rem_euclid(8) < 2;
                    return if is_dark { UNKNOWN } else { WORN };
                };
                let light = match step.signum() {
                    -1 => 0.84,
                    1 => 1.1,
                    _ => 1.0,
                };
                let [r, g, b] = color.map(|part| (f32::from(part) * light).min(255.0) as u8);
                Color32::from_rgb(r, g, b)
            })
        });
        // They are in columns, and a picture has rows.
        let columns: Vec<_> = pixels.collect();
        let size = SIZE as usize;
        let rows = (0..size * size).map(|index| columns[index % size * size + index / size]);
        ColorImage::new([size; 2], rows.collect())
    }

    /// What the player chose since the last time.
    pub fn take_choice(&mut self) -> Option<LandUse> {
        self.choice.take()
    }

    fn land(&self, plot: IVec2) -> Land {
        self.owners.get(&plot).map_or(Land::Open, |(_, land)| *land)
    }
}

const UNKNOWN: Color32 = Color32::from_rgb(222, 203, 170);

pub fn draw(ui: &mut Ui, screen: Rect, page: &mut LandPage) {
    let around = if screen.size().min_elem() < 480.0 {
        10.0
    } else {
        18.0
    };
    let margin = vec2(18.0, 12.0);
    let room = screen.size() - 2.0 * (Vec2::splat(around) + margin);
    let below = LEGEND + CHOSEN + REFUSAL;
    let side = LARGEST_MAP.min(room.x).min(room.y - HEADER - below);
    // Room for the words, also if the window is so low that the map is small.
    let size = vec2(side.max(room.x.min(300.0)), HEADER + side + below) + 2.0 * margin;
    let sheet = Align2::RIGHT_CENTER.align_size_within_rect(size, screen.shrink(around));
    let inner = draw_sheet(ui, sheet, margin);

    let title = inner.left_top() + vec2(0.0, 14.0);
    write(ui.painter(), title, "Land", strong(22.0), inner.width());
    let map =
        Align2::CENTER_TOP.anchor_size(inner.center_top() + vec2(0.0, HEADER), Vec2::splat(side));
    draw_map(ui, map, page);
    let rows = inner.with_min_y(map.bottom());
    draw_legend(ui.painter(), rows.with_max_y(rows.top() + LEGEND));
    let row = rows.with_min_y(rows.top() + LEGEND);
    draw_chosen(ui, row.with_max_y(row.top() + CHOSEN), page);
    if let Some((text, strength)) = page.refusal {
        let mut painter = ui.painter().clone();
        painter.multiply_opacity(strength);
        let at = pos2(inner.left() + 2.0, inner.bottom() - REFUSAL / 2.0 + 3.0);
        write(
            &painter,
            at,
            text,
            strong(15.0).colored(MISSING),
            inner.width(),
        );
    }
}

fn draw_map(ui: &mut Ui, map: Rect, page: &mut LandPage) {
    let context = ui.ctx().clone();
    let texture = page.map.get_or_insert_with(|| {
        let empty = ColorImage::filled([(ACROSS * SIZE) as usize; 2], WORN);
        context.load_texture("land", empty, TextureOptions::NEAREST)
    });
    for (plot, tile) in page.tiles.drain(..) {
        let at = (plot - page.corner) * SIZE;
        texture.set_partial(
            [at.x as usize, at.y as usize],
            tile,
            TextureOptions::NEAREST,
        );
    }
    let texture = texture.id();

    let response = (ui.interact(map, Id::unique("map"), Sense::click()))
        .on_hover_cursor(CursorIcon::PointingHand);
    let plot_size = map.width() / ACROSS as f32;
    if let (true, Some(at)) = (response.clicked(), response.interact_pointer_pos()) {
        let away = ((at - map.min) / plot_size).floor();
        let plot = page.corner + IVec2::new(away.x as i32, away.y as i32);
        // Land that is not here cannot be claimed, and nobody should learn whose it is.
        if page.drawn.get(&plot).is_some_and(Option::is_some) && plot != page.chosen {
            (page.chosen, page.asks) = (plot, false);
            page.go_on();
        }
    }

    let painter = ui.painter().with_clip_rect(map.expand(4.0));
    let whole = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
    painter.image(texture, map, whole, Color32::WHITE);
    let place = |plot: IVec2| {
        let away = plot - page.corner;
        let corner = map.min + vec2(away.x as f32, away.y as f32) * plot_size;
        Rect::from_min_size(corner, Vec2::splat(plot_size))
    };
    // Light on dark, so that the lines are clear on every kind of ground.
    let lines = [
        Stroke::new(2.6, INK.gamma_multiply(0.45)),
        Stroke::new(1.3, Land::Open.color()),
    ];
    for stroke in lines {
        for line in 1..ACROSS {
            let away = line as f32 * plot_size;
            painter.vline(map.left() + away, map.y_range(), stroke);
            painter.hline(map.x_range(), map.top() + away, stroke);
        }
    }
    for plot in page.plots() {
        let Some((owner, land)) = page.owners.get(&plot) else {
            continue;
        };
        let (rect, color) = (place(plot), land.color());
        // The graphics card mixes linear colors.
        let tint = Color32::from(Rgba::from(color) * 0.6);
        painter.rect_filled(rect, 0.0, tint);
        let inside = rect.shrink(2.0);
        let corners = [
            inside.left_top(),
            inside.right_top(),
            inside.right_bottom(),
            inside.left_bottom(),
        ];
        let sides = [IVec2::NEG_Y, IVec2::X, IVec2::Y, IVec2::NEG_X];
        for (index, out) in sides.into_iter().enumerate() {
            let next = page.owners.get(&(plot + out));
            if next.is_none_or(|(next, _)| next != owner) {
                let ends = [corners[index], corners[(index + 1) % 4]];
                painter.line_segment(ends, Stroke::new(4.0, color));
            }
        }
    }
    let chosen = place(page.chosen);
    for (width, color) in [(5.6, INK), (2.6, PAPER)] {
        painter.rect_stroke(chosen, 4.0, Stroke::new(width, color), StrokeKind::Middle);
    }
    let (position, yaw) = page.player;
    let away = position.xz() / PLOT_SIZE as f32 - page.corner.as_vec2();
    draw_arrow(
        &painter,
        map.min + vec2(away.x, away.y) * plot_size,
        yaw,
        plot_size / 52.0,
    );

    let painter = ui.painter();
    painter.rect_stroke(map, 3.0, Stroke::new(2.4, INK), StrokeKind::Middle);
    let north = pos2(map.right() - 26.0, map.top() - 14.0);
    let needle = [vec2(0.0, -8.0), vec2(5.0, 6.0), vec2(-5.0, 6.0)].map(|to| north + to);
    painter.add(Shape::convex_polygon(needle.to_vec(), INK, Stroke::NONE));
    write(painter, north + vec2(10.0, 0.0), "N", strong(15.0), 20.0);
}

/// Shows where the player is and looks, small enough to see where in a plot that is. `yaw` 0 is
/// north, which is up.
fn draw_arrow(painter: &Painter, at: Pos2, yaw: f32, scale: f32) {
    let (sin, cos) = yaw.sin_cos();
    let scale = scale.max(0.6);
    let turned = |x: f32, y: f32| at + scale * vec2(x * cos - y * sin, x * sin + y * cos);
    let [tip, right, back, left] =
        [(0.0, -11.0), (7.5, 8.0), (0.0, 4.0), (-7.5, 8.0)].map(|(x, y)| turned(x, y));
    let outline = Shape::closed_line(vec![tip, right, back, left], Stroke::new(4.5 * scale, INK));
    painter.add(outline);
    for side in [[tip, right, back], [tip, back, left]] {
        painter.add(Shape::convex_polygon(
            side.to_vec(),
            PAPER,
            Stroke::new(0.5, PAPER),
        ));
    }
}

/// Says what the colors mean.
fn draw_legend(painter: &Painter, row: Rect) {
    const SWATCH: f32 = 18.0;
    let entries = [
        (Land::Own, "Yours"),
        (Land::Other, "Someone else's"),
        (Land::Open, "Open"),
    ];
    let style = plain(14.0);
    let widths = entries.map(|(_, text)| SWATCH + 6.0 + width(painter, text, style));
    let space = ((row.width() - widths.iter().sum::<f32>()) / 2.0).clamp(4.0, 24.0);
    let mut at = row.left_center();
    for ((land, text), wide) in entries.into_iter().zip(widths) {
        let swatch = Align2::LEFT_CENTER.anchor_size(at, vec2(SWATCH, 9.0));
        painter.rect(
            swatch,
            4.0,
            land.color(),
            Stroke::new(1.4, INK),
            StrokeKind::Middle,
        );
        write(
            painter,
            at + vec2(SWATCH + 6.0, 0.0),
            text,
            style,
            f32::INFINITY,
        );
        at.x += wide + space;
    }
}

/// The chosen plot, its owner, and what can be done with it.
fn draw_chosen(ui: &mut Ui, row: Rect, page: &mut LandPage) {
    let style = strong(15.0);
    let land = page.land(page.chosen);
    let painter = ui.painter().clone();
    paper(
        &painter,
        row,
        12.0,
        Color32::from_rgb(255, 250, 236),
        1.8,
        23,
    );
    let plot = PlotPos::new(page.chosen.x, page.chosen.y);
    let mut right = row.right() - 8.0;
    let mut button = |ui: &mut Ui, text: &str, is_main: bool| {
        let wide = width(ui.painter(), text, style) + 24.0;
        let place = Rect::from_min_max(
            pos2(right - wide, row.top() + 8.0),
            pos2(right, row.bottom() - 9.0),
        );
        right -= wide + 8.0;
        let (rect, is_clicked) = press(ui, place, Id::unique(("land", text)), 5, is_main);
        let left = rect.center().x - width(ui.painter(), text, style) / 2.0;
        let at = pos2(left, rect.center().y);
        write(ui.painter(), at, text, style, f32::INFINITY);
        is_clicked
    };
    let title = match land {
        Land::Open => {
            if button(ui, "Claim", true) {
                page.choose(plot.map(LandUse::Claim));
            }
            "Open land".to_owned()
        }
        Land::Own if page.asks => {
            // Where the button was, so that a second click by mistake changes nothing.
            if button(ui, "Keep", true) {
                page.asks = false;
            }
            if button(ui, "Give up", false) {
                page.choose(plot.map(LandUse::GiveUp));
                page.asks = false;
            }
            "Give it up?".to_owned()
        }
        Land::Own => {
            page.asks = button(ui, "Give up", false);
            "Your land".to_owned()
        }
        Land::Other => title(land, page.owner.as_deref()),
    };
    let at = row.left_center() + vec2(14.0, 0.0);
    write(&painter, at, &title, strong(17.0), right - at.x);
}

/// What to call land.
fn title(land: Land, owner: Option<&str>) -> String {
    match (land, owner) {
        (Land::Own, _) => "Your land".to_owned(),
        (Land::Other, Some(owner)) => format!("Land of {owner}"),
        _ => "Open land".to_owned(),
    }
}

/// Tells for a moment whose land the player walked onto.
#[derive(Default)]
pub struct Sign {
    /// The owner of the land where the player was last, or `None` before the first time.
    here: Option<Option<String>>,
    /// What it says, and since when.
    text: Option<(String, Instant)>,
}

impl Sign {
    /// With a page open, it says nothing, also not later.
    pub fn follow(&mut self, game: &Game, has_page: bool, now: Instant) {
        let plot = plot_at(game.place().0);
        let land = game
            .owners()
            .get(&plot)
            .map_or(Land::Open, |(_, land)| *land);
        self.enter(land, game.owner_name(plot), now);
        if has_page {
            self.text = None;
        }
    }

    /// The player is on this land now. Where they join is nothing to tell.
    fn enter(&mut self, land: Land, owner: Option<&str>, now: Instant) {
        if (self.here.as_ref()).is_some_and(|here| here.as_deref() == owner) {
            return;
        }
        if self.here.replace(owner.map(str::to_owned)).is_some() {
            self.text = Some((title(land, owner), now));
        }
    }

    /// The text, and how strongly to show it.
    pub fn shown(&self, now: Instant) -> Option<(&str, f32)> {
        let (text, since) = self.text.as_ref()?;
        Some((text.as_str(), strength(*since, now))).filter(|(_, strength)| *strength > 0.0)
    }
}

pub fn draw_sign(painter: &Painter, screen: Rect, text: &str, strength: f32) {
    let mut painter = painter.clone();
    painter.multiply_opacity(strength);
    let style = strong(26.0);
    let wide = (width(&painter, text, style)).min(screen.width() - 80.0);
    let size = vec2(wide + 48.0, 54.0);
    let place = Align2::CENTER_TOP.anchor_size(screen.center_top() + vec2(0.0, 34.0), size);
    let shadow = place.translate(vec2(0.0, 4.0)).expand(1.0);
    painter.rect_filled(shadow, 17.0, INK.gamma_multiply(0.35));
    paper(&painter, place, 16.0, PAPER, 2.6, 31);
    let at = place.left_center() + vec2(24.0, 0.0);
    write(&painter, at, text, style, wide + 1.0);
}

#[cfg(test)]
pub mod tests {
    use std::time::Duration;

    use game_core::catalog::ITEMS;
    use game_core::chunk::Chunk;
    use game_core::movement::Spaces;
    use game_core::position::BlockPos;
    use game_draw::{Camera, looks};

    use super::*;
    use crate::menu::tests::Page;
    use crate::page;

    /// A flat world of one kind of block, 32 high. The plots are counted from the one in the middle.
    fn world(missing: &[(i32, i32)]) -> (Terrain, Catalog, ItemNumbers) {
        let catalog = Catalog::parse(&ITEMS).unwrap();
        let mut numbers = ItemNumbers::default();
        numbers.extend(&catalog).unwrap();
        let (looks, _) = looks(&catalog, &numbers, &Spaces::new(&catalog, &numbers));
        let mut terrain = Terrain::new(looks, 256.0);
        let ground = numbers.number("dirt").unwrap();
        let range = || -ACROSS..=ACROSS;
        for (x, z) in range().flat_map(|x| range().map(move |z| (x, z))) {
            if !missing.contains(&(x, z)) {
                let chunks = [ground, 0, 0, 0].map(Chunk::filled);
                terrain.insert(HERE + IVec2::new(x, z), chunks.to_vec());
            }
        }
        (terrain, catalog, numbers)
    }

    /// Where the player is: in the middle of a plot.
    fn player() -> (Vec3, f32) {
        let middle = (HERE.as_vec2() + 0.5) * PLOT_SIZE as f32;
        (Vec3::new(middle.x, 33.0, middle.y), 0.4)
    }

    fn page(owners: &[(i32, i32, u32)], missing: &[(i32, i32)]) -> Page {
        let (terrain, catalog, numbers) = world(missing);
        let owners = owners.iter().map(|&(x, z, owner)| {
            let land = if owner == 0 { Land::Own } else { Land::Other };
            (HERE + IVec2::new(x, z), (owner, land))
        });
        let world = (&terrain, &catalog, &numbers);
        let sample = LandPage::sample(player(), world, &owners.collect(), HERE, None, None);
        Page::of(page::Page::Land(Box::new(sample)))
    }

    const HERE: IVec2 = IVec2::new(20, 30);

    fn land(page: &mut Page) -> &mut LandPage {
        match &mut page.page {
            page::Page::Land(land) => land,
            _ => panic!("this is not the page for land"),
        }
    }

    /// Clicks a plot of the map, counted from the one of the player.
    pub fn click_plot(page: &mut Page, x: i32, z: i32) {
        let texts = page.texts();
        let find = |text: &str| texts.iter().find(|(shown, _)| shown == text).unwrap().1;
        // The map is between the title and the legend, and as wide as it is high.
        let (top, bottom) = (
            find("Land").center().y + 22.0,
            find("Yours").center().y - 16.0,
        );
        let north = find("N").left();
        let center = pos2(north + 16.0 - (bottom - top) / 2.0, (top + bottom) / 2.0);
        let plot = (bottom - top) / ACROSS as f32;
        page.click_at(center + vec2(x as f32, z as f32) * plot);
    }

    fn plot(x: i32, z: i32) -> PlotPos {
        PlotPos::new(HERE.x + x, HERE.y + z).unwrap()
    }

    #[test]
    fn a_plot_is_chosen_on_the_map_and_claimed() {
        let mut page = page(&[(1, 0, 0), (0, -2, 7)], &[]);
        assert!(page.has("Open land"));
        page.click("Claim");
        assert_eq!(
            land(&mut page).take_choice(),
            Some(LandUse::Claim(plot(0, 0)))
        );
        // Only once.
        assert_eq!(land(&mut page).take_choice(), None);

        click_plot(&mut page, -3, 2);
        page.click("Claim");
        assert_eq!(
            land(&mut page).take_choice(),
            Some(LandUse::Claim(plot(-3, 2)))
        );

        // Nothing can be done with the land of someone else.
        land(&mut page).owner = Some("Ben".to_owned());
        click_plot(&mut page, 0, -2);
        assert!(page.has("Land of Ben"));
        assert!(!page.has("Claim") && !page.has("Give up"));
    }

    #[test]
    fn giving_up_land_asks_again() {
        let mut page = page(&[(0, 0, 0), (1, 0, 0)], &[]);
        assert!(page.has("Your land") && !page.has("Claim"));
        // Twice at the same place changes nothing.
        let texts = page.texts();
        let (_, button) = texts.iter().find(|(text, _)| text == "Give up").unwrap();
        page.click_at(button.center());
        assert!(page.has("Give it up?"));
        page.click_at(button.center());
        assert!(page.has("Your land"));
        assert_eq!(land(&mut page).take_choice(), None);

        // The question is about one plot.
        page.click("Give up");
        click_plot(&mut page, 1, 0);
        assert!(page.has("Your land"));
        page.click("Give up");
        assert_eq!(land(&mut page).take_choice(), None);
        page.click("Give up");
        assert_eq!(
            land(&mut page).take_choice(),
            Some(LandUse::GiveUp(plot(1, 0)))
        );
        assert!(page.has("Your land"));
    }

    #[test]
    fn land_that_is_not_here_tells_nothing() {
        let mut page = page(&[(2, 1, 7)], &[(2, 1)]);
        let there = HERE + IVec2::new(2, 1);
        let is_striped = |(plot, tile): &(IVec2, ColorImage)| {
            let mut pixels = tile.pixels().iter();
            (pixels.all(|pixel| [UNKNOWN, WORN].contains(pixel))).then_some(*plot)
        };
        let tiles = &land(&mut page).tiles;
        assert_eq!(tiles.len(), (ACROSS * ACROSS) as usize);
        assert_eq!(
            tiles.iter().filter_map(is_striped).collect::<Vec<_>>(),
            [there]
        );
        assert_eq!(land(&mut page).land(there), Land::Open);
        click_plot(&mut page, 2, 1);
        assert_eq!(land(&mut page).chosen, HERE);
    }

    #[test]
    fn the_map_shows_each_block_at_its_place_and_follows_changes() {
        let (mut terrain, catalog, numbers) = world(&[]);
        let owners = Owners::new();
        let mut page = LandPage::at(player(), map_colors(&catalog, &numbers));
        page.show_land(&terrain, &owners, usize::MAX);
        let (_, flat) = page.tiles.pop().unwrap();
        page.tiles.clear();

        let there = HERE + IVec2::new(2, -1);
        let other = numbers.number("bedrock").unwrap();
        // The block and its shade, which is south of it.
        let mut expected = Vec::new();
        for (x, z) in [(3, 1), (25, 6)] {
            let corner = there * SIZE;
            let pos = BlockPos::new(corner.x + x, 32, corner.y + z).unwrap();
            terrain.set_block(pos, other);
            expected.extend([(x, z), (x, z + 1)]);

            page.show_land(&terrain, &owners, usize::MAX);
            let (plot, tile) = page.tiles.pop().unwrap();
            assert_eq!(plot, there);
            assert!(page.tiles.is_empty(), "the others are the same");
            let pixels = tile.pixels().iter().zip(flat.pixels());
            let changed = (0..).zip(pixels).filter(|(_, (new, old))| new != old);
            let places: Vec<_> = changed
                .map(|(index, _)| (index % SIZE, index / SIZE))
                .collect();
            assert_eq!(places, expected);
        }
    }

    #[test]
    fn the_arrow_points_where_the_player_looks() {
        for yaw in [0.0, 0.4, 1.6, 3.0, -1.2] {
            let mut page = page(&[], &[]);
            land(&mut page).player.1 = yaw;
            let screen = Rect::from_min_size(Pos2::ZERO, page.size);
            let input = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            let mut output = (page.context).run_ui(input, |ui| page.page.draw(ui, screen));
            output.textures_delta.clear();
            // Of all lines that close, only the one of the arrow has four corners.
            let arrows = output.shapes.into_iter().filter_map(|clipped| {
                let Shape::Path(path) = clipped.shape else {
                    return None;
                };
                let is_line = path.closed && path.fill == Color32::TRANSPARENT;
                <[Pos2; 4]>::try_from(path.points).ok().filter(|_| is_line)
            });
            let [corners] = arrows.collect::<Vec<_>>().try_into().unwrap();
            let middle = corners
                .iter()
                .fold(Vec2::ZERO, |sum, at| sum + at.to_vec2())
                / 4.0;
            // The tip is the farthest from the others.
            let away = corners.map(|at| at.to_vec2() - middle);
            let tip = (away.into_iter())
                .max_by(|one, other| one.length().total_cmp(&other.length()))
                .unwrap()
                .normalized();
            let ahead = Camera::new(Vec3::ZERO, yaw, 0.0).direction();
            assert!(tip.dot(vec2(ahead.x, ahead.z)) > 0.99, "{yaw}: {tip:?}");
        }
    }

    #[test]
    fn the_page_fits_in_all_windows() {
        for asks in [false, true] {
            for (width, height) in [
                (1280.0, 720.0),
                (2560.0, 1440.0),
                (760.0, 500.0),
                (640.0, 360.0),
                (384.0, 700.0),
                (300.0, 640.0),
            ] {
                let mut page = page(&[(0, 0, 0)], &[]);
                page.size = vec2(width, height);
                land(&mut page).asks = asks;
                land(&mut page).refusal = Some((reason(game_proto::Refusal::PlotApart), 1.0));
                page.assert_nothing_overlaps();
            }
        }
    }

    #[test]
    fn a_sign_tells_when_the_owner_of_the_land_changes() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs_f32(seconds);
        let mut sign = Sign::default();
        let mut enter = |land, owner, seconds| {
            sign.enter(land, owner, at(seconds));
            let shown = sign.shown(at(seconds)).map(|(text, _)| text.to_owned());
            shown.unwrap_or_default()
        };
        // Nothing on joining.
        assert_eq!(enter(Land::Other, Some("Ben"), 0.0), "");
        assert_eq!(enter(Land::Open, None, 1.0), "Open land");
        assert_eq!(enter(Land::Own, Some("Ann"), 2.0), "Your land");
        assert_eq!(enter(Land::Other, Some("Ben"), 3.0), "Land of Ben");
        // The next plot of the same owner is nothing new.
        assert_eq!(enter(Land::Other, Some("Ben"), 9.0), "");
        assert_eq!(enter(Land::Other, Some("Cleo"), 10.0), "Land of Cleo");
        assert_eq!(sign.shown(at(11.5)), Some(("Land of Cleo", 1.0)));
        assert_eq!(sign.shown(at(13.0)), None);
    }
}
