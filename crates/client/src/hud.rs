//! What a player needs for building: the mark in the middle of the screen, how far digging is,
//! and the bar of items.

use std::f32::consts::{FRAC_PI_2, TAU};

use egui::{
    Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2, pos2, vec2,
};

use game_core::catalog::Catalog;
use game_core::inventory::Inventory;

use crate::bar::Bar;
use crate::icons::Icons;
use crate::overlay::{INK, PAPER};

/// Paper in the shade, for places of the bar that are not chosen.
const WORN: Color32 = Color32::from_rgb(236, 219, 188);
const CHOSEN: Color32 = Color32::from_rgb(250, 208, 122);

/// Sizes in points, if the window has room for them.
const SLOT: Vec2 = vec2(62.0, 65.0);
const PICTURE: f32 = 50.0;
const GAP: f32 = 6.0;
const MARGIN: f32 = 9.0;
/// Between the bar and the edge of the screen.
const BELOW: f32 = 16.0;
/// How much larger the chosen place is, on each side.
const RAISED: f32 = 5.0;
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
}

/// Some items of one kind.
pub struct Slot {
    pub name: String,
    pub count: u32,
    /// The part of the texture with its picture.
    pub picture: Rect,
}

impl Hud {
    pub fn new(
        bar: &Bar,
        icons: &Icons,
        catalog: &Catalog,
        inventory: &Inventory,
        progress: Option<f32>,
    ) -> Self {
        let (items, chosen) = bar.shown();
        let slot = |id| {
            Some(Slot {
                name: catalog.item(id)?.name.clone(),
                count: inventory.count(id),
                picture: icons.part(id)?,
            })
        };
        Self {
            texture: icons.texture,
            places: items.map(|id| id.and_then(slot)).into(),
            chosen,
            progress,
        }
    }
}

pub fn draw(painter: &Painter, screen: Rect, hud: &Hud) {
    draw_mark(painter, screen.center(), hud.progress);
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
fn bar_size(places: usize) -> Vec2 {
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
    // A soft shadow, and then a strip of paper.
    painter.rect_filled(
        bar.translate(vec2(0.0, 4.0 * scale)).expand(1.0),
        17.0 * scale,
        INK.gamma_multiply(0.35),
    );
    paper(painter, bar, 16.0 * scale, PAPER, 2.4 * scale.sqrt(), 1);

    let place = |index: usize| {
        let away = vec2(MARGIN + index as f32 * (SLOT.x + GAP), MARGIN);
        Rect::from_min_size(bar.min + away * scale, SLOT * scale)
    };
    // The chosen one lies over those next to it.
    let others = (0..hud.places.len()).filter(|index| *index != hud.chosen);
    for index in others.chain([hud.chosen]) {
        let is_chosen = index == hud.chosen;
        let mut rect = place(index);
        if is_chosen {
            let up = vec2(0.0, -RAISED * scale);
            rect = rect.expand(RAISED * scale).translate(up);
            paper(painter, rect, 14.0 * scale, CHOSEN, 3.0 * scale.sqrt(), 40);
        } else {
            let line = Stroke::new(1.0, INK.gamma_multiply(0.35));
            painter.rect(rect, 11.0 * scale, WORN, line, StrokeKind::Inside);
        }
        let larger = scale * if is_chosen { 1.1 } else { 1.0 };
        if let Some(Some(slot)) = hud.places.get(index) {
            let picture = Align2::CENTER_TOP.anchor_size(
                rect.center_top() + vec2(3.0, 2.0) * larger,
                Vec2::splat(PICTURE * larger),
            );
            painter.image(hud.texture, picture, slot.picture, Color32::WHITE);
            let corner = rect.right_bottom() - vec2(6.0, 1.0) * larger;
            let count = slot.count.to_string();
            bold(painter, corner, Align2::RIGHT_BOTTOM, &count, 16.0 * larger);
        }
        let corner = rect.min + vec2(6.0, 3.0) * larger;
        let key = (index + 1).to_string();
        bold(painter, corner, Align2::LEFT_TOP, &key, 13.0 * larger);
    }

    if let Some(Some(slot)) = hud.places.get(hud.chosen) {
        // Not smaller with the bar, because there is always room for one name.
        let text = painter.layout_no_wrap(slot.name.clone(), FontId::proportional(17.0), INK);
        let above = 2.0 * RAISED * scale + 8.0;
        let middle = pos2(place(hud.chosen).center().x, bar.top() - above);
        let place = Align2::CENTER_BOTTOM.anchor_size(middle, text.size());
        paper(painter, place.expand2(vec2(10.0, 4.0)), 9.0, PAPER, 1.8, 80);
        painter.galley(place.min, text, INK);
    }
}

/// Text in ink. It is drawn twice, a little apart, because the font has only thin letters.
fn bold(painter: &Painter, at: Pos2, align: Align2, text: &str, size: f32) {
    for away in [0.0, 0.04 * size] {
        let font = FontId::proportional(size);
        painter.text(at + vec2(away, 0.0), align, text, font, INK);
    }
}

/// A piece of paper with soft corners and a line around it, both not quite even.
fn paper(painter: &Painter, rect: Rect, radius: f32, fill: Color32, line: f32, seed: u32) {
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
    painter.add(Shape::convex_polygon(points, fill, Stroke::new(line, INK)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bar::PLACES;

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
