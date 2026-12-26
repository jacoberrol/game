//! Draws the world: blocks, light, sky, plants, people and pictures of items. It knows how they
//! look, and nothing about the network, inventories or pages. What is listed here is all that it
//! offers.

mod animal;
mod body;
mod branches;
mod camera;
mod decorations;
mod figure;
mod foliage;
mod glow;
mod hair;
mod highlight;
mod icons;
mod joinery;
mod light;
mod looks;
mod mesh;
mod people;
mod pose;
mod region;
mod render;
mod shaders;
mod slopes;
mod terrain;

pub use animal::{Animal, Bearing};
pub use camera::Camera;
pub use figure::Figure;
pub use highlight::Highlight;
pub use icons::{Model, draw_items, item_corners};
pub use light::Daylight;
pub use looks::{Material, colored_look, looks};
pub use mesh::Looks;
pub use people::PEOPLE;
pub use pose::{Walk, is_in_air, on_slope, step_length};
pub use render::{Gpu, Scene, cannot_draw, instance};
pub use terrain::{Column, Terrain, VIEW_DISTANCE, chunk_positions, columns_in_view, in_world};
