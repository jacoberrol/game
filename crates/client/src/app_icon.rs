//! The icon of the app: one item in front of a calm sky, on a tile like those of other apps.

use egui::{Color32, Rgba};
use glam::{Vec2, Vec4, vec2};

use crate::screens::overlay::INK;

/// Width and height of the icon in pixels.
pub const SIZE: u32 = 1024;

/// Half the width of the tile, and how round its corners are. Macs expect this size, with free
/// space around it.
const HALF: f32 = 412.0;
const ROUNDING: f32 = 186.0;
/// Where the hill in the background begins, down from the middle.
const HILL: f32 = 150.0;

/// Puts a picture of an item on a tile. All pixels are linear colors, multiplied by their alpha.
pub fn draw(item: impl Fn(u32, u32) -> Vec4) -> Vec<Vec4> {
    let places = (0..SIZE).flat_map(|y| (0..SIZE).map(move |x| (x, y)));
    let over = |front: Vec4, back: Vec4| front + back * (1.0 - front.w);
    let pixels = places.map(|(x, y)| {
        let at = vec2(x as f32, y as f32) + 0.5 - SIZE as f32 / 2.0;
        over(item(x, y), tile(at))
    });
    pixels.collect()
}

fn color(red: u8, green: u8, blue: u8) -> Vec4 {
    Vec4::from_array(Rgba::from(Color32::from_rgb(red, green, blue)).to_array())
}

/// The tile without the item, at a place from the middle.
fn tile(at: Vec2) -> Vec4 {
    let corner = at.abs() - (HALF - ROUNDING);
    let outside = corner.max(Vec2::ZERO).length() + corner.max_element().min(0.0) - ROUNDING;
    // Smooth edges, one pixel wide.
    let inside = |distance: f32| (0.5 - distance).clamp(0.0, 1.0);

    let sky = color(126, 190, 214).lerp(color(253, 234, 196), ((at.y + HALF) / 560.0).min(1.0));
    let hill = HILL + 34.0 * (at.x / 210.0 + 0.9).sin();
    let mut fill = sky.lerp(color(168, 193, 116), inside(hill - at.y));
    // What the item stands on is a little darker below it.
    let shadow = ((at - vec2(0.0, 262.0)) / vec2(300.0, 92.0)).length();
    let ink = Vec4::from_array(Rgba::from(INK).to_array());
    fill = fill.lerp(ink, 0.42 * (1.0 - shadow).clamp(0.0, 0.35) / 0.35);
    fill * inside(outside)
}
