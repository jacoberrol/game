//! What a player needs for building: the mark in the middle of the screen, how far digging is,
//! and the bar of items.

use std::f32::consts::{FRAC_PI_2, TAU};
use std::time::{Duration, Instant};

use egui::{
    Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2, pos2, vec2,
};

use game_core::catalog::{Catalog, Item};
use game_core::inventory::Inventory;
use game_proto::Refusal;

use crate::game::bar::Bar;
use crate::game::notices::{Notice, Notices};
use crate::screens::icons::Icons;
use crate::screens::overlay::{INK, PAPER};
use crate::screens::page::amount;

/// Paper in the shade, for places of the bar that are not chosen.
pub const WORN: Color32 = Color32::from_rgb(236, 219, 188);
pub const CHOSEN: Color32 = Color32::from_rgb(250, 208, 122);

/// Sizes in points, if the window has room for them.
const SLOT: Vec2 = vec2(62.0, 65.0);
const PICTURE: f32 = 44.0;
const GAP: f32 = 6.0;
const MARGIN: f32 = 9.0;
/// Between the bar and the edge of the screen.
const BELOW: f32 = 16.0;
/// How much larger the chosen place is, the same on each side, so that it stays in the bar.
const LARGER: f32 = 3.0;
/// The most that the bar takes of the height of the window.
const MOST_HEIGHT: f32 = 0.16;

pub struct Hud {
    pub texture: egui::TextureId,
    /// The places of the bar. Some can be empty.
    pub places: Vec<Option<Slot>>,
    /// Which place.
    pub chosen: usize,
    /// From 0 to 1, while something is dug.
    pub progress: Option<f32>,
    /// What the player can do with what is looked at, under the mark.
    pub hint: Option<String>,
    /// Short messages over the bar.
    pub notes: Vec<Note>,
}

/// A few words about what just happened.
pub struct Note {
    /// The part of the texture with a picture of the item it is about.
    pub picture: Option<Rect>,
    pub text: String,
    /// From 0 to 1, while it fades.
    pub strength: f32,
}

/// Some items of one kind.
pub struct Slot {
    pub name: String,
    pub count: u32,
    texture: egui::TextureId,
    /// The part of the texture with its picture.
    picture: Rect,
}

impl Slot {
    /// `None` if the item has no picture.
    pub fn new(icons: &Icons, item: &Item, count: u32) -> Option<Self> {
        Some(Self {
            name: item.name.clone(),
            count,
            texture: icons.texture,
            picture: icons.part(&item.id)?,
        })
    }

    pub fn draw_picture(&self, painter: &Painter, place: Rect, strength: f32) {
        let tint = Color32::WHITE.gamma_multiply(strength);
        painter.image(self.texture, place, self.picture, tint);
    }
}

/// Everything in an inventory, in the order of the catalog.
pub fn contents<'a>(
    icons: &'a Icons,
    catalog: &'a Catalog,
    inventory: &'a Inventory,
) -> impl Iterator<Item = (&'a Item, Slot)> {
    let counts = (catalog.items().iter()).map(|item| (item, inventory.count(&item.id)));
    counts
        .filter(|(_, count)| *count > 0)
        .filter_map(|(item, count)| Some((item, Slot::new(icons, item, count)?)))
}

impl Hud {
    pub fn new(
        bar: &Bar,
        icons: &Icons,
        catalog: &Catalog,
        inventory: &Inventory,
        progress: Option<f32>,
        notices: &Notices,
        now: Instant,
    ) -> Self {
        let note = |(notice, strength)| {
            let (picture, text) = match notice {
                Notice::Gained { item, count } => {
                    let name = &catalog.item(item)?.name;
                    (icons.part(item), format!("+{count} {name}"))
                }
                Notice::Refused(why) => (None, reason(why).to_owned()),
            };
            Some(Note {
                picture,
                text,
                strength,
            })
        };
        Self {
            texture: icons.texture,
            places: slots(bar, icons, catalog, inventory),
            chosen: bar.chosen(),
            progress,
            hint: None,
            notes: notices.shown(now).filter_map(note).collect(),
        }
    }
}

/// Tells a player who looks at an animal that it can be shorn, or in how long.
pub fn shear_hint(regrows: Option<Duration>) -> String {
    match regrows {
        None => "Shear".to_owned(),
        Some(left) => {
            let minutes = left.as_secs().div_ceil(60).max(1);
            format!("Wool is back in {minutes} min")
        }
    }
}

/// Tells a player why the server refused something.
pub fn reason(why: Refusal) -> &'static str {
    match why {
        Refusal::InventoryFull => "Inventory full",
        Refusal::StorageNotEmpty => "This storage is not empty",
        Refusal::DoorwayNotClear => "The doorway is not clear",
        Refusal::SomeoneThere => "Someone is standing there",
        Refusal::NotYourLand => "This is not your land",
        Refusal::PlotTaken => "This land already belongs to someone",
        Refusal::PlotNearSpawn => "The land around the start stays open to all",
        Refusal::PlotOccupied => "Someone else stands on this land",
        Refusal::PlotTooFar => "This land is too far away",
        Refusal::PlotApart => "New land must touch your own",
        Refusal::TooManyPlots => "You have as much land as you can own",
        Refusal::HomePlot => "Give up your other land first",
        Refusal::TooManyPeople => "You allow as many people as you can",
        Refusal::UnknownPlayer => "Nobody with this name has played here",
    }
}

/// What to show in the places of the bar.
pub fn slots(
    bar: &Bar,
    icons: &Icons,
    catalog: &Catalog,
    inventory: &Inventory,
) -> Vec<Option<Slot>> {
    let slot = |id| Slot::new(icons, catalog.item(id)?, inventory.count(id));
    bar.places().map(|id| id.and_then(slot)).collect()
}

pub fn draw(painter: &Painter, screen: Rect, hud: &Hud) {
    draw_mark(painter, screen.center(), hud.progress);
    if let Some(hint) = &hud.hint {
        let text = painter.layout_no_wrap(hint.clone(), FontId::proportional(17.0), INK);
        let top = screen.center() + vec2(0.0, 34.0);
        let place = Align2::CENTER_TOP.anchor_size(top, text.size());
        paper(painter, place.expand2(vec2(10.0, 4.0)), 9.0, PAPER, 1.8, 81);
        painter.galley(place.min, text, INK);
    }
    draw_bar(painter, screen, hud);
}

/// A small cross, with a ring around it that fills up while digging.
fn draw_mark(painter: &Painter, center: Pos2, progress: Option<f32>) {
    for (color, width, long) in [(INK, 5.0, 9.5), (PAPER, 2.0, 8.0)] {
        for direction in [Vec2::RIGHT, Vec2::DOWN] {
            let ends = [center - long * direction, center + long * direction];
            painter.line_segment(ends, Stroke::new(width, color));
        }
    }
    let Some(progress) = progress else { return };
    let steps = (progress * 64.0).ceil().max(1.0);
    let arc = (0..=steps as u32).map(|step| {
        let angle = TAU * progress * step as f32 / steps - FRAC_PI_2;
        center + 15.0 * Vec2::angled(angle)
    });
    painter.circle_stroke(center, 15.0, Stroke::new(7.5, INK));
    let empty = Color32::from_rgb(134, 108, 100);
    painter.circle_stroke(center, 15.0, Stroke::new(4.0, empty));
    painter.add(Shape::line(arc.collect(), Stroke::new(4.0, CHOSEN)));
}

/// The size of the whole bar with this many places.
pub fn bar_size(places: usize) -> Vec2 {
    let count = places as f32;
    vec2(count * (SLOT.x + GAP) - GAP, SLOT.y) + Vec2::splat(2.0 * MARGIN)
}

/// How large to draw the bar, from 0 to 1, so that it fits into a small window.
fn bar_scale(places: usize, screen: Vec2) -> f32 {
    let size = bar_size(places);
    let widest = screen.x - 2.0 * BELOW;
    (widest / size.x)
        .min(MOST_HEIGHT * screen.y / size.y)
        .clamp(0.1, 1.0)
}

fn draw_bar(painter: &Painter, screen: Rect, hud: &Hud) {
    let scale = bar_scale(hud.places.len(), screen.size());
    let size = bar_size(hud.places.len()) * scale;
    let below = vec2(0.0, BELOW * scale);
    let bar = Align2::CENTER_BOTTOM.anchor_size(screen.center_bottom() - below, size);
    draw_places(painter, &hud.places, hud.chosen, bar, scale);

    if let Some(Some(slot)) = hud.places.get(hud.chosen) {
        // Not smaller with the bar, because there is always room for one name.
        let text = painter.layout_no_wrap(slot.name.clone(), FontId::proportional(17.0), INK);
        let above = 10.0;
        let middle = place_rect(bar, scale, hud.chosen).center().x;
        let place = Align2::CENTER_BOTTOM.anchor_size(pos2(middle, bar.top() - above), text.size());
        paper(painter, place.expand2(vec2(10.0, 4.0)), 9.0, PAPER, 1.8, 80);
        painter.galley(place.min, text, INK);
    }
    // Over the name, whether there is one or not, so that they do not jump.
    draw_notes(
        painter,
        pos2(screen.center().x, bar.top() - 46.0),
        screen.width() - 2.0 * BELOW,
        hud,
        scale,
    );
}

/// Where a place is in a bar that is drawn in `bar`.
pub fn place_rect(bar: Rect, scale: f32, index: usize) -> Rect {
    let away = vec2(MARGIN + index as f32 * (SLOT.x + GAP), MARGIN);
    Rect::from_min_size(bar.min + away * scale, SLOT * scale)
}

/// Draws the bar itself.
pub fn draw_places(
    painter: &Painter,
    places: &[Option<Slot>],
    chosen: usize,
    bar: Rect,
    scale: f32,
) {
    // A soft shadow, and then a strip of paper.
    painter.rect_filled(
        bar.translate(vec2(0.0, 4.0 * scale)).expand(1.0),
        17.0 * scale,
        INK.gamma_multiply(0.35),
    );
    paper(painter, bar, 16.0 * scale, PAPER, 2.4 * scale.sqrt(), 1);

    // The chosen one lies over those next to it.
    let others = (0..places.len()).filter(|index| *index != chosen);
    for index in others.chain([chosen]) {
        let is_chosen = index == chosen;
        let mut rect = place_rect(bar, scale, index);
        if is_chosen {
            rect = rect.expand(LARGER * scale);
            paper(painter, rect, 14.0 * scale, CHOSEN, 3.0 * scale.sqrt(), 40);
        } else {
            let line = Stroke::new(1.0, INK.gamma_multiply(0.35));
            painter.rect(rect, 11.0 * scale, WORN, line, StrokeKind::Inside);
        }
        let larger = scale * if is_chosen { 1.1 } else { 1.0 };
        if let Some(Some(slot)) = places.get(index) {
            // What ran out is only faint.
            let (strength, color) = if slot.count > 0 {
                (1.0, INK)
            } else {
                (0.45, INK.gamma_multiply(0.5))
            };
            let picture = Align2::CENTER_TOP.anchor_size(
                rect.center_top() + vec2(0.0, 6.0) * larger,
                Vec2::splat(PICTURE * larger),
            );
            slot.draw_picture(painter, picture, strength);
            let corner = rect.right_bottom() - vec2(6.0, 1.0) * larger;
            let count = amount(slot.count);
            let size = count_size(slot.count, 16.0) * larger;
            bold(painter, corner, Align2::RIGHT_BOTTOM, &count, size, color);
        }
        let corner = rect.min + vec2(6.0, 3.0) * larger;
        bold(
            painter,
            corner,
            Align2::LEFT_TOP,
            key(index),
            13.0 * larger,
            INK,
        );
    }
}

/// How large to write a count. The sign for no end is a small one.
pub fn count_size(count: u32, size: f32) -> f32 {
    let larger = if count == Inventory::ENDLESS {
        1.4
    } else {
        1.0
    };
    size * larger
}

/// The key that chooses a place.
pub fn key(place: usize) -> &'static str {
    ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"][place]
}

/// Draws the messages next to each other.
fn draw_notes(painter: &Painter, bottom: Pos2, room: f32, hud: &Hud, scale: f32) {
    // Words get smaller with the bar, but stay easy to read.
    let scale = scale.max(0.75);
    let [height, picture_size, apart, space] = [36.0, 26.0, 8.0, 12.0].map(|size| size * scale);
    let texts: Vec<_> = (hud.notes.iter())
        .map(|note| {
            let font = FontId::proportional(18.0 * scale);
            let text = painter.layout_no_wrap(note.text.clone(), font, INK);
            let picture = note.picture.map_or(0.0, |_| picture_size + 0.6 * space);
            let width = 2.0 * space + picture + text.size().x;
            (note, text, width)
        })
        .collect();
    // In a narrow window, they are in several lines, and the oldest stay at the bottom.
    let widths: Vec<_> = texts.iter().map(|(.., width)| *width).collect();
    let mut texts = (90..).zip(texts);
    let mut line_bottom = bottom;
    for line in lines(&widths, room, apart) {
        let mut left = line_bottom.x - line.1 / 2.0;
        for (seed, (note, text, width)) in texts.by_ref().take(line.0) {
            let mut painter = painter.clone();
            painter.multiply_opacity(note.strength);
            let corner = pos2(left, line_bottom.y - height);
            let place = Rect::from_min_size(corner, vec2(width, height));
            paper(&painter, place, space, PAPER, 2.0, seed);
            let mut at = place.left_center() + vec2(space, 0.0);
            if let Some(part) = note.picture {
                let picture = Align2::LEFT_CENTER.anchor_size(at, Vec2::splat(picture_size));
                painter.image(hud.texture, picture, part, Color32::WHITE);
                at.x = picture.right() + 0.6 * space;
            }
            let at = Align2::LEFT_CENTER.anchor_size(at, text.size()).min;
            for away in [0.0, bold_width(&painter, 18.0 * scale)] {
                painter.galley(at + vec2(away, 0.0), text.clone(), INK);
            }
            left += width + apart;
        }
        line_bottom.y -= height + apart;
    }
}

/// How many of these widths go into each line, and how wide it gets.
fn lines(widths: &[f32], room: f32, apart: f32) -> Vec<(usize, f32)> {
    let mut lines: Vec<(usize, f32)> = Vec::new();
    for width in widths {
        match lines.last_mut() {
            Some((count, all)) if *all + apart + width <= room => {
                *count += 1;
                *all += apart + width;
            }
            _ => lines.push((1, *width)),
        }
    }
    lines
}

/// How far apart to draw text twice to make it bold. Text starts at whole pixels, so anything
/// else would make some words bolder than others.
pub fn bold_width(painter: &Painter, size: f32) -> f32 {
    let pixels = painter.pixels_per_point();
    (0.04 * size * pixels).round().max(1.0) / pixels
}

/// Strong text. It is drawn twice, a little apart, because the font has only thin letters.
fn bold(painter: &Painter, at: Pos2, align: Align2, text: &str, size: f32, color: Color32) {
    for away in [0.0, bold_width(painter, size)] {
        let font = FontId::proportional(size);
        painter.text(at + vec2(away, 0.0), align, text, font, color);
    }
}

/// A piece of paper with soft corners and a line around it, both not quite even.
pub fn paper(painter: &Painter, rect: Rect, radius: f32, fill: Color32, line: f32, seed: u32) {
    let mut points = Vec::new();
    let mut add = |at: Pos2, outwards: Vec2| {
        // Slow waves along the edge.
        let along = (at.x + at.y * 1.3) * 0.045 + seed as f32;
        let wave = along.sin() + (along * 2.3 + 1.0).sin() * 0.5;
        points.push(at + outwards * wave * 0.7);
    };
    let inner = rect.shrink(radius);
    let corners = [
        (inner.right_top(), -FRAC_PI_2),
        (inner.right_bottom(), 0.0),
        (inner.left_bottom(), FRAC_PI_2),
        (inner.left_top(), 2.0 * FRAC_PI_2),
    ];
    for (index, (center, start)) in corners.into_iter().enumerate() {
        for step in 0..=8 {
            let outwards = Vec2::angled(start + FRAC_PI_2 * step as f32 / 8.0);
            add(center + radius * outwards, outwards);
        }
        let outwards = Vec2::angled(start + FRAC_PI_2);
        let from = center + radius * outwards;
        let to = corners[(index + 1) % 4].0 + radius * outwards;
        let steps = (from.distance(to) / 8.0).floor();
        for step in 1..steps as u32 {
            add(from.lerp(to, step as f32 / steps), outwards);
        }
    }
    // The line is a shape of its own, because the waves are not convex and would thin it.
    painter.add(Shape::convex_polygon(points.clone(), fill, Stroke::NONE));
    painter.add(Shape::closed_line(points, Stroke::new(line, INK)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::bar::PLACES;

    #[test]
    fn a_shorn_animal_says_when_its_wool_is_back() {
        let back = |seconds| shear_hint(Some(Duration::from_secs(seconds)));
        assert_eq!(shear_hint(None), "Shear");
        assert_eq!(back(1200), "Wool is back in 20 min");
        assert_eq!(back(61), "Wool is back in 2 min");
        // The news that it is back can take a moment.
        assert_eq!(back(0), "Wool is back in 1 min");
    }

    #[test]
    fn messages_wrap_where_the_window_is_too_narrow() {
        let widths = [50.0, 40.0, 30.0, 200.0, 20.0];
        assert_eq!(lines(&widths, 1000.0, 10.0), [(5, 380.0)]);
        // The third just fits, and the fourth has a line of its own.
        let narrow = [(3, 140.0), (1, 200.0), (1, 20.0)];
        assert_eq!(lines(&widths, 140.0, 10.0), narrow);
        assert_eq!(lines(&[], 140.0, 10.0), []);
    }

    #[test]
    fn the_bar_fits_into_any_window() {
        let full = bar_size(PLACES);
        assert_eq!(bar_scale(PLACES, vec2(1280.0, 720.0)), 1.0);
        for screen in [vec2(320.0, 800.0), vec2(1200.0, 300.0), vec2(480.0, 270.0)] {
            let size = full * bar_scale(PLACES, screen);
            assert!(
                size.x < screen.x && size.y < 0.2 * screen.y,
                "{screen}: {size}"
            );
        }
    }
}
