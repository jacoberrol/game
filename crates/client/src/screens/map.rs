//! The round map in the corner, with the land that the player has explored, deposits and players. It
//! turns, so that the player always looks up. Zoomed out, the map is a square of up to the whole world
//! with north at the top.

use std::collections::{HashMap, HashSet};
use std::f32::consts::TAU;
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::Instant;

use egui::epaint::Vertex;
use egui::{
    Color32, ColorImage, Mesh, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, TextureHandle,
    TextureOptions, Vec2, pos2, vec2,
};
use game_core::block::BlockState;
use game_core::catalog::{Catalog, Color, ItemNumbers, Pattern};
use game_core::{PLOT_SIZE, WORLD_SIZE};
use game_draw::{Terrain, colored_look};
use glam::IVec2;
use serde::Deserialize;

use crate::game::explored::{self, CELL, Deposits, Explored, IN_PLOT, Look};
use crate::game::session::{Land, Owners};
use crate::screens::overlay::{INK, PAPER};
use crate::screens::page::{strong, width, write};

/// The numbers in `data/map.toml`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub explored_distance: f32,
    pub reach: f32,
}

pub static SETTINGS: LazyLock<Settings> = LazyLock::new(|| {
    toml::from_str(include_str!("../../../../data/map.toml")).expect("a test reads it")
});

const SIZE: i32 = PLOT_SIZE as i32;
/// How many plots the picture has along each side. It goes around: a plot that comes into it on one
/// side takes the place of one that left on the other, so nothing else has to be drawn again.
const ACROSS: i32 = 11;
/// How many plots to draw in one frame. The others follow.
pub const TILES: usize = 2;

/// How often the map can be zoomed out. Each time it shows twice as much along each side, and at last
/// the whole world.
pub const ZOOMS: u32 = 3;
const WORLD: f32 = WORLD_SIZE as f32;
/// If more plots than this have changed, the whole map of the world is drawn again, which is faster.
const MOST_PARTS: usize = 256;
/// How round the corners of the square map are.
const CORNER: f32 = 14.0;

const UNEXPLORED: Color32 = Color32::from_rgb(176, 173, 170);
/// Explored land that the player has not seen since the look of land is kept.
const PLAIN: Color32 = Color32::from_rgb(222, 208, 170);
/// The size of the small map, if the window has room for it.
const SMALL: f32 = 224.0;
const MARGIN: f32 = 16.0;
/// To find out what a map shows, which does not depend on its place or size.
const ANYWHERE: Rect = Rect::from_min_max(Pos2::ZERO, pos2(SMALL, SMALL));

const HERD: Color32 = Color32::from_rgb(244, 234, 212);
/// For other players, and for north.
const OTHER: Color32 = Color32::from_rgb(84, 116, 146);
const NORTH: Color32 = Color32::from_rgb(196, 62, 40);
/// For the player.
const BRIGHT: Color32 = Color32::from_rgb(255, 74, 44);
/// For the other directions.
const SIDES: Color32 = Color32::from_rgb(112, 84, 80);

/// How a deposit or a herd is shown.
pub struct Mark {
    /// Of the item, or what else it is.
    id: String,
    pub name: String,
    letter: String,
    color: Color32,
}

/// Everything that decides how a plot looks on the map.
#[derive(Clone, Copy, PartialEq)]
struct State {
    /// The number of the last change of its blocks, or `None` if it is not here.
    change: Option<u64>,
    /// How many cells are explored in it and just around it.
    explored: u32,
    /// Of the plot, and of those to the north, east, south and west.
    owners: [Option<(u32, Land)>; 5],
}

struct Tile {
    plot: IVec2,
    /// `None` if it is blank, because there was no time to draw it.
    state: Option<State>,
}

pub struct Map {
    /// The player does not want to see the small map.
    pub is_hidden: bool,
    pub explored: Explored,
    /// By block number: the color from far above, or `None` for what is not shown.
    colors: Vec<Option<Color>>,
    /// By block number, for deposits.
    marks: Vec<Option<Mark>>,
    /// For herds.
    herd: Mark,
    /// What is where in the picture.
    tiles: Vec<Option<Tile>>,
    /// Parts of the picture that are not on the graphics card yet, at most one for each place.
    new: Vec<(IVec2, ColorImage)>,
    picture: Option<TextureHandle>,
    /// The deposits of the plots in the picture, also where nothing is explored.
    deposits: HashMap<IVec2, Deposits>,
    /// Who owned what in the last frame.
    owners: Owners,
    /// The whole world with one pixel for each cell, once the player has zoomed out.
    world: Option<TextureHandle>,
    /// Plots that have changed since they were drawn into that.
    stale: HashSet<IVec2>,
    /// Where the player is, or `None` before there is a game.
    here: Option<glam::Vec2>,
    yaw: f32,
    others: Vec<glam::Vec2>,
}

/// Where the map is on the screen, and what is in its middle.
#[derive(Clone, Copy)]
struct View {
    center: Pos2,
    radius: f32,
    /// How wide the ring of paper around it is, with the letters.
    rim: f32,
    /// The place in the middle.
    middle: glam::Vec2,
    /// How many blocks it shows in each direction.
    reach: f32,
    yaw: f32,
    /// Otherwise it is a square, whose sides are twice the radius.
    is_round: bool,
}

impl View {
    /// Points for each block.
    fn scale(&self) -> f32 {
        self.radius / self.reach
    }

    /// How far away the edge is that goes through a point, which is given from the middle.
    fn distance(&self, away: Vec2) -> f32 {
        if self.is_round {
            away.length()
        } else {
            away.abs().max_elem()
        }
    }

    fn square(&self) -> Rect {
        Rect::from_center_size(self.center, Vec2::splat(2.0 * self.radius))
    }

    /// From blocks to points. Where the player looks is up.
    fn turn(&self, away: glam::Vec2) -> Vec2 {
        let (sin, cos) = self.yaw.sin_cos();
        self.scale() * vec2(away.x * cos + away.y * sin, away.y * cos - away.x * sin)
    }

    fn on_screen(&self, place: glam::Vec2) -> Pos2 {
        self.center + self.turn(place - self.middle)
    }

    /// The place in the world that is shown here, unless this is not on the map.
    fn in_world(&self, at: Pos2) -> Option<glam::Vec2> {
        let away = (at - self.center) / self.scale();
        let (sin, cos) = self.yaw.sin_cos();
        let turned = glam::vec2(away.x * cos - away.y * sin, away.y * cos + away.x * sin);
        (self.distance(at - self.center) <= self.radius).then(|| self.middle + turned)
    }

    /// Draws the part of a line between two places that is on the map.
    fn line(&self, painter: &Painter, ends: [glam::Vec2; 2], stroke: Stroke) {
        let [from, to] = ends.map(|end| self.on_screen(end) - self.center);
        if !self.is_round {
            let ends = [from, to].map(|end| self.center + end);
            (painter.with_clip_rect(self.square())).line_segment(ends, stroke);
            return;
        }
        let along = to - from;
        // Where the line crosses the edge.
        let length = along.length_sq();
        let nearest = -from.dot(along) / length;
        let away = (from + nearest * along).length_sq();
        let half = ((self.radius * self.radius - away) / length)
            .max(0.0)
            .sqrt();
        let (start, end) = ((nearest - half).max(0.0), (nearest + half).min(1.0));
        if start < end {
            let ends = [start, end].map(|part| self.center + from + part * along);
            painter.line_segment(ends, stroke);
        }
    }
}

fn mix(from: Color32, to: Color32, part: f32) -> Color32 {
    let [from, to] = [from, to].map(|color| [color.r(), color.g(), color.b()].map(f32::from));
    let [r, g, b] = [0, 1, 2].map(|at| egui::lerp(from[at]..=to[at], part).round() as u8);
    Color32::from_rgb(r, g, b)
}

/// The plot itself, and those to the north, east, south and west.
const SIDES_OF_PLOT: [IVec2; 5] = [IVec2::ZERO, IVec2::NEG_Y, IVec2::X, IVec2::Y, IVec2::NEG_X];

/// Colors a part of a plot like its owner, and stronger along the sides where the next plot belongs to
/// another one. `at` is the place in the plot, which is so many parts wide, and `border` is counted
/// in the same way.
fn tint(
    color: Color32,
    owners: &[Option<(u32, Land)>; 5],
    at: IVec2,
    wide: i32,
    border: i32,
) -> Color32 {
    let Some((owner, land)) = owners[0] else {
        return color;
    };
    let away = [at.y, wide - 1 - at.x, wide - 1 - at.y, at.x];
    let is_border = (away.iter().zip(&owners[1..]))
        .any(|(away, next)| *away < border && next.map(|(next, _)| next) != Some(owner));
    mix(color, land.color(), if is_border { 1.0 } else { 0.45 })
}

/// The place of a plot in the picture, counted in plots.
fn slot(plot: IVec2) -> IVec2 {
    plot.rem_euclid(IVec2::splat(ACROSS))
}

impl Map {
    pub fn new(path: Option<PathBuf>) -> Self {
        Self {
            is_hidden: false,
            explored: Explored::open(path),
            colors: Vec::new(),
            marks: Vec::new(),
            herd: Mark {
                id: "herd".to_owned(),
                name: "Herd".to_owned(),
                letter: "H".to_owned(),
                color: HERD,
            },
            tiles: Vec::new(),
            new: Vec::new(),
            picture: None,
            deposits: HashMap::new(),
            owners: Owners::new(),
            world: None,
            stale: HashSet::new(),
            here: None,
            yaw: 0.0,
            others: Vec::new(),
        }
    }

    /// Starts again in a new game, where blocks can be others. What is explored stays.
    pub fn start(&mut self, catalog: &Catalog, numbers: &ItemNumbers) {
        (self.colors, self.marks) = (vec![None], vec![None]);
        for (_, id) in numbers.entries() {
            let item = catalog.item(id);
            let block = item.and_then(|item| Some((item, item.block.as_ref()?)));
            let look = colored_look(block.and_then(|(_, block)| block.look.as_ref()), id);
            let is_shown = block.is_some() && look.pattern != Some(Pattern::Plant);
            self.colors.push(is_shown.then(|| look.colors[0]));
            // Nobody can dig deposits. The bottom of the world is like that too, but retired, as are
            // kinds of deposits that are only in old worlds.
            let deposit = block.filter(|(item, block)| block.dig.is_none() && !item.retired);
            self.marks.push(deposit.map(|(item, _)| {
                let lumps = look.lumps.as_ref().map(|lumps| lumps.color);
                let Color([r, g, b]) = lumps.unwrap_or(look.colors[0]);
                Mark {
                    id: item.id.clone(),
                    name: item.name.clone(),
                    letter: item.name.chars().take(1).collect(),
                    color: Color32::from_rgb(r, g, b),
                }
            }));
        }
        self.tiles = (0..ACROSS * ACROSS).map(|_| None).collect();
        self.new.clear();
        self.deposits.clear();
        self.picture = None;
    }

    /// The player enters the world with this identity, where new players start here.
    pub fn enter(&mut self, world: u64, start: glam::Vec2) {
        if self.explored.enter(world, start) {
            // Made again without what was explored.
            self.world = None;
        }
    }

    /// The player is here. Explores the land around, also while the map is hidden.
    pub fn explore(&mut self, here: glam::Vec2, now: Instant) {
        self.here = Some(here);
        (self.explored).explore(here, SETTINGS.explored_distance, now);
    }

    /// Follows what the map shows, and draws at most `limit` plots that are new or changed, the
    /// nearest first. Also remembers how they look, so it is needed while the map is hidden too.
    pub fn show(
        &mut self,
        terrain: &Terrain,
        owners: &Owners,
        yaw: f32,
        others: Vec<glam::Vec2>,
        limit: usize,
    ) {
        (self.yaw, self.others) = (yaw, others);
        if self.owners != *owners {
            let both = self.owners.keys().chain(owners.keys());
            let changed = both.filter(|plot| self.owners.get(plot) != owners.get(plot));
            // The borders of the plots around them can be others too.
            self.stale
                .extend(changed.flat_map(|plot| SIDES_OF_PLOT.map(|side| *plot + side)));
            self.owners.clone_from(owners);
        }
        let Some(here) = self.here else { return };
        let middle = (here / SIZE as f32).floor().as_ivec2();
        let near = |plot: IVec2| (plot - middle).abs().max_element() <= ACROSS / 2;
        self.deposits.retain(|plot, _| near(*plot));

        let mut outdated = Vec::new();
        for index in 0..ACROSS * ACROSS {
            let plot = middle - ACROSS / 2 + IVec2::new(index % ACROSS, index / ACROSS);
            let state = State {
                change: terrain.last_change(plot),
                explored: self.count_explored(plot),
                owners: self.owners_around(plot),
            };
            let tile = self.tiles[Self::index(plot)].as_ref();
            let tile = tile.filter(|tile| tile.plot == plot);
            if tile.is_none_or(|tile| tile.state != Some(state)) {
                outdated.push((plot, state, tile.is_none()));
            }
        }
        outdated.sort_by_key(|(plot, ..)| plot.distance_squared(middle));
        let mut left = limit;
        for (plot, state, is_other) in outdated {
            let is_blank = state.change.is_none() || state.explored == 0;
            let state = if is_blank {
                Some(state)
            } else if left > 0 {
                left -= 1;
                let old = self.tiles[Self::index(plot)].as_ref();
                let old = old.filter(|old| old.plot == plot).and_then(|old| old.state);
                // Blocks change less often than what is explored.
                if old.is_none_or(|old| old.change != state.change)
                    || !self.deposits.contains_key(&plot)
                {
                    self.deposits
                        .insert(plot, self.find_deposits(terrain, plot));
                }
                let (tile, looks) = self.tile(terrain, plot, &state);
                self.add_new(plot, tile);
                self.explored.see(plot, &looks, &self.deposits[&plot]);
                Some(state)
            } else if is_other {
                None
            } else {
                continue;
            };
            if is_blank || state.is_none() {
                let blank = ColorImage::filled([SIZE as usize; 2], UNEXPLORED);
                self.add_new(plot, blank);
            }
            self.stale.insert(plot);
            self.tiles[Self::index(plot)] = Some(Tile { plot, state });
        }
    }

    /// Draws a plot into the picture the next time that it is shown.
    fn add_new(&mut self, plot: IVec2, tile: ColorImage) {
        self.new.retain(|(other, _)| slot(*other) != slot(plot));
        self.new.push((plot, tile));
    }

    fn owners_around(&self, plot: IVec2) -> [Option<(u32, Land)>; 5] {
        SIDES_OF_PLOT.map(|side| self.owners.get(&(plot + side)).copied())
    }

    fn index(plot: IVec2) -> usize {
        let slot = slot(plot);
        (slot.y * ACROSS + slot.x) as usize
    }

    /// How many cells are explored in a plot and in the row around it.
    fn count_explored(&self, plot: IVec2) -> u32 {
        let corner = plot * (SIZE / CELL);
        let cells = || -1..=SIZE / CELL;
        let all = cells().flat_map(|y| cells().map(move |x| corner + IVec2::new(x, y)));
        all.filter(|cell| self.explored.has(*cell)).count() as u32
    }

    /// How strongly the land at a place is shown. It fades out towards the edge of what is explored.
    fn strength(&self, place: IVec2) -> f32 {
        if !self.explored.has_place(place) {
            return 0.0;
        }
        let at = (place.as_vec2() + 0.5) / CELL as f32 - 0.5;
        let (cell, part) = (at.floor().as_ivec2(), at.fract_gl());
        let has = |x, y| f32::from(self.explored.has(cell + IVec2::new(x, y)));
        let north = egui::lerp(has(0, 0)..=has(1, 0), part.x);
        let south = egui::lerp(has(0, 1)..=has(1, 1), part.x);
        (2.0 * egui::lerp(north..=south, part.y) - 1.0).clamp(0.0, 1.0)
    }

    /// One pixel for each block, with light and shade at steps. The light comes from the north. And the
    /// look of each explored cell, without its owner.
    fn tile(
        &self,
        terrain: &Terrain,
        plot: IVec2,
        state: &State,
    ) -> (ColorImage, Vec<Option<Look>>) {
        let top = |place: IVec2| {
            (terrain.blocks_below_sky(place)).find_map(|(y, block)| {
                let number = BlockState::of(block).number;
                (*self.colors.get(usize::from(number))?).map(|color| (y, color))
            })
        };
        let size = SIZE as usize;
        let mut pixels = vec![UNEXPLORED; size * size];
        // The sum of the colors, and of how many.
        let mut cells = vec![([0; 3], 0); (IN_PLOT * IN_PLOT) as usize];
        for x in 0..SIZE {
            let mut north = top(plot * SIZE + IVec2::new(x, -1));
            for z in 0..SIZE {
                let place = plot * SIZE + IVec2::new(x, z);
                let here = top(place);
                let step = here
                    .zip(north)
                    .map_or(0, |((here, _), (north, _))| here - north);
                north = here;
                let Some((_, Color(color))) = here.filter(|_| self.explored.has_place(place))
                else {
                    continue;
                };
                let light = match step.signum() {
                    -1 => 0.84,
                    1 => 1.1,
                    _ => 1.0,
                };
                let lit = |light: f32| color.map(|part| (f32::from(part) * light).min(255.0) as u8);
                let (sum, count) = &mut cells[(z / CELL * IN_PLOT + x / CELL) as usize];
                // Most of a hill has no step, so those that it has must show more from far away.
                let far = lit(1.0 + 2.5 * (light - 1.0));
                *sum = [0, 1, 2].map(|part| sum[part] + u32::from(far[part]));
                *count += 1;
                let [r, g, b] = lit(light);
                let at = IVec2::new(x, z);
                let color = tint(Color32::from_rgb(r, g, b), &state.owners, at, SIZE, 2);
                let index = (z * SIZE + x) as usize;
                pixels[index] = mix(UNEXPLORED, color, self.strength(place));
            }
        }
        let look = |(sum, count): ([u32; 3], u32)| {
            (count > 0).then(|| sum.map(|part| (part / count) as u8))
        };
        let looks = cells.into_iter().map(look).collect();
        (ColorImage::new([size; 2], pixels), looks)
    }

    /// The colors of a plot on the map of the world.
    fn plot_in_world(&self, plot: IVec2) -> Vec<Color32> {
        let owners = self.owners_around(plot);
        let cells = 0..IN_PLOT * IN_PLOT;
        cells
            .map(|index| {
                let at = IVec2::new(index % IN_PLOT, index / IN_PLOT);
                let cell = plot * IN_PLOT + at;
                if !self.explored.has(cell) {
                    return UNEXPLORED;
                }
                let look = (self.explored.look(cell))
                    .map_or(PLAIN, |[r, g, b]| Color32::from_rgb(r, g, b));
                tint(look, &owners, at, IN_PLOT, 1)
            })
            .collect()
    }

    /// The deposits of a plot. Each lies in one plot, and has the size of several blocks.
    fn find_deposits(&self, terrain: &Terrain, plot: IVec2) -> Deposits {
        let mut found: HashMap<u16, (glam::Vec2, f32)> = HashMap::new();
        for (x, z) in (0..SIZE).flat_map(|x| (0..SIZE).map(move |z| (x, z))) {
            let place = plot * SIZE + IVec2::new(x, z);
            let deposit = terrain.blocks_below_sky(place).find_map(|(_, block)| {
                let number = BlockState::of(block).number;
                self.mark(number).map(|_| number)
            });
            if let Some(number) = deposit {
                let (sum, count) = found.entry(number).or_default();
                (*sum, *count) = (*sum + place.as_vec2() + 0.5, *count + 1.0);
            }
        }
        let middle = |(number, (sum, count))| Some((self.mark(number)?.id.clone(), sum / count));
        let mut deposits: Vec<_> = found.into_iter().filter_map(middle).collect();
        deposits.sort_by(|(one, _), (other, _)| one.cmp(other));
        deposits
    }

    fn mark(&self, number: u16) -> Option<&Mark> {
        self.marks.get(usize::from(number))?.as_ref()
    }

    /// The marks of deposits and herds found in the land that this map shows, and where they are.
    fn deposits(&self, view: View) -> impl Iterator<Item = (&Mark, glam::Vec2)> {
        let shown = move |at: glam::Vec2| view.distance(view.turn(at - view.middle)) < view.radius;
        let deposits = self.explored.deposits().filter_map(|(id, at)| {
            let mut marks = self.marks.iter().flatten();
            Some((marks.find(|mark| mark.id == *id)?, *at))
        });
        let herds = self.explored.herds().map(|at| (&self.herd, at));
        (deposits.chain(herds)).filter(move |(_, at)| shown(*at))
    }

    /// Where new players start, if this map shows that. The round one never does.
    fn start_in(&self, view: &View) -> Option<glam::Vec2> {
        let start = self.explored.start().filter(|_| !view.is_round)?;
        (view.distance(view.turn(start - view.middle)) < view.radius).then_some(start)
    }

    pub fn shows_start(&self, zoom: u32) -> bool {
        (self.view(ANYWHERE, zoom)).is_some_and(|view| self.start_in(&view).is_some())
    }

    /// Each kind of deposit that is on the map, once, and herds.
    pub fn kinds(&self, zoom: u32) -> Vec<&Mark> {
        let view = self.view(ANYWHERE, zoom);
        let marks = view.into_iter().flat_map(|view| self.deposits(view));
        let mut marks: Vec<_> = marks.map(|(mark, _)| mark).collect();
        marks.sort_by_key(|mark| &mark.name);
        marks.dedup_by_key(|mark| &mark.name);
        marks
    }

    /// Whose land it is.
    pub fn land(&self, plot: IVec2) -> Land {
        (self.owners.get(&plot)).map_or(Land::Open, |(_, land)| *land)
    }

    /// Whether a plot is so near that the player can claim it or give it up.
    pub fn is_near(&self, plot: IVec2) -> bool {
        let tile = self.tiles.get(Self::index(plot)).and_then(Option::as_ref);
        tile.is_some_and(|tile| {
            tile.plot == plot && tile.state.is_some_and(|state| state.change.is_some())
        })
    }

    /// The plot that is shown at a point of a map with this place, if that is explored. Not zoomed out,
    /// it also has to be here.
    pub fn plot_at(&self, map: Rect, zoom: u32, at: Pos2) -> Option<IVec2> {
        let place = self.view(map, zoom)?.in_world(at)?.floor().as_ivec2();
        let plot = place.div_euclid(IVec2::splat(SIZE));
        let is_shown = zoom > 0 || self.is_near(plot);
        (is_shown && self.explored.has_place(place)).then_some(plot)
    }

    /// `zoom` is how often the map is zoomed out.
    fn view(&self, map: Rect, zoom: u32) -> Option<View> {
        let rim = (0.072 * map.width()).clamp(11.0, 22.0);
        let here = self.here?;
        let is_round = zoom == 0;
        let reach = if is_round {
            SETTINGS.reach
        } else {
            WORLD / 2.0 / 2_f32.powi(ZOOMS as i32 - zoom as i32)
        };
        Some(View {
            center: map.center(),
            radius: map.width() / 2.0 - rim,
            rim,
            middle: if is_round {
                here
            } else {
                here.clamp(glam::Vec2::splat(reach), glam::Vec2::splat(WORLD - reach))
            },
            reach,
            yaw: if is_round { self.yaw } else { 0.0 },
            is_round,
        })
    }

    /// Where the small map is, or `None` if it is hidden or there is no game yet.
    pub fn small_place(&self, screen: Rect) -> Option<Rect> {
        let size = SMALL.min(0.3 * screen.size().min_elem());
        let corner = screen.right_top() + vec2(-MARGIN - size, MARGIN);
        let is_shown = !self.is_hidden && self.here.is_some();
        is_shown.then(|| Rect::from_min_size(corner, Vec2::splat(size)))
    }

    /// Draws the map into a corner, unless it is hidden.
    pub fn draw_small(&mut self, painter: &Painter, screen: Rect) {
        if let Some(map) = self.small_place(screen) {
            self.draw(painter, map, 0, None);
        }
    }

    /// Draws the map into a square. With a chosen plot, the borders of all plots are shown.
    pub fn draw(&mut self, painter: &Painter, map: Rect, zoom: u32, chosen: Option<IVec2>) {
        let (Some(view), Some(here)) = (self.view(map, zoom), self.here) else {
            return;
        };
        let View {
            center,
            radius,
            rim,
            ..
        } = view;
        let shadow = vec2(0.0, 4.0);
        if view.is_round {
            painter.circle_filled(
                center + shadow,
                radius + rim + 1.0,
                INK.gamma_multiply(0.35),
            );
            painter.circle_filled(center, radius + rim, PAPER);
            self.draw_picture(painter, &view);
        } else {
            let shadow = map.translate(shadow).expand(1.0);
            painter.rect_filled(shadow, CORNER + 1.0, INK.gamma_multiply(0.35));
            painter.rect_filled(map, CORNER, PAPER);
            self.draw_world(painter, &view);
        }

        if let Some(chosen) = chosen {
            draw_plots(painter, &view, chosen);
        }
        // Words and marks stay easy to read on a small map.
        let scale = if view.is_round {
            (radius / 97.0).clamp(0.8, 1.35)
        } else {
            (radius / 250.0).clamp(0.8, 1.1)
        };
        // Always in the same order, so that marks over each other do not change places.
        let mut deposits: Vec<_> = self.deposits(view).collect();
        deposits.sort_by(|(_, one), (_, other)| {
            (one.x.total_cmp(&other.x)).then(one.y.total_cmp(&other.y))
        });
        let mut drawn: Vec<(&Mark, Pos2)> = Vec::new();
        let apart = if view.is_round { 0.0 } else { 16.0 * scale };
        for (mark, at) in deposits {
            let mut at = view.on_screen(at);
            let covers = |at: Pos2, there: Pos2| at.distance(there) < apart;
            // One mark is enough for several of the same kind that would cover each other.
            let is_same = |(other, there): &(&Mark, _)| other.id == mark.id && covers(at, *there);
            if view.distance(at - center) >= radius - 6.0 * scale || drawn.iter().any(is_same) {
                continue;
            }
            // One of another kind moves aside.
            for (_, there) in &drawn {
                if covers(at, *there) {
                    at = *there + apart * (at - *there).normalized();
                }
            }
            mark.draw(painter, at, scale);
            drawn.push((mark, at));
        }
        if let Some(start) = self.start_in(&view) {
            draw_start(painter, view.on_screen(start), scale);
        }
        draw_directions(painter, &view);

        for other in &self.others {
            let away = view.on_screen(*other) - center;
            // Whoever is farther away is at the edge.
            let most = radius - 6.0 * scale;
            let away = away * (most / view.distance(away)).min(1.0);
            draw_other(painter, center + away, scale);
        }
        let at = view.on_screen(here);
        if !view.is_round {
            draw_look(painter, at, scale, self.yaw);
        }
        draw_player(painter, at, scale);
    }

    /// Draws the map of the world. Only plots that changed are drawn into the picture again.
    fn draw_world(&mut self, painter: &Painter, view: &View) {
        let options = TextureOptions::LINEAR;
        let plots = WORLD_SIZE as i32 / SIZE;
        let mut stale = std::mem::take(&mut self.stale);
        stale.retain(|plot| plot.min_element() >= 0 && plot.max_element() < plots);
        let mut world = self.world.take().filter(|_| stale.len() <= MOST_PARTS);
        if let Some(world) = &mut world {
            for plot in stale {
                let at = plot * IN_PLOT;
                let part = ColorImage::new([IN_PLOT as usize; 2], self.plot_in_world(plot));
                world.set_partial([at.x as usize, at.y as usize], part, options);
            }
        }
        let world = world.unwrap_or_else(|| {
            let side = explored::ACROSS as usize;
            let mut all = ColorImage::filled([side; 2], UNEXPLORED);
            for index in 0..plots * plots {
                let plot = IVec2::new(index % plots, index / plots);
                let first = ((plot.y * explored::ACROSS + plot.x) * IN_PLOT) as usize;
                let part = self.plot_in_world(plot);
                for (row, colors) in part
                    .as_chunks::<{ IN_PLOT as usize }>()
                    .0
                    .iter()
                    .enumerate()
                {
                    let start = first + row * side;
                    all.pixels_mut()[start..start + colors.len()].copy_from_slice(colors);
                }
            }
            painter.ctx().load_texture("world", all, options)
        });
        let corners = [-view.reach, view.reach].map(|away| (view.middle + away) / WORLD);
        let [from, to] = corners.map(|at| pos2(at.x, at.y));
        painter.image(
            world.id(),
            view.square(),
            Rect::from_min_max(from, to),
            Color32::WHITE,
        );
        self.world = Some(world);
    }

    /// Draws the land. The graphics card turns it.
    fn draw_picture(&mut self, painter: &Painter, view: &View) {
        const CORNERS: u32 = 96;
        let options = TextureOptions::LINEAR_REPEAT;
        let picture = self.picture.get_or_insert_with(|| {
            let empty = ColorImage::filled([(ACROSS * SIZE) as usize; 2], UNEXPLORED);
            painter.ctx().load_texture("map", empty, options)
        });
        for (plot, tile) in self.new.drain(..) {
            let at = slot(plot) * SIZE;
            picture.set_partial([at.x as usize, at.y as usize], tile, options);
        }
        let mut mesh = Mesh::with_texture(picture.id());
        // The picture goes around, so any whole number can be taken off.
        let size = (ACROSS * SIZE) as f32;
        let origin = (view.middle / size).floor();
        let mut add = |pos: Pos2, place: glam::Vec2| {
            let uv = place / size - origin;
            mesh.vertices.push(Vertex {
                pos,
                uv: pos2(uv.x, uv.y),
                color: Color32::WHITE,
            });
        };
        add(view.center, view.middle);
        for corner in 0..CORNERS {
            let direction = Vec2::angled(TAU * corner as f32 / CORNERS as f32);
            let at = view.center + 0.999 * view.radius * direction;
            add(at, view.in_world(at).unwrap_or(view.middle));
        }
        for corner in 0..CORNERS {
            mesh.add_triangle(0, corner + 1, (corner + 1) % CORNERS + 1);
        }
        painter.add(mesh);
    }
}

impl Mark {
    pub fn draw(&self, painter: &Painter, at: Pos2, scale: f32) {
        let is_dark = self.color.intensity() < 0.5;
        let letter = strong(11.0 * scale).colored(if is_dark { PAPER } else { INK });
        painter.circle(at, 7.5 * scale, self.color, Stroke::new(1.6, INK));
        let left = at.x - width(painter, &self.letter, letter) / 2.0;
        write(
            painter,
            pos2(left, at.y),
            &self.letter,
            letter,
            f32::INFINITY,
        );
    }
}

fn draw_plots(painter: &Painter, view: &View, chosen: IVec2) {
    let size = SIZE as f32;
    let middle = (view.middle / size).floor();
    // More lines would hide the land.
    let wide = size * view.scale();
    let reach = if wide < 24.0 { 0.0 } else { view.reach };
    let lines = (reach / size).ceil() as i32;
    let stroke = Stroke::new(1.0, INK.gamma_multiply(0.3));
    for line in -lines..=lines + 1 {
        let at = (middle + line as f32) * size;
        let ends = [-reach, reach];
        let from_north = ends.map(|end| glam::vec2(at.x, view.middle.y + end));
        view.line(painter, from_north, stroke);
        let from_west = ends.map(|end| glam::vec2(view.middle.x + end, at.y));
        view.line(painter, from_west, stroke);
    }
    let corners =
        [(0, 0), (1, 0), (1, 1), (0, 1)].map(|(x, z)| (chosen + IVec2::new(x, z)).as_vec2() * size);
    for (width, color) in [(5.6, INK), (2.6, PAPER)] {
        // A small plot must still be seen inside.
        let width = width * (wide / 24.0).clamp(0.7, 1.0);
        for (index, corner) in corners.into_iter().enumerate() {
            let ends = [corner, corners[(index + 1) % 4]];
            view.line(painter, ends, Stroke::new(width, color));
            // Without a gap where two lines meet.
            let at = view.on_screen(corner);
            if view.distance(at - view.center) < view.radius {
                painter.circle_filled(at, width / 2.0, color);
            }
        }
    }
}

/// An arrow behind the circles of the player, for a map where they do not always look up.
fn draw_look(painter: &Painter, at: Pos2, scale: f32, yaw: f32) {
    let ahead = vec2(yaw.sin(), -yaw.cos());
    let side = ahead.rot90();
    let corners = [(23.0, 0.0), (6.0, 9.0), (6.0, -9.0)]
        .map(|(out, aside)| at + scale * (out * ahead + aside * side));
    let line = Stroke::new(1.6, INK);
    painter.add(Shape::convex_polygon(corners.into(), BRIGHT, line));
}

/// A flag where new players start.
pub fn draw_start(painter: &Painter, at: Pos2, scale: f32) {
    let point = |x: f32, y: f32| at + scale * vec2(x, y);
    for (width, color) in [(4.6, INK), (1.8, PAPER)] {
        let ends = [point(-4.0, -9.0), point(-4.0, 8.0)];
        painter.line_segment(ends, Stroke::new(width * scale, color));
    }
    let flag = [point(-2.6, -9.0), point(9.0, -4.8), point(-2.6, -0.6)];
    painter.add(Shape::convex_polygon(
        flag.into(),
        NORTH,
        Stroke::new(1.5, INK),
    ));
}

/// Bright circles around each other. They pulse once a second.
fn draw_player(painter: &Painter, at: Pos2, scale: f32) {
    let time = painter.ctx().input(|input| input.time);
    let pulse = (0.5 + 0.5 * (time * std::f64::consts::TAU).cos()) as f32;
    let glow = Color32::from_rgb(255, 214, 64);
    let around = (10.0 + 3.0 * pulse) * scale;
    painter.circle_filled(at, around, glow.gamma_multiply(0.25 + 0.45 * pulse));
    painter.circle(at, 8.0 * scale, Color32::WHITE, Stroke::new(1.6, INK));
    let middle = mix(BRIGHT, glow, 0.35 * pulse);
    painter.circle_stroke(at, 5.6 * scale, Stroke::new(1.8 * scale, middle));
    painter.circle_filled(at, 2.8 * scale, middle);
}

fn draw_other(painter: &Painter, at: Pos2, scale: f32) {
    let light = Color32::from_rgb(222, 226, 224);
    painter.circle(at, 5.8 * scale, light, Stroke::new(1.3, INK));
    painter.circle_stroke(at, 4.0 * scale, Stroke::new(1.3 * scale, OTHER));
    painter.circle_filled(at, 1.9 * scale, OTHER);
}

/// The four directions, painted on the ring, which turns with the land: a colored part of the ring
/// with a letter, whose top points away from the middle of the map. On the square map, which does not
/// turn, all letters are upright.
fn draw_directions(painter: &Painter, view: &View) {
    let (inner, outer) = (view.radius, view.radius + view.rim);
    let middle = (inner + outer) / 2.0;
    let size = 0.62 * view.rim;
    let directions = [
        (glam::Vec2::NEG_Y, letter_n(), NORTH),
        (glam::Vec2::X, letter_e(), SIDES),
        (glam::Vec2::Y, letter_s(), SIDES),
        (glam::Vec2::NEG_X, letter_w(), SIDES),
    ];
    for (direction, letter, color) in directions {
        let out = view.turn(direction).normalized();
        if !view.is_round {
            let along = size * vec2(out.y.abs(), out.x.abs());
            let ends = [
                view.center + inner * out - along,
                view.center + outer * out + along,
            ];
            let band = Rect::from_two_pos(ends[0], ends[1]);
            painter.rect(band, 0.0, color, Stroke::new(1.4, INK), StrokeKind::Middle);
            draw_letter(painter, letter, band.center(), Vec2::X, size);
            continue;
        }
        let half = 0.95 * size / middle;
        let across = |part: f32| {
            let (sin, cos) = (part * half).sin_cos();
            let out = cos * out + sin * out.rot90();
            [inner, outer].map(|radius| view.center + radius * out)
        };
        const STEPS: u32 = 12;
        let mut band = Mesh::default();
        for step in 0..=STEPS {
            for at in across(2.0 * step as f32 / STEPS as f32 - 1.0) {
                band.colored_vertex(at, color);
            }
            if step > 0 {
                let last = 2 * step + 1;
                band.add_triangle(last - 3, last - 2, last - 1);
                band.add_triangle(last - 2, last - 1, last);
            }
        }
        painter.add(band);
        for end in [-1.0, 1.0] {
            painter.line_segment(across(end), Stroke::new(1.4, INK));
        }
        // Clockwise around the map, which is to the right for a letter.
        draw_letter(
            painter,
            letter,
            view.center + middle * out,
            -out.rot90(),
            size,
        );
    }
    // Over the edges of the land and of the colored parts. A line starts at its radius and goes outwards.
    for (radius, thick, corner) in [(inner, 2.0, 0.0), (outer, 2.4, CORNER)] {
        let stroke = Stroke::new(thick, INK);
        if view.is_round {
            painter.circle_stroke(view.center, radius - thick / 2.0, stroke);
        } else {
            let edge = Rect::from_center_size(view.center, Vec2::splat(2.0 * radius));
            painter.rect_stroke(edge, corner, stroke, StrokeKind::Middle);
        }
    }
}

/// `middle` is where the letter is, and `right` is that direction as seen by who reads it.
fn draw_letter(painter: &Painter, letter: Letter, middle: Pos2, right: Vec2, size: f32) {
    let down = vec2(-right.y, right.x);
    let place = |at: Pos2| middle + size * (at.x * right + at.y * down);
    match letter {
        Letter::Bars(bars) => {
            for bar in bars {
                let corners = bar.map(place).to_vec();
                painter.add(Shape::convex_polygon(corners, PAPER, Stroke::NONE));
            }
        }
        Letter::Line(points) => {
            let points = points.into_iter().map(place).collect();
            painter.add(Shape::line(points, Stroke::new(THICK * size, PAPER)));
        }
    }
}

/// A letter that is drawn as shapes, because text is only sharp and at its exact place while it is
/// upright. It is 1 high, with its middle at 0, and y goes down.
enum Letter {
    /// The corners of straight pieces.
    Bars(Vec<[Pos2; 4]>),
    /// The middle of a line.
    Line(Vec<Pos2>),
}

/// How thick the lines of letters are.
const THICK: f32 = 0.18;

/// A straight piece from the top to the bottom, with level ends.
fn bar(top: f32, bottom: f32, thick: f32) -> [Pos2; 4] {
    let half = thick / 2.0;
    [
        pos2(top - half, -0.5),
        pos2(top + half, -0.5),
        pos2(bottom + half, 0.5),
        pos2(bottom - half, 0.5),
    ]
}

fn letter_n() -> Letter {
    let side = 0.31;
    Letter::Bars(vec![
        bar(-side, -side, THICK),
        bar(0.02 - side, side - 0.02, THICK + 0.04),
        bar(side, side, THICK),
    ])
}

fn letter_e() -> Letter {
    let level = |top: f32, right: f32| {
        let (left, bottom) = (-0.3, top + THICK);
        [
            pos2(left, top),
            pos2(right, top),
            pos2(right, bottom),
            pos2(left, bottom),
        ]
    };
    let upright = THICK / 2.0 - 0.3;
    Letter::Bars(vec![
        bar(upright, upright, THICK),
        level(-0.5, 0.3),
        level(-THICK / 2.0, 0.22),
        level(0.5 - THICK, 0.3),
    ])
}

fn letter_w() -> Letter {
    let ends = [(-0.46, -0.24), (0.0, -0.24), (0.0, 0.24), (0.46, 0.24)];
    Letter::Bars(ends.map(|(top, bottom)| bar(top, bottom, THICK)).into())
}

fn letter_s() -> Letter {
    let half = (1.0 - THICK) / 4.0;
    // From the upper right over the top to the middle. The rest is the same, turned by half a turn.
    let upper = (0..=20).map(|step| {
        let angle = -(20.0 + 250.0 * step as f32 / 20.0).to_radians();
        pos2(0.23 * angle.cos(), half * angle.sin() - half)
    });
    let lower = upper.clone().rev().skip(1);
    Letter::Line(upper.chain(lower.map(|at| pos2(-at.x, -at.y))).collect())
}

#[cfg(test)]
pub mod tests {
    use egui::{Context, RawInput};
    use game_core::catalog::ITEMS;
    use game_core::chunk::Chunk;
    use game_core::movement::Spaces;
    use game_core::position::{BlockPos, PlotPos};
    use game_draw::{Camera, looks};
    use glam::{Vec3, Vec3Swizzles};

    use super::*;

    /// The plot of the player, who is in its middle.
    pub const HERE: IVec2 = IVec2::new(20, 30);
    /// The plot of a herd.
    const MEADOW: IVec2 = IVec2::new(1, -1);
    const DEPOSITS: [(&str, IVec2); 5] = [
        ("coal_deposit", IVec2::new(-1, 1)),
        ("ore_deposit", IVec2::new(1, 1)),
        // Retired, so they are not marked.
        ("fiber_deposit", IVec2::new(2, 0)),
        ("stone_deposit", IVec2::new(-1, -1)),
        // On the map, 115 blocks away, and not explored.
        ("ore_deposit", IVec2::new(2, -3)),
    ];

    pub struct Sample {
        terrain: Terrain,
        catalog: Catalog,
        numbers: ItemNumbers,
        owners: Owners,
        pub map: Map,
    }

    fn middle_of(plot: IVec2) -> glam::Vec2 {
        (plot.as_vec2() + 0.5) * SIZE as f32
    }

    impl Sample {
        /// Flat land with a few deposits. Plots are counted from the one of the player, and the
        /// owner with the number 0 is the player.
        pub fn new(yaw: f32, owners: &[(i32, i32, u32)], missing: &[(i32, i32)]) -> Self {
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
            for (id, plot) in DEPOSITS {
                let corner = (HERE + plot) * SIZE + SIZE / 2 - 4;
                for (x, z) in (0..8).flat_map(|x| (0..8).map(move |z| (x, z))) {
                    let pos = BlockPos::new(corner.x + x, 31, corner.y + z).unwrap();
                    terrain.set_block(pos, numbers.number(id).unwrap());
                }
            }
            let owners = owners.iter().map(|&(x, z, owner)| {
                let land = if owner == 0 { Land::Own } else { Land::Other };
                (HERE + IVec2::new(x, z), (owner, land))
            });
            let mut map = Map::new(None);
            map.start(&catalog, &numbers);
            map.explore(middle_of(HERE), Instant::now());
            let herds = [HERE + MEADOW, HERE + 9].map(|at| PlotPos::new(at.x, at.y).unwrap());
            map.explored.meet(herds);
            let mut sample = Self {
                terrain,
                catalog,
                numbers,
                owners: owners.collect(),
                map,
            };
            sample.show(yaw, usize::MAX);
            sample
        }

        fn show(&mut self, yaw: f32, limit: usize) {
            let others = std::mem::take(&mut self.map.others);
            (self.map).show(&self.terrain, &self.owners, yaw, others, limit);
        }

        /// How many deposits a map shows.
        fn found(&self, zoom: u32) -> usize {
            let view = self.map.view(ANYWHERE, zoom).unwrap();
            self.map.deposits(view).count()
        }

        /// The color of a cell on the map of the world.
        fn far_color(&self, plot: IVec2, x: i32, z: i32) -> Color32 {
            self.map.plot_in_world(plot)[(z * IN_PLOT + x) as usize]
        }

        /// The color of a place in the picture, after all that was drawn so far.
        fn color(&self, place: IVec2) -> Color32 {
            let (plot, at) = (
                place.div_euclid(IVec2::splat(SIZE)),
                place.rem_euclid(IVec2::splat(SIZE)),
            );
            let mut drawn = self.map.new.iter().rev();
            let (_, tile) = drawn.find(|(new, _)| slot(*new) == slot(plot)).unwrap();
            tile.pixels()[(at.y * SIZE + at.x) as usize]
        }
    }

    /// What is ahead of the player and to their right, by the camera.
    fn directions(yaw: f32) -> [glam::Vec2; 2] {
        let camera = Camera::new(Vec3::ZERO, yaw, 0.0);
        [camera.direction().xz(), camera.right().xz()]
    }

    /// Where a place must be on the map that these shapes draw, worked out from the camera.
    pub fn point(shapes: &[Shape], yaw: f32, away: glam::Vec2) -> Pos2 {
        let picture = picture(shapes);
        let (center, edge) = (picture.vertices[0].pos, picture.vertices[1].pos);
        let [ahead, right] = directions(yaw);
        let scale = center.distance(edge) / SETTINGS.reach;
        center + scale * vec2(away.dot(right), -away.dot(ahead))
    }

    fn picture(shapes: &[Shape]) -> &Mesh {
        let mut meshes = shapes.iter().filter_map(|shape| match shape {
            Shape::Mesh(mesh) => Some(&**mesh),
            _ => None,
        });
        meshes.next().unwrap()
    }

    fn small(map: &mut Map) -> Vec<Shape> {
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 720.0));
        let input = RawInput {
            screen_rect: Some(screen),
            ..RawInput::default()
        };
        let mut output =
            Context::default().run_ui(input, |ui| map.draw_small(ui.painter(), screen));
        output.textures_delta.clear();
        output
            .shapes
            .into_iter()
            .map(|clipped| clipped.shape)
            .collect()
    }

    fn letters(shapes: &[Shape]) -> Vec<String> {
        let mut letters: Vec<_> = (shapes.iter())
            .filter_map(|shape| match shape {
                Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            })
            .collect();
        letters.sort();
        // Bold text is there twice.
        letters.dedup();
        letters
    }

    const YAWS: [f32; 6] = [0.0, 0.4, 1.6, 3.0, 4.5, -1.2];

    #[test]
    fn the_picture_and_the_letters_turn_with_the_player() {
        for yaw in YAWS {
            let mut map = Sample::new(yaw, &[], &[]).map;
            let shapes = small(&mut map);
            let mesh = picture(&shapes);
            let center = mesh.vertices[0].pos;
            let [ahead, right] = directions(yaw);
            for vertex in &mesh.vertices {
                let away =
                    (vertex.pos - center) * SETTINGS.reach / mesh.vertices[1].pos.distance(center);
                let place = middle_of(HERE) + away.x * right - away.y * ahead;
                let size = (ACROSS * SIZE) as f32;
                let off = glam::vec2(vertex.uv.x, vertex.uv.y) - place / size;
                // Whole numbers make no difference.
                let off = (off - off.round()).length() * size;
                assert!(off < 0.3, "{yaw}: {off}");
            }

            let radius = mesh.vertices[1].pos.distance(center);
            let bands = shapes.iter().filter_map(|shape| match shape {
                Shape::Mesh(mesh) if [NORTH, SIDES].contains(&mesh.vertices[0].color) => Some(mesh),
                _ => None,
            });
            let bands: Vec<_> = bands.collect();
            let directions = [("N", 0, -1), ("E", 1, 0), ("S", 0, 1), ("W", -1, 0)];
            assert_eq!(bands.len(), directions.len());
            for (band, (letter, x, z)) in bands.into_iter().zip(directions) {
                let direction = IVec2::new(x, z).as_vec2();
                let out = (point(&shapes, yaw, direction * 50.0) - center).normalized();
                let clockwise = IVec2::new(-z, x).as_vec2();
                let right = (point(&shapes, yaw, clockwise * 50.0) - center).normalized();
                assert_eq!(band.vertices[0].color == NORTH, letter == "N");
                for vertex in &band.vertices {
                    let away = vertex.pos - center;
                    assert!((radius - 0.2..radius + 16.5).contains(&away.length()));
                    assert!(away.normalized().dot(out) > 0.98);
                }

                // The letter as seen by someone in the middle: to the right, and outwards.
                let paths = shapes.iter().filter_map(|shape| match shape {
                    Shape::Path(path) => Some(&path.points),
                    _ => None,
                });
                let points: Vec<_> = (paths.flatten())
                    .map(|at| *at - center - radius * out)
                    .filter(|away| away.length() < 16.0)
                    .map(|away| vec2(away.dot(right), away.dot(out)))
                    .collect();
                let mut around = Rect::NOTHING;
                points
                    .iter()
                    .for_each(|at| around.extend_with(at.to_pos2()));
                // The ring starts at 0 and is about 16 wide.
                let off = around.center() - pos2(0.0, 8.0);
                assert!(off.length() < 0.2, "{yaw}: {letter} {around}");
                assert!(around.top() > 2.0 && around.bottom() < 14.0);
                // The others look the same upside down.
                let sum = points.iter().fold(Vec2::ZERO, |sum, at| sum + *at);
                let widest = points.iter().max_by(|one, other| one.x.total_cmp(&other.x));
                match letter {
                    "E" => assert!(sum.x / (points.len() as f32) < -0.5, "{yaw}: {sum}"),
                    "W" => assert!(widest.unwrap().y > 8.0, "{yaw}"),
                    _ => {}
                }
            }
        }
    }

    #[test]
    fn others_are_at_their_place_or_at_the_edge_in_their_direction() {
        for yaw in YAWS {
            let mut map = Sample::new(yaw, &[], &[]).map;
            let away = [(30.0, 10.0), (-200.0, 5.0), (0.0, -280.0), (150.0, 150.0)];
            let away = away.map(|(x, z)| glam::vec2(x, z));
            map.others = away.map(|away| middle_of(HERE) + away).into();
            let shapes = small(&mut map);
            let found: Vec<_> = (shapes.iter())
                .filter_map(|shape| match shape {
                    Shape::Circle(circle) if circle.fill == OTHER => Some(circle.center),
                    _ => None,
                })
                .collect();
            assert_eq!(found.len(), away.len());
            let mesh = picture(&shapes);
            let center = mesh.vertices[0].pos;
            let radius = mesh.vertices[1].pos.distance(center);
            assert!(found[0].distance(point(&shapes, yaw, away[0])) < 0.1);
            for (found, away) in found.iter().zip(away).skip(1) {
                let (found, wanted) = (*found - center, point(&shapes, yaw, away) - center);
                assert!((0.9 * radius..radius).contains(&found.length()));
                assert!(found.normalized().dot(wanted.normalized()) > 0.999, "{yaw}");
            }
        }
    }

    #[test]
    fn only_explored_land_is_shown_with_its_owner_and_deposits() {
        // The plots 3 to the east are explored only in part.
        let owners = [(3, 0, 7), (4, 0, 7), (0, 0, 0)];
        let mut sample = Sample::new(0.0, &owners, &[(-2, 0)]);
        let middle = middle_of(HERE);
        let mut shown = 0;
        for index in 0..(ACROSS * SIZE).pow(2) {
            let size = ACROSS * SIZE;
            let place = (HERE - ACROSS / 2) * SIZE + IVec2::new(index % size, index / size);
            let is_shown = sample.color(place) != UNEXPLORED;
            // Up to one cell more or less.
            let distance = (place.as_vec2() + 0.5).distance(middle);
            let plot = place.div_euclid(IVec2::splat(SIZE)) - HERE;
            if distance > SETTINGS.explored_distance + 3.0 || plot == IVec2::new(-2, 0) {
                assert!(!is_shown, "{place}");
            } else if distance < SETTINGS.explored_distance - 7.0 {
                assert!(is_shown, "{place}");
                shown += 1;
            }
        }
        assert!(shown > 20_000);
        let plain = sample.color((HERE + IVec2::Y) * SIZE + 5);
        assert_ne!(sample.color(HERE * SIZE + 5), plain);
        assert_ne!(sample.color((HERE + IVec2::X * 3) * SIZE + 9), plain);

        assert_eq!(letters(&small(&mut sample.map)), ["C", "H", "O"]);
        let names: Vec<_> = sample.map.kinds(0).iter().map(|mark| &mark.name).collect();
        assert_eq!(names, ["Coal deposit", "Herd", "Ore deposit"]);
        assert_eq!(sample.found(0), 3);

        // A deposit is found from the distance, and stays on the map.
        let north = middle - glam::vec2(0.0, 40.0);
        sample.map.explore(north, Instant::now());
        sample.map.explore(middle, Instant::now());
        sample.show(0.0, usize::MAX);
        assert_eq!(sample.found(0), 4);
    }

    #[test]
    fn each_resource_has_a_mark_of_its_own() {
        let map = Sample::new(0.0, &[], &[]).map;
        let mut letters: Vec<_> = map
            .marks
            .iter()
            .flatten()
            .chain([&map.herd])
            .map(|mark| &mark.letter)
            .collect();
        let count = letters.len();
        letters.sort();
        letters.dedup();
        assert_eq!((letters.len(), count), (3, 3));
    }

    #[test]
    fn the_picture_shows_each_block_at_its_place_and_follows_changes() {
        let mut sample = Sample::new(0.0, &[], &[]);
        let flat = sample.color(HERE * SIZE + 5);
        sample.map.new.clear();
        sample.show(0.0, usize::MAX);
        assert!(sample.map.new.is_empty(), "everything is the same");

        let there = HERE + IVec2::new(2, -1);
        let corner = there * SIZE;
        let pos = BlockPos::new(corner.x + 3, 32, corner.y + 9).unwrap();
        let other = sample.numbers.number("bedrock").unwrap();
        sample.terrain.set_block(pos, other);
        sample.show(0.0, usize::MAX);
        let [(plot, tile)] = &sample.map.new[..] else {
            panic!("the others are the same");
        };
        assert_eq!(*plot, there);
        let changed = (0..).zip(tile.pixels()).filter(|(_, new)| **new != flat);
        let places: Vec<_> = changed
            .map(|(index, _)| (index % SIZE, index / SIZE))
            .collect();
        // The block and its shade, which is south of it.
        assert_eq!(places, [(3, 9), (3, 10)]);
    }

    #[test]
    fn the_map_of_the_world_shows_land_as_it_was_seen_last_and_owners_as_they_are_now() {
        let mut sample = Sample::new(0.0, &[], &[(-1, 0)]);
        let grass = sample.far_color(HERE, 3, 3);
        assert!(![UNEXPLORED, PLAIN].contains(&grass));
        // Explored, but its blocks never came.
        assert_eq!(sample.far_color(HERE - IVec2::X, 3, 3), PLAIN);
        assert_eq!(sample.far_color(HERE + 4, 3, 3), UNEXPLORED);

        // Far away, everything stays as it was, and a deposit is still known.
        let far = HERE + IVec2::new(25, 0);
        sample.map.explore(middle_of(far), Instant::now());
        for x in -ACROSS..=ACROSS {
            for z in -ACROSS..=ACROSS {
                sample.terrain.remove(HERE + IVec2::new(x, z));
            }
        }
        sample.show(0.0, usize::MAX);
        assert_eq!(sample.far_color(HERE, 3, 3), grass);
        assert_eq!((sample.found(0), sample.found(ZOOMS)), (0, 3));
        assert!(!sample.map.is_near(HERE));

        // A claim there shows at once, also on the next plot, whose border goes away.
        sample.owners.insert(HERE, (7, Land::Other));
        sample.map.stale.clear();
        sample.show(0.0, usize::MAX);
        let border = Land::Other.color();
        assert!(sample.map.stale.contains(&HERE));
        assert_eq!(sample.map.land(HERE), Land::Other);
        assert_eq!(sample.far_color(HERE, 7, 3), border);
        assert!(![grass, border].contains(&sample.far_color(HERE, 3, 3)));
        sample.owners.insert(HERE + IVec2::X, (7, Land::Other));
        sample.map.stale.clear();
        sample.show(0.0, usize::MAX);
        assert!(sample.map.stale.contains(&HERE));
        assert_ne!(sample.far_color(HERE, 7, 3), border);
        // Land that is not explored tells nothing about its owner.
        sample.owners.insert(HERE + 4, (7, Land::Other));
        sample.show(0.0, usize::MAX);
        assert_eq!(sample.far_color(HERE + 4, 3, 3), UNEXPLORED);
    }

    #[test]
    fn the_square_map_has_north_up_and_never_goes_beyond_the_world() {
        let map = Rect::from_min_size(pos2(100.0, 50.0), Vec2::splat(600.0));
        for here in [HERE, IVec2::new(1, 62)] {
            let mut sample = Sample::new(2.0, &[], &[]);
            sample.map.explore(middle_of(here), Instant::now());
            for zoom in 1..=ZOOMS {
                let view = sample.map.view(map, zoom).unwrap();
                let inside = view.square().shrink(0.01);
                let corner = |at| view.in_world(at).unwrap();
                let (first, last) = (corner(inside.min), corner(inside.max));
                assert!(first.min_element() >= 0.0 && last.max_element() <= WORLD);
                let wide = WORLD / 2_f32.powi((ZOOMS - zoom) as i32);
                assert!((last - first - wide).abs().max_element() < 0.2);
                let at = view.on_screen(middle_of(here));
                assert!(inside.contains(at));
                let found = sample.map.plot_at(map, zoom, at);
                assert_eq!(found, Some(here), "{zoom}");
                assert_eq!(sample.map.plot_at(map, zoom, map.min), None);
            }
        }
    }

    /// Where the square map is on the screen in these tests.
    const FAR: Rect = Rect::from_min_max(pos2(100.0, 50.0), pos2(700.0, 650.0));

    #[test]
    fn unexplored_land_is_not_chosen_however_far_the_map_is_zoomed_out() {
        // One of them so near that its blocks are here.
        let places = [(130.0, 0.0), (-220.0, 180.0)].map(|(x, z)| glam::vec2(x, z));
        for place in places.map(|away| middle_of(HERE) + away) {
            let mut sample = Sample::new(0.4, &[], &[]);
            let chosen = |map: &Map, zoom| {
                let at = map.view(FAR, zoom).unwrap().on_screen(place);
                map.plot_at(FAR, zoom, at)
            };
            for zoom in 1..=ZOOMS {
                assert_eq!(chosen(&sample.map, zoom), None, "{zoom}");
            }
            // Only that was missing.
            (sample.map.explored).explore(place, SETTINGS.explored_distance, Instant::now());
            let plot = (place / SIZE as f32).floor().as_ivec2();
            for zoom in 1..=ZOOMS {
                assert_eq!(chosen(&sample.map, zoom), Some(plot), "{zoom}");
            }
        }
    }

    /// Draws the square map, and returns the corners of its picture and what is new in that.
    fn draw_far(
        context: &Context,
        map: &mut Map,
        zoom: u32,
    ) -> (Vec<Vertex>, Vec<egui::epaint::ImageDelta>) {
        let input = RawInput::default();
        let mut output = context.run_ui(input, |ui| map.draw(ui.painter(), FAR, zoom, None));
        let id = map.world.as_ref().unwrap().id();
        let new = output.textures_delta.set.remove(&id);
        output.textures_delta.clear();
        let corners = (output.shapes.into_iter()).find_map(|clipped| match clipped.shape {
            Shape::Mesh(mesh) if mesh.texture_id == id => Some(mesh.vertices.clone()),
            _ => None,
        });
        (corners.unwrap(), new.into_iter().flatten().collect())
    }

    #[test]
    fn land_is_drawn_where_the_square_map_shows_its_place() {
        let context = Context::default();
        let mut map = Sample::new(0.4, &[], &[]).map;
        for here in [HERE, IVec2::ZERO, IVec2::new(63, 0), IVec2::new(1, 62)] {
            map.explore(middle_of(here), Instant::now());
            for zoom in 1..=ZOOMS {
                let view = map.view(FAR, zoom).unwrap();
                let (corners, _) = draw_far(&context, &mut map, zoom);
                let mut around = Rect::NOTHING;
                for corner in corners {
                    let place = glam::vec2(corner.uv.x, corner.uv.y) * WORLD;
                    let off = view.on_screen(place).distance(corner.pos);
                    assert!(off < 0.1, "{here}, {zoom}: {off}");
                    around.extend_with(corner.pos);
                }
                // All of the map has land.
                let square = view.square();
                assert!(around.min.distance(square.min) < 0.1);
                assert!(around.max.distance(square.max) < 0.1);
            }
        }
    }

    #[test]
    fn only_changed_plots_are_drawn_again_and_each_at_its_place() {
        let context = Context::default();
        let mut sample = Sample::new(0.0, &[], &[]);
        let (_, new) = draw_far(&context, &mut sample.map, ZOOMS);
        let [all] = &new[..] else {
            panic!("the picture is made once");
        };
        assert_eq!(
            (all.pos, all.image.resolution()),
            (None, [explored::ACROSS as usize; 2])
        );
        assert!(draw_far(&context, &mut sample.map, ZOOMS).1.is_empty());

        // Its number along x differs from that along z.
        let plot = HERE + IVec2::new(2, -1);
        let corner = plot * SIZE;
        let pos = BlockPos::new(corner.x + 9, 32, corner.y + 21).unwrap();
        let other = sample.numbers.number("bedrock").unwrap();
        sample.terrain.set_block(pos, other);
        sample.show(0.0, usize::MAX);
        let (_, new) = draw_far(&context, &mut sample.map, ZOOMS);
        let [part] = &new[..] else {
            panic!("the other plots are the same");
        };
        let at = plot * IN_PLOT;
        assert_eq!(part.pos, Some([at.x as usize, at.y as usize]));
        assert_eq!(part.image.resolution(), [IN_PLOT as usize; 2]);
        let egui::ImageData::Color(image) = &part.image;
        assert_eq!(image.pixels(), sample.map.plot_in_world(plot));
        assert_ne!(image[(2, 5)], image[(5, 2)]);
    }

    #[test]
    fn what_a_hidden_map_has_to_draw_does_not_pile_up() {
        let mut sample = Sample::new(0.0, &[], &[]);
        for step in 0..40 {
            let here = middle_of(HERE) + glam::vec2(9.0 * step as f32, 0.0);
            sample.map.explore(here, Instant::now());
            sample.show(0.0, usize::MAX);
        }
        assert!(sample.map.new.len() <= (ACROSS * ACROSS) as usize);
    }

    #[test]
    fn walking_draws_a_little_in_each_frame_and_never_shows_other_land() {
        let mut sample = Sample::new(0.0, &[(0, 0, 0)], &[]);
        // So far that every plot of the picture is another one, all of them known.
        let there = middle_of(HERE) + 5.0 * SIZE as f32;
        sample.map.explore(there, Instant::now());
        sample.map.new.clear();
        sample.show(0.0, 2);
        let new = &sample.map.new;
        let is_drawn = |tile: &ColorImage| tile.pixels().iter().any(|pixel| *pixel != UNEXPLORED);
        assert_eq!(new.iter().filter(|(_, tile)| is_drawn(tile)).count(), 2);
        // Whatever is still from the old place is also in the new picture.
        for tile in sample.map.tiles.iter().flatten() {
            assert!((tile.plot - HERE - 5).abs().max_element() <= ACROSS / 2);
        }
        for _ in 0..ACROSS * ACROSS {
            sample.show(0.0, 2);
        }
        assert!(
            sample
                .map
                .tiles
                .iter()
                .flatten()
                .all(|it| it.state.is_some())
        );
        assert!(sample.map.is_near(HERE + 5));
        sample.map.start(&sample.catalog, &sample.numbers);
        assert!(!sample.map.is_near(HERE + 5));
    }
}
