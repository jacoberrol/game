//! Choosing plots on the large map, to claim them and give them up, and the sign that tells whose
//! land the player walked onto.

use std::time::Instant;

use egui::{
    Align2, Color32, CursorIcon, Event, Id, MouseWheelUnit, Painter, Rect, Sense, Stroke,
    StrokeKind, Ui, Vec2, pos2, vec2,
};
use game_core::PLOT_SIZE;
use game_core::position::PlotPos;
use glam::{IVec2, Vec3, Vec3Swizzles};

use crate::game::notices::strength;
use crate::game::session::{Game, Land, LandUse, plot_place};
use crate::screens::hud::{paper, reason};
use crate::screens::map::{Map, Mark, ZOOMS, draw_start};
use crate::screens::overlay::{INK, PAPER};
use crate::screens::page::{MISSING, plain, press, strong, width, write};

impl Land {
    /// On the map and in its legend. Open land looks as it is.
    pub fn color(self) -> Color32 {
        match self {
            Self::Own => Color32::from_rgb(0xff, 0xc8, 0x4a),
            Self::Other => Color32::from_rgb(0xa8, 0x50, 0x3c),
            Self::Open => PAPER,
        }
    }
}

/// Sizes in points.
const LARGEST_MAP: f32 = 470.0;
const CHOSEN: f32 = 48.0;
const LEGEND_LINE: f32 = 25.0;
const GAP: f32 = 9.0;
/// The buttons that zoom are square.
const BUTTON: f32 = 34.0;
/// How far to move two fingers for one step, in points.
const SWIPE: f32 = 60.0;

/// What the player does on the large map.
pub struct LandPage {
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
    /// How often the map is zoomed out.
    pub zoom: u32,
    /// What the wheel turned that is not a whole step yet.
    turned: f32,
}

/// The plot of a place.
fn plot_at(position: Vec3) -> IVec2 {
    (position.xz() / PLOT_SIZE as f32).floor().as_ivec2()
}

impl LandPage {
    /// The plot of the player is chosen.
    pub fn new(game: &Game) -> Self {
        let mut page = Self::sample(plot_at(game.place().0), None, None);
        page.show(game, Instant::now());
        page
    }

    /// For pictures, with an owner that is made up.
    pub fn sample(chosen: IVec2, owner: Option<&str>, refusal: Option<&'static str>) -> Self {
        Self {
            chosen,
            owner: owner.map(str::to_owned),
            asks: false,
            choice: None,
            refusal: refusal.map(|text| (text, 1.0)),
            went_on: false,
            zoom: 0,
            turned: 0.0,
        }
    }

    /// Zooms out one step for a wheel that is turned towards the player, and in for the other way.
    fn turn_wheel(&mut self, ui: &Ui) {
        let turned: f32 = ui.input(|input| {
            let turned = input.events.iter().map(|event| match event {
                Event::MouseWheel {
                    unit: MouseWheelUnit::Point,
                    delta,
                    ..
                } => delta.y / SWIPE,
                Event::MouseWheel { delta, .. } => delta.y,
                _ => 0.0,
            });
            turned.sum()
        });
        self.turned -= turned;
        let steps = self.turned.trunc();
        self.turned -= steps;
        self.zoom = self.zoom.saturating_add_signed(steps as i32).min(ZOOMS);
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
        self.asks &= game.owners().get(&self.chosen).map(|(_, land)| *land) == Some(Land::Own);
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

    /// What the player chose since the last time.
    pub fn take_choice(&mut self) -> Option<LandUse> {
        self.choice.take()
    }
}

/// The large map in the corner, and below it the chosen plot and what the colors and marks mean.
pub fn draw(ui: &mut Ui, screen: Rect, page: &mut LandPage, map: &mut Map) {
    page.turn_wheel(ui);
    let room = screen.shrink(if screen.size().min_elem() < 480.0 {
        10.0
    } else {
        16.0
    });
    let one_line = CHOSEN + LEGEND_LINE + 8.0 + 2.0 * GAP + 4.0;
    let largest = if page.zoom == 0 {
        LARGEST_MAP
    } else {
        room.height() - one_line
    };
    let wide = largest.min(room.width());
    let legend = legend(ui.painter(), map, page.zoom, wide - 24.0);
    let legend_height = legend.len() as f32 * LEGEND_LINE + 8.0;
    let below = CHOSEN + legend_height + 2.0 * GAP + 4.0;
    let side = wide.min(room.height() - below);
    let place = if page.zoom == 0 {
        let place = Align2::RIGHT_TOP.align_size_within_rect(vec2(wide, side), room);
        Align2::CENTER_CENTER.align_size_within_rect(Vec2::splat(side), place)
    } else {
        // Beside it is room for the buttons.
        let side = side.min(room.width() - BUTTON - GAP);
        Align2::RIGHT_TOP.align_size_within_rect(Vec2::splat(side), room)
    };

    let response = ui.interact(place, Id::unique("map"), Sense::click());
    let plot = |at: Option<_>| at.and_then(|at| map.plot_at(place, page.zoom, at));
    if plot(response.hover_pos()).is_some() {
        ui.set_cursor_icon(CursorIcon::PointingHand);
    }
    if response.clicked()
        && let Some(plot) = plot(response.interact_pointer_pos())
        && plot != page.chosen
    {
        (page.chosen, page.asks) = (plot, false);
        // Its name follows from the game.
        page.owner = None;
        page.go_on();
    }
    map.draw(ui.painter(), place, page.zoom, Some(page.chosen));
    draw_zoom(ui, place, page);

    let left = pos2(room.right() - wide, place.bottom() + GAP);
    let row = Rect::from_min_size(left, vec2(wide, CHOSEN));
    draw_chosen(ui, row, page, map);
    let row = Rect::from_min_size(
        row.left_bottom() + vec2(0.0, GAP),
        vec2(wide, legend_height),
    );
    if let Some((text, strength)) = page.refusal {
        let mut painter = ui.painter().clone();
        painter.multiply_opacity(strength);
        let row = row.with_max_y(row.top() + LEGEND_LINE + 8.0);
        paper(&painter, row, 12.0, PAPER, 1.8, 24);
        let at = row.left_center() + vec2(14.0, 0.0);
        let style = strong(15.0).colored(MISSING);
        write(&painter, at, text, style, wide - 28.0);
    } else {
        draw_legend(ui.painter(), row, &legend, &map.kinds(page.zoom));
    }
}

/// The buttons that zoom, at the upper left of the map. The corner of the square around a round map is
/// free.
fn draw_zoom(ui: &mut Ui, map: Rect, page: &mut LandPage) {
    let left = if page.zoom == 0 {
        map.left()
    } else {
        map.left() - GAP - BUTTON
    };
    // Each has its own place, so that clicking once too often does nothing.
    let mut button = |line: f32, is_plus: bool| {
        let top = map.top() + line * (BUTTON + GAP);
        let place = Rect::from_min_size(pos2(left, top), Vec2::splat(BUTTON));
        let (rect, is_clicked) = press(ui, place, Id::unique(("zoom", is_plus)), 6, false);
        let stroke = Stroke::new(2.6, INK);
        let half = Vec2::X * 7.0;
        for half in [half, half.rot90()]
            .into_iter()
            .take(1 + usize::from(is_plus))
        {
            (ui.painter()).line_segment([rect.center() - half, rect.center() + half], stroke);
        }
        is_clicked
    };
    let is_out = page.zoom < ZOOMS && button(0.0, false);
    let is_in = page.zoom > 0 && button(1.0, true);
    if is_out {
        page.zoom += 1;
    } else if is_in {
        page.zoom -= 1;
    }
}

/// What the legend explains.
enum Entry {
    Land(Land),
    /// A deposit, by its place in [`Map::kinds`].
    Deposit(usize),
    Start,
}

const SWATCH: f32 = 18.0;

/// The entries of the legend in lines that fit, and how far from the left each starts.
fn legend(painter: &Painter, map: &Map, zoom: u32, room: f32) -> Vec<Vec<(Entry, String, f32)>> {
    let lands = [(Land::Own, "Yours"), (Land::Other, "Someone else's")];
    let lands = lands.map(|(land, text)| (Entry::Land(land), text.to_owned()));
    let kinds = map.kinds(zoom).into_iter().enumerate();
    let kinds = kinds.map(|(index, mark)| (Entry::Deposit(index), mark.name.clone()));
    let start = (map.shows_start(zoom)).then(|| (Entry::Start, "Start".to_owned()));
    let mut lines = vec![Vec::new()];
    let mut end = 0.0;
    for (entry, text) in lands.into_iter().chain(start).chain(kinds) {
        let wide = SWATCH + 6.0 + width(painter, &text, plain(14.0));
        if end + wide > room && end > 0.0 {
            lines.push(Vec::new());
            end = 0.0;
        }
        let line = lines.last_mut().expect("it starts with one");
        line.push((entry, text, end));
        end += wide + 16.0;
    }
    lines
}

/// Says what the colors and marks mean.
fn draw_legend(painter: &Painter, row: Rect, lines: &[Vec<(Entry, String, f32)>], kinds: &[&Mark]) {
    paper(painter, row, 12.0, PAPER, 1.8, 24);
    for (number, line) in lines.iter().enumerate() {
        let y = row.top() + 4.0 + (number as f32 + 0.5) * LEGEND_LINE;
        for (entry, text, start) in line {
            let at = pos2(row.left() + 12.0 + start, y);
            match entry {
                Entry::Land(land) => {
                    let swatch = Align2::LEFT_CENTER.anchor_size(at, vec2(SWATCH, 10.0));
                    let line = Stroke::new(1.4, INK);
                    painter.rect(swatch, 4.0, land.color(), line, StrokeKind::Middle);
                }
                Entry::Start => draw_start(painter, at + vec2(SWATCH / 2.0, 0.0), 0.9),
                Entry::Deposit(index) => {
                    kinds[*index].draw(painter, at + vec2(SWATCH / 2.0, 0.0), 1.0);
                }
            }
            let at = at + vec2(SWATCH + 6.0, 0.0);
            write(painter, at, text, plain(14.0), f32::INFINITY);
        }
    }
}

/// The chosen plot, its owner, and what can be done with it.
fn draw_chosen(ui: &mut Ui, row: Rect, page: &mut LandPage, map: &Map) {
    let land = map.land(page.chosen);
    let style = strong(15.0);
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
        // Too far away to change anything.
        _ if !map.is_near(page.chosen) => title(land, page.owner.as_deref()),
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

/// Draws the sign at the top, or below the small map if it would cover that.
pub fn draw_sign(painter: &Painter, screen: Rect, map: Option<Rect>, text: &str, strength: f32) {
    let mut painter = painter.clone();
    painter.multiply_opacity(strength);
    let style = strong(26.0);
    let wide = (width(&painter, text, style)).min(screen.width() - 80.0);
    let size = vec2(wide + 48.0, 54.0);
    let mut place = Align2::CENTER_TOP.anchor_size(screen.center_top() + vec2(0.0, 34.0), size);
    if let Some(map) = map.filter(|map| map.expand(10.0).intersects(place)) {
        place = place.translate(vec2(0.0, map.bottom() + 12.0 - place.top()));
    }
    let shadow = place.translate(vec2(0.0, 4.0)).expand(1.0);
    painter.rect_filled(shadow, 17.0, INK.gamma_multiply(0.35));
    paper(&painter, place, 16.0, PAPER, 2.6, 31);
    let at = place.left_center() + vec2(24.0, 0.0);
    write(&painter, at, text, style, wide + 1.0);
}

#[cfg(test)]
pub mod tests {
    use std::time::Duration;

    use egui::Shape;

    use super::*;
    use crate::screens::map::tests::{HERE, Sample, point};
    use crate::screens::menu::tests::Page;
    use crate::screens::page;

    const YAW: f32 = 0.4;

    fn page(owners: &[(i32, i32, u32)], missing: &[(i32, i32)]) -> Page {
        turned_page(YAW, owners, missing)
    }

    fn turned_page(yaw: f32, owners: &[(i32, i32, u32)], missing: &[(i32, i32)]) -> Page {
        let sample = LandPage::sample(HERE, None, None);
        Page {
            map: Sample::new(yaw, owners, missing).map,
            ..Page::of(page::Page::Land(Box::new(sample)))
        }
    }

    fn land(page: &mut Page) -> &mut LandPage {
        match &mut page.page {
            page::Page::Land(land) => land,
            _ => panic!("this is not the page for land"),
        }
    }

    /// Clicks so many blocks from the player.
    fn click_place(page: &mut Page, yaw: f32, x: f32, z: f32) {
        let shapes = page.shapes(Vec::new()).into_iter();
        let shapes: Vec<Shape> = shapes.map(|clipped| clipped.shape).collect();
        page.click_at(point(&shapes, yaw, glam::vec2(x, z)));
    }

    /// Clicks a plot of the map, counted from the one of the player, who looks this way.
    pub fn click_plot(page: &mut Page, yaw: f32, x: i32, z: i32) {
        let [x, z] = [x, z].map(|plots| (plots * PLOT_SIZE as i32) as f32);
        click_place(page, yaw, x, z);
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

        click_plot(&mut page, YAW, -2, 1);
        page.click("Claim");
        assert_eq!(
            land(&mut page).take_choice(),
            Some(LandUse::Claim(plot(-2, 1)))
        );

        // Nothing can be done with the land of someone else.
        click_plot(&mut page, YAW, 0, -2);
        land(&mut page).owner = Some("Ben".to_owned());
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
        click_plot(&mut page, YAW, 1, 0);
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
    fn a_click_finds_the_plot_whichever_way_the_player_looks() {
        for yaw in [0.0, 0.4, 1.6, 3.0, 4.5, -1.2] {
            let mut page = turned_page(yaw, &[], &[]);
            for (x, z) in [(2, 0), (0, -2), (-1, 2), (-2, -1), (1, 1)] {
                click_plot(&mut page, yaw, x, z);
                assert_eq!(land(&mut page).chosen, HERE + IVec2::new(x, z), "{yaw}");
                // Near a corner of the plot, from its middle.
                let near = |plots: i32| plots as f32 * 32.0 - 14.0;
                click_place(&mut page, yaw, near(x + 1), near(z));
                assert_eq!(land(&mut page).chosen, HERE + IVec2::new(x + 1, z), "{yaw}");
            }
        }
    }

    #[test]
    fn land_that_is_not_explored_or_not_here_is_not_chosen() {
        let mut page = page(&[(2, 1, 7), (3, 2, 7)], &[(2, 1)]);
        click_plot(&mut page, YAW, 2, 1);
        assert_eq!(land(&mut page).chosen, HERE);
        // On the map, and not explored.
        click_place(&mut page, YAW, 0.0, -115.0);
        assert_eq!(land(&mut page).chosen, HERE);
        // Beside the map.
        click_place(&mut page, YAW, 0.0, -140.0);
        assert_eq!(land(&mut page).chosen, HERE);
        click_place(&mut page, YAW, 0.0, -90.0);
        assert_eq!(land(&mut page).chosen, HERE + IVec2::new(0, -3));
    }

    fn turn_wheel(page: &mut Page, unit: MouseWheelUnit, y: f32) {
        page.shapes(vec![Event::MouseWheel {
            unit,
            delta: vec2(0.0, y),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Default::default(),
        }]);
    }

    #[test]
    fn the_wheel_and_the_buttons_zoom_step_by_step() {
        let mut page = page(&[], &[]);
        let (line, point) = (MouseWheelUnit::Line, MouseWheelUnit::Point);
        for (unit, y, zoom) in [
            (line, 1.0, 0),
            (line, -1.0, 1),
            // Two fingers.
            (point, -SWIPE / 2.0, 1),
            (point, -SWIPE / 2.0, 2),
            (line, -9.0, ZOOMS),
            (line, 1.0, ZOOMS - 1),
            (line, 9.0, 0),
        ] {
            turn_wheel(&mut page, unit, y);
            assert_eq!(land(&mut page).zoom, zoom, "{y}");
        }

        // The upper button zooms out, and the lower one in. Once too often does nothing.
        let buttons = |page: &mut Page, line: f32| {
            let screen = Rect::from_min_size(pos2(0.0, 0.0), page.size).shrink(16.0);
            let one_line = CHOSEN + LEGEND_LINE + 8.0 + 2.0 * GAP + 4.0;
            let side = if land(page).zoom == 0 {
                LARGEST_MAP - BUTTON - GAP
            } else {
                screen.height() - one_line
            };
            let left = screen.right() - side - GAP - BUTTON;
            pos2(left, screen.top() + line * (BUTTON + GAP)) + Vec2::splat(BUTTON / 2.0)
        };
        for (line, zoom) in [
            (0.0, 1),
            (0.0, 2),
            (0.0, 3),
            (0.0, 3),
            (1.0, 2),
            (1.0, 1),
            (1.0, 0),
        ] {
            let at = buttons(&mut page, line);
            page.click_at(at);
            assert_eq!(land(&mut page).zoom, zoom);
        }
    }

    #[test]
    fn far_land_can_be_looked_at_but_not_changed() {
        for (owner, title) in [(0, "Your land"), (7, "Land of Ben")] {
            // Explored, but its blocks are not here, as if it were far away.
            let mut page = page(&[(2, 1, owner)], &[(2, 1), (1, 2)]);
            land(&mut page).zoom = 1;
            page.shapes(Vec::new());
            for (plot, title) in [((2, 1), title), ((1, 2), "Open land")] {
                land(&mut page).chosen = HERE + IVec2::from(plot);
                land(&mut page).owner = (title == "Land of Ben").then(|| "Ben".to_owned());
                assert!(page.has(title));
                assert!(!page.has("Claim") && !page.has("Give up"));
            }
            land(&mut page).chosen = HERE;
            assert!(page.has("Claim"));
        }
    }

    const WINDOWS: [(f32, f32); 7] = [
        (1280.0, 720.0),
        (2560.0, 1440.0),
        (800.0, 600.0),
        (760.0, 500.0),
        (640.0, 360.0),
        (384.0, 700.0),
        (300.0, 640.0),
    ];

    #[test]
    fn the_sign_covers_no_part_of_the_map() {
        for (width, height) in WINDOWS {
            let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(width, height));
            // The longest name has 24 characters.
            for text in [
                "Open land",
                "Land of Ben",
                "Land of Bartholomew the Builder",
            ] {
                for is_hidden in [false, true] {
                    let mut map = Sample::new(YAW, &[], &[]).map;
                    map.is_hidden = is_hidden;
                    let input = egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    };
                    let mut output = egui::Context::default().run_ui(input, |ui| {
                        let place = map.small_place(screen);
                        draw_sign(ui.painter(), screen, place, text, 1.0);
                    });
                    output.textures_delta.clear();
                    let mut sign = Rect::NOTHING;
                    for clipped in output.shapes {
                        sign = sign.union(clipped.shape.visual_bounding_rect());
                    }
                    assert!(screen.contains_rect(sign), "{screen}: {text} at {sign}");
                    match map.small_place(screen) {
                        Some(map) => assert!(!map.expand(3.0).intersects(sign), "{screen}: {text}"),
                        // Then it stays at the top.
                        None => assert!(sign.top() < 40.0),
                    }
                }
            }
        }
    }

    #[test]
    fn the_page_fits_in_all_windows() {
        let refusal = (reason(game_proto::Refusal::PlotApart), 1.0);
        for (asks, refusal) in [(false, None), (true, None), (false, Some(refusal))] {
            for (width, height) in WINDOWS {
                let mut page = page(&[(0, 0, 0)], &[]);
                page.size = vec2(width, height);
                for zoom in [0, 1, ZOOMS] {
                    // The check also turns the wheel.
                    land(&mut page).zoom = zoom;
                    land(&mut page).asks = asks;
                    land(&mut page).refusal = refusal;
                    page.assert_nothing_overlaps();
                }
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
