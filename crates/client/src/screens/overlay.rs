//! Text over the scene: the status in a corner, messages, and the names of players.

use egui::{Align2, Color32, FontId, Pos2, Rect, Stroke, StrokeKind};
use game_core::clock::Clock;
use game_draw::{Camera, Figure, Gpu, Terrain};
use glam::Vec3;

use crate::game::session::Message;
use crate::screens::hud::{self, Hud};
use crate::screens::land;
use crate::screens::map::Map;
use crate::screens::page::Page;

/// How far away names can be read, in blocks.
const NAME_DISTANCE: f32 = 32.0;
/// Space between a player and the name, in blocks.
const NAME_GAP: f32 = 0.25;

pub const INK: Color32 = Color32::from_rgb(66, 48, 56);
pub const PAPER: Color32 = Color32::from_rgb(250, 241, 222);

/// A name and where to show it.
pub struct Name {
    pub text: String,
    position: Vec3,
}

impl Name {
    /// The name to show over a player, unless they are too far away or hidden by blocks.
    pub fn above(player: &Figure, text: &str, camera: &Camera, terrain: &Terrain) -> Option<Self> {
        let is_near = camera.position.distance(player.head()) <= NAME_DISTANCE;
        (is_near && terrain.can_see(camera.position, player.head())).then(|| Self {
            text: text.to_owned(),
            position: player.top() + Vec3::Y * NAME_GAP,
        })
    }
}

/// The date and time, if the clock was changed for testing. In a normal game, only the sun
/// tells the time.
pub fn clock_lines(clock: &Clock) -> Vec<String> {
    if !clock.is_test() {
        return Vec::new();
    }
    vec![
        format!("{}  {clock}", clock.date()),
        format!("{:.1} h of daylight", clock.hours_of_daylight()),
    ]
}

/// What to show.
pub struct Contents<'a> {
    pub camera: &'a Camera,
    pub status: Vec<String>,
    pub message: Option<&'a Message>,
    pub names: &'a [Name],
    /// Only for players who can build.
    pub hud: Option<&'a Hud>,
    /// Shown instead of what is needed for building.
    pub page: Option<&'a mut Page>,
    /// For the page of land, or in the corner without a page.
    pub map: &'a mut Map,
    /// Whose land the player just walked onto, and how strongly to show it, from 0 to 1. Only shown
    /// without a page.
    pub sign: Option<(&'a str, f32)>,
}

/// Draws over `target` and returns what egui asks of the window.
pub fn draw(
    context: &egui::Context,
    renderer: &mut egui_wgpu::Renderer,
    gpu: &Gpu,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::Texture,
    input: egui::RawInput,
    contents: &mut Contents,
) -> egui::PlatformOutput {
    paint(context, renderer, gpu, encoder, target, input, |ui| {
        let context = &ui.ctx().clone();
        draw_names(context, contents.camera, contents.names);
        if let Some(page) = &mut contents.page {
            page.draw(ui, context.content_rect(), contents.map);
        } else {
            let painter = context.layer_painter(egui::LayerId::background());
            contents.map.draw_small(&painter, context.content_rect());
            if let Some(hud) = contents.hud {
                hud::draw(&painter, context.content_rect(), hud);
            }
        }
        if let (None, Some((text, strength))) = (&contents.page, contents.sign) {
            let painter = context.layer_painter(egui::LayerId::background());
            let screen = context.content_rect();
            let map = contents.map.small_place(screen);
            land::draw_sign(&painter, screen, map, text, strength);
        }
        if !contents.status.is_empty() {
            egui::Area::new(egui::Id::unique("status"))
                .fixed_pos((8.0, 8.0))
                .interactable(false)
                .show(context, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        // Otherwise lines wrap at the width of the frame before.
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                        for line in &contents.status {
                            ui.monospace(line);
                        }
                    });
                });
        }
        if let Some(message) = contents.message {
            egui::Area::new(egui::Id::unique("message"))
                .anchor(Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .interactable(false)
                .show(context, |ui| {
                    let frame = egui::Frame::popup(ui.style()).inner_margin(16.0);
                    frame.show(ui, |ui| {
                        ui.set_max_width(520.0);
                        ui.heading(&message.title);
                        for line in &message.lines {
                            ui.label(line);
                        }
                    });
                });
        }
    })
}

/// Draws what `add` adds over `target` and returns what egui asks of the window.
pub fn paint(
    context: &egui::Context,
    renderer: &mut egui_wgpu::Renderer,
    gpu: &Gpu,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::Texture,
    input: egui::RawInput,
    add: impl FnMut(&mut egui::Ui),
) -> egui::PlatformOutput {
    let Gpu { device, queue, .. } = gpu;
    let mut output = context.run_ui(input, add);
    let triangles = context.tessellate(output.shapes, output.pixels_per_point);
    let screen = egui_wgpu::ScreenDescriptor {
        size_in_pixels: [target.width(), target.height()],
        pixels_per_point: output.pixels_per_point,
    };
    for (id, deltas) in output.textures_delta.set.drain() {
        for delta in deltas {
            renderer.update_texture(device, queue, id, &delta);
        }
    }
    // Only paint callbacks return commands to submit, and there are none.
    renderer.update_buffers(device, queue, encoder, &triangles, &screen);
    let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("overlay"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &target.create_view(&Default::default()),
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
    renderer.render(&mut pass.forget_lifetime(), &triangles, &screen);
    for id in output.textures_delta.free.drain() {
        renderer.free_texture(&id);
    }
    output.platform_output
}

/// Draws names behind everything else in the overlay.
fn draw_names(context: &egui::Context, camera: &Camera, names: &[Name]) {
    let painter = context.layer_painter(egui::LayerId::background());
    let screen = context.content_rect();
    for name in names {
        let Some(position) = on_screen(camera, name.position, screen) else {
            continue;
        };
        let text = painter.layout_no_wrap(name.text.clone(), FontId::proportional(15.0), INK);
        let place = Align2::CENTER_BOTTOM.anchor_size(position, text.size());
        let label = place.expand2(egui::vec2(7.0, 3.0));
        let border = Stroke::new(1.5, INK);
        painter.rect(label, 6.0, PAPER, border, StrokeKind::Middle);
        painter.galley(place.min, text, INK);
    }
}

/// Where a point is on the screen, or `None` if it is behind the camera.
fn on_screen(camera: &Camera, point: Vec3, screen: Rect) -> Option<Pos2> {
    let clip = camera.view_projection(screen.aspect_ratio()) * point.extend(1.0);
    if clip.w <= 0.0 {
        return None;
    }
    let right = (clip.x / clip.w + 1.0) / 2.0;
    let down = (1.0 - clip.y / clip.w) / 2.0;
    Some(screen.min + screen.size() * egui::vec2(right, down))
}

#[cfg(test)]
mod tests {
    use game_core::catalog::{Catalog, ITEMS, ItemNumbers, Pattern};
    use game_core::chunk::Chunk;
    use game_core::movement::Spaces;
    use game_core::position::LocalPos;
    use game_core::{CHUNK_SIZE, WORLD_HEIGHT};
    use game_draw::{PEOPLE, Walk, looks};
    use glam::IVec2;

    use super::*;

    /// Land with a wall of a block with this pattern, 1 thick and 3 high, at z = 10.
    fn wall_of(pattern: Pattern) -> Terrain {
        let catalog = Catalog::parse(&ITEMS).unwrap();
        let mut numbers = ItemNumbers::default();
        numbers.extend(&catalog).unwrap();
        let pattern_of = |id: &str| Some(catalog.item(id)?.block.as_ref()?.look.as_ref()?.pattern);
        let mut entries = numbers.entries();
        let (block, _) = (entries.find(|(_, id)| pattern_of(id) == Some(Some(pattern)))).unwrap();
        let (looks, _) = looks(&catalog, &numbers, &Spaces::new(&catalog, &numbers));
        let mut chunks = vec![Chunk::default(); (WORLD_HEIGHT / CHUNK_SIZE) as usize];
        for x in 0..CHUNK_SIZE as i32 {
            for y in 0..3 {
                chunks[0].set(LocalPos::new(x, y, 10).unwrap(), block);
            }
        }
        let mut terrain = Terrain::new(looks, 32.0);
        terrain.insert(IVec2::ZERO, chunks);
        terrain
    }

    #[test]
    fn names_are_hidden_with_the_player() {
        let is_shown = |terrain: &Terrain, eyes: Vec3, feet: Vec3| {
            let player = Figure::new(PEOPLE.look_of("Ann"), feet, 0.0, &Walk::default());
            Name::above(&player, "Ann", &Camera::new(eyes, 0.0, 0.0), terrain).is_some()
        };
        let eyes = Vec3::new(16.5, 1.7, 5.5);
        let behind_wall = Vec3::new(16.5, 0.0, 15.5);
        for (pattern, hides) in [
            (Pattern::Log, true),
            (Pattern::Leaves, true),
            (Pattern::Glass, false),
            (Pattern::Plant, false),
        ] {
            let terrain = wall_of(pattern);
            assert_eq!(is_shown(&terrain, eyes, behind_wall), !hides, "{pattern:?}");
        }

        let terrain = wall_of(Pattern::Log);
        assert!(is_shown(&terrain, eyes, Vec3::new(16.5, 0.0, 8.5)));
        // Over the wall.
        assert!(is_shown(&terrain, eyes.with_y(6.0), behind_wall));
        // Too far away, on land that is not here.
        assert!(is_shown(&terrain, eyes, eyes - Vec3::Z * 31.0));
        assert!(!is_shown(&terrain, eyes, eyes - Vec3::Z * 33.0));
    }

    #[test]
    fn only_a_test_clock_is_shown() {
        let settings = include_str!("../../../../data/clock.toml");
        let settings = game_core::clock::Settings::parse(settings).unwrap();
        assert!(clock_lines(&settings.real_clock(1.8e9)).is_empty());

        let date = "06-21".parse().unwrap();
        for (day, year) in [(None, None), (Some(20.0), None), (Some(10.0), Some(600.0))] {
            let lines = clock_lines(&settings.test_clock(date, day, year));
            assert_eq!(lines, ["21 June  12:00", "17.1 h of daylight"]);
        }
    }

    #[test]
    fn names_are_placed_over_points_ahead() {
        let screen = Rect::from_min_size(Pos2::ZERO, egui::vec2(200.0, 100.0));
        let camera = Camera::new(Vec3::ZERO, 0.0, 0.0);
        let place = |x, y, z| on_screen(&camera, Vec3::new(x, y, z), screen);

        let center = place(0.0, 0.0, -10.0).unwrap();
        assert!(center.distance(screen.center()) < 0.01, "{center}");
        let right_and_up = place(1.0, 1.0, -10.0).unwrap();
        assert!(right_and_up.x > 100.0 && right_and_up.y < 50.0);
        assert_eq!(place(0.0, 0.0, 10.0), None);
    }
}
