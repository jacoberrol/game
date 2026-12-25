//! Pictures of items for the overlay.

use std::collections::HashMap;

use egui::Rect;
use game_core::catalog::{Catalog, Item};
use game_draw::{Gpu, Scene, draw_items, item_corners};

/// The pictures of all items of a catalog, in one texture.
pub struct Icons {
    pub texture: egui::TextureId,
    /// Which part of the texture each item ID has.
    parts: HashMap<String, Rect>,
}

impl Icons {
    pub fn new(
        gpu: &Gpu,
        scene: &Scene,
        renderer: &mut egui_wgpu::Renderer,
        catalog: &Catalog,
    ) -> Self {
        let shown = draw_items(gpu, scene, catalog);
        let filter = wgpu::FilterMode::Linear;
        Self {
            texture: renderer.register_native_texture(&gpu.device, &shown, filter),
            parts: parts(catalog.items()),
        }
    }

    /// The part of the texture with an item, if it is in the catalog.
    pub fn part(&self, item: &str) -> Option<Rect> {
        self.parts.get(item).copied()
    }

    /// Knows which part of the texture each item would have, without drawing it.
    #[cfg(test)]
    pub fn not_drawn(catalog: &Catalog) -> Self {
        Self {
            texture: egui::TextureId::default(),
            parts: parts(catalog.items()),
        }
    }
}

fn parts(items: &[Item]) -> HashMap<String, Rect> {
    let part = |(number, item): (u32, &Item)| {
        let [low, high] = item_corners(items, number).map(|corner| corner.to_array().into());
        (item.id.clone(), Rect::from_min_max(low, high))
    };
    (0..).zip(items).map(part).collect()
}
