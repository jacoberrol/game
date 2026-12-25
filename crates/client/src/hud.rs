//! What a player needs for building: the mark in the middle of the screen, how far digging is,
//! and the bar of items.

use std::f32::consts::{FRAC_PI_2, TAU};

use egui::{
    Align2, Color32, CornerRadius, FontId, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2,
    pos2, vec2,
};

use crate::icons;
use crate::overlay::{INK, PAPER};

/// Paper in the shade, for places of the bar that are not chosen.
const WORN: Color32 = Color32::from_rgb(236, 219, 188);
const CHOSEN: Color32 = Color32::from_rgb(250, 208, 122);

const SLOT: f32 = 62.0;
const GAP: f32 = 6.0;
const MARGIN: f32 = 9.0;
/// Between the bar and the edge of the screen.
const BELOW: f32 = 16.0;
/// How much larger the chosen place is, on each side.
const RAISED: f32 = 5.0;

pub struct Hud {
    pub items: Vec<Slot>,
    /// The place in `items`.
    pub chosen: usize,
    /// From 0 to 1, while something is dug.
    pub progress: Option<f32>,
}

/// Some items of one kind.
pub struct Slot {
    pub name: String,
    pub count: u32,
    pub icon: egui::TextureId,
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
    let arc = |part: f32| -> Vec<Pos2> {
        let steps = (part * 64.0).ceil().max(1.0);
        (0..=steps as u32)
            .map(|step| {
                let angle = TAU * part * step as f32 / steps - FRAC_PI_2;
                center + 15.0 * Vec2::angled(angle)
            })
            .collect()
    };
    painter.circle_stroke(center, 15.0, Stroke::new(7.5, INK));
    painter.circle_stroke(
        center,
        15.0,
        Stroke::new(4.0, Color32::from_rgb(134, 108, 100)),
    );
    painter.add(Shape::line(arc(progress), Stroke::new(4.0, CHOSEN)));
}

fn draw_bar(painter: &Painter, screen: Rect, hud: &Hud) {
    let count = hud.items.len() as f32;
    let size = vec2(
        count * (SLOT + GAP) - GAP + 2.0 * MARGIN,
        SLOT + 2.0 * MARGIN,
    );
    let bar = Align2::CENTER_BOTTOM.anchor_size(screen.center_bottom() - vec2(0.0, BELOW), size);
    // A soft shadow, and then a strip of paper.
    painter.rect_filled(
        bar.translate(vec2(0.0, 4.0)).expand(1.0),
        17.0,
        INK.gamma_multiply(0.35),
    );
    paper(painter, bar, 16.0, PAPER, 2.4, 1);

    let place = |index: usize| {
        let left = bar.min + Vec2::splat(MARGIN) + vec2(index as f32 * (SLOT + GAP), 0.0);
        Rect::from_min_size(left, Vec2::splat(SLOT))
    };
    // The chosen one lies over those next to it.
    let others = (0..hud.items.len()).filter(|index| *index != hud.chosen);
    for index in others.chain([hud.chosen]) {
        let Some(slot) = hud.items.get(index) else {
            continue;
        };
        let is_chosen = index == hud.chosen;
        let mut rect = place(index);
        if is_chosen {
            rect = rect.expand(RAISED).translate(vec2(0.0, -RAISED));
            paper(painter, rect, 14.0, CHOSEN, 3.0, 40);
        } else {
            let line = Stroke::new(1.0, INK.gamma_multiply(0.35));
            painter.rect(rect, CornerRadius::same(11), WORN, line, StrokeKind::Inside);
        }
        let picture = rect.shrink(if is_chosen { 2.0 } else { 1.0 });
        painter.image(slot.icon, picture, icons::PART, Color32::WHITE);
        written(
            painter,
            rect.right_bottom() - vec2(6.0, 3.0),
            Align2::RIGHT_BOTTOM,
            &slot.count.to_string(),
            if is_chosen { 19.0 } else { 17.0 },
            if is_chosen { CHOSEN } else { WORN },
        );
        let key = FontId::proportional(11.0);
        let faint = INK.gamma_multiply(if is_chosen { 0.9 } else { 0.6 });
        painter.text(
            rect.min + vec2(7.0, 4.0),
            Align2::LEFT_TOP,
            index + 1,
            key,
            faint,
        );
    }

    if let Some(slot) = hud.items.get(hud.chosen) {
        let text = painter.layout_no_wrap(slot.name.clone(), FontId::proportional(17.0), INK);
        let middle = pos2(place(hud.chosen).center().x, bar.top() - 2.0 * RAISED - 8.0);
        let place = Align2::CENTER_BOTTOM.anchor_size(middle, text.size());
        paper(painter, place.expand2(vec2(10.0, 4.0)), 9.0, PAPER, 1.8, 80);
        painter.galley(place.min, text, INK);
    }
}

/// Text in ink with a soft edge around it, to be read on top of pictures.
fn written(painter: &Painter, at: Pos2, align: Align2, text: &str, size: f32, around: Color32) {
    let font = FontId::proportional(size);
    for step in 0..12 {
        let away = 2.2 * Vec2::angled(TAU * step as f32 / 12.0);
        painter.text(at + away, align, text, font.clone(), around);
    }
    // Twice, a little apart, because the font has only thin letters.
    for away in [0.0, 0.6] {
        painter.text(at + vec2(away, 0.0), align, text, font.clone(), INK);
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
