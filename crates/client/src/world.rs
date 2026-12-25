//! What the server says about its world when the client joins: the rules of movement, the
//! blocks and how they look.

use std::error::Error;

use bytemuck::{Pod, Zeroable};
use game_core::catalog::{Catalog, Color, ItemNumbers, Look, MAX_COLORS, Pattern, Sprinkle};
use game_core::movement::{Settings, SolidBlocks};

use crate::mesh::{BlockLook, Chance, Looks, Shape};

pub struct World {
    pub movement: Settings,
    pub solid: SolidBlocks,
    pub looks: Looks,
    /// For the same numbers as `looks`.
    pub materials: Vec<Material>,
}

/// How the shader paints a kind of block. All colors are linear.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct Material {
    colors: [LinearColor; MAX_COLORS],
    lumps: LinearColor,
    flowers: [LinearColor; MAX_COLORS],
    autumn: [LinearColor; MAX_COLORS],
    /// The number of the [`Pattern`]. The others are not used.
    pattern: [u32; 4],
}

/// Red, green and blue. The last number is not used.
type LinearColor = [f32; 4];

impl World {
    /// Reads the text of the catalog and movement files, which may be untrusted, and the
    /// item ID of each block number.
    pub fn parse(
        items: &str,
        recipes: &str,
        movement: &str,
        numbers: impl IntoIterator<Item = (u16, String)>,
    ) -> Result<Self, Box<dyn Error>> {
        let catalog = Catalog::parse(items, recipes)?;
        let numbers = ItemNumbers::from_entries(numbers)?;
        let (looks, materials) = looks(&catalog, &numbers);
        Ok(Self {
            movement: Settings::parse(movement)?,
            solid: SolidBlocks::new(&catalog, &numbers),
            looks,
            materials,
        })
    }
}

/// How each block number looks. The first is for numbers without an item ID, and an item
/// without look data gets a plain look that depends on its ID.
fn looks(catalog: &Catalog, numbers: &ItemNumbers) -> (Looks, Vec<Material>) {
    let ids = std::iter::once("").chain(numbers.entries().map(|(_, id)| id));
    let looks = ids.map(|id| {
        let block = catalog.item(id).and_then(|item| item.block.as_ref());
        let mut look = block
            .and_then(|block| block.look.clone())
            .unwrap_or_default();
        if look.colors.is_empty() {
            look.colors = colors_from_id(id).to_vec();
        }
        (block_look(&look), material(&look))
    });
    let (looks, materials) = looks.unzip();
    (Looks(looks), materials)
}

fn block_look(look: &Look) -> BlockLook {
    let chance = |sprinkle: &Option<Sprinkle>| {
        sprinkle.as_ref().map_or(Chance::default(), |s| Chance {
            part: s.chance,
            colors: s.colors.len() as u8,
        })
    };
    BlockLook {
        shape: match look.pattern {
            Pattern::Leaves => Shape::Clump,
            Pattern::Plant => Shape::Plant,
            Pattern::Glass => Shape::Pane,
            _ => Shape::Cube,
        },
        rounding: look.rounding,
        lumps: look.lumps.as_ref().map_or(0, |lumps| lumps.count),
        tufts: look.tufts,
        flowers: chance(&look.flowers),
        autumn: chance(&look.autumn),
    }
}

fn material(look: &Look) -> Material {
    let all = |colors: &[Color]| {
        std::array::from_fn(|index| colors.get(index).copied().map_or([0.0; 4], to_linear))
    };
    let sprinkled = |sprinkle: &Option<Sprinkle>| all(sprinkle.as_ref().map_or(&[], |s| &s.colors));
    let mut colors = all(&look.colors);
    let main = colors[0];
    // The second color is mostly for what is light, and the third for what is dark.
    if look.colors.len() < 2 {
        colors[1] = main.map(|channel| channel + 0.25 * (1.0 - channel));
    }
    if look.colors.len() < 3 {
        colors[2] = main.map(|channel| channel * 0.6);
    }
    Material {
        colors,
        lumps: (look.lumps.as_ref()).map_or([0.0; 4], |lumps| to_linear(lumps.color)),
        flowers: sprinkled(&look.flowers),
        autumn: sprinkled(&look.autumn),
        pattern: [look.pattern as u32, 0, 0, 0],
    }
}

/// Three colors that are always the same for an ID, and most likely unlike those of others.
fn colors_from_id(id: &str) -> [Color; MAX_COLORS] {
    // The FNV-1a hash, which gives the same result on every computer.
    let mut random = id.bytes().fold(0xcbf2_9ce4_8422_2325, |hash: u64, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    // The SplitMix64 random number generator, as a number from 0 to 1.
    let mut random = move || {
        random = random.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut bits = random;
        bits = (bits ^ (bits >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        bits = (bits ^ (bits >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((bits ^ (bits >> 31)) >> 40) as f32 / (1 << 24) as f32
    };
    let color = |hue: f32, saturation: f32, brightness: f32| {
        Color([0.0, 4.0, 2.0].map(|offset| {
            let strength = ((hue * 6.0 + offset) % 6.0 - 3.0).abs() - 1.0;
            let channel = brightness * (1.0 - saturation * (1.0 - strength.clamp(0.0, 1.0)));
            (channel * 255.0) as u8
        }))
    };
    let (hue, dots) = (random(), random());
    let saturation = 0.2 + 0.3 * random();
    let brightness = 0.6 + 0.2 * random();
    [
        color(hue, saturation, brightness),
        color(hue, saturation * 0.8, brightness + 0.1),
        color(dots, 0.5, 0.45),
    ]
}

fn to_linear(Color(channels): Color) -> LinearColor {
    let [r, g, b] = channels.map(|channel| {
        let channel = f32::from(channel) / 255.0;
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    });
    [r, g, b, 1.0]
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub const ITEMS: &str = include_str!("../../../data/items.toml");
    pub const RECIPES: &str = include_str!("../../../data/recipes.toml");
    pub const MOVEMENT: &str = include_str!("../../../data/movement.toml");

    #[test]
    fn everything_in_the_catalog_looks_different() {
        let catalog = Catalog::parse(ITEMS, RECIPES).unwrap();
        let mut entries = vec![(1, "gone".to_owned())];
        entries.extend((2..).zip(catalog.items().iter().map(|item| item.id.clone())));
        let numbers = ItemNumbers::from_entries(entries).unwrap();

        let (looks, materials) = looks(&catalog, &numbers);

        assert_eq!(looks.0.len(), catalog.items().len() + 2);
        assert_eq!(materials.len(), looks.0.len());
        for (index, material) in materials.iter().enumerate() {
            for other in &materials[..index] {
                // By any of the colors that show on the sides.
                let colors = |m: &Material| [m.colors[0], m.colors[1], m.colors[2], m.lumps];
                let difference = (colors(material).as_flattened().iter())
                    .zip(colors(other).as_flattened())
                    .map(|(a, b)| (a - b).abs())
                    .fold(0.0, f32::max);
                assert!(difference > 0.05, "{index}: {material:?} {other:?}");
            }
        }
    }

    #[test]
    fn a_block_without_look_data_keeps_its_colors() {
        assert_eq!(colors_from_id("mud"), colors_from_id("mud"));
        assert_ne!(colors_from_id("mud"), colors_from_id("mug"));
    }

    #[test]
    fn missing_colors_come_from_the_first() {
        let look = Look {
            colors: vec![Color([100; 3])],
            ..Look::default()
        };
        let [main, light, dark] = material(&look).colors;
        assert!(dark[0] < main[0] && main[0] < light[0]);
    }
}
