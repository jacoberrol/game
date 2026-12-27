//! How each kind of block looks, worked out from the catalog.

use bytemuck::{Pod, Zeroable};
use game_core::catalog::{
    Catalog, Color, ItemNumbers, Look, MAX_COLORS, MAX_LAYERS, Pattern, Sprinkle,
};
use game_core::movement::Spaces;
use game_core::random::Random;
use game_core::slope::Role;

use crate::mesh::{BlockLook, Chance, Looks, Shape};

/// How the shader paints a kind of block. All colors are linear.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct Material {
    colors: [LinearColor; MAX_COLORS],
    lumps: LinearColor,
    flowers: [LinearColor; MAX_COLORS],
    autumn: [LinearColor; MAX_COLORS],
    /// The number of the [`Pattern`], or [`LAYERED`] and the number of layers. The others are not
    /// used.
    pattern: [u32; 4],
    layers: [Layer; MAX_LAYERS],
}

/// How the shader paints a layer.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
struct Layer {
    color: [f32; 3],
    /// The number of the [`LayerKind`](game_core::catalog::LayerKind).
    kind: u32,
    strength: f32,
    amount: f32,
    /// How many layers are before it.
    number: f32,
    _unused: f32,
}

/// Instead of the number of a [`Pattern`], for a look that is made from layers.
pub const LAYERED: u32 = u32::MAX;

/// Red, green and blue. The last number is not used.
type LinearColor = [f32; 4];

/// How each block number looks. The first is for numbers without an item ID, and an item
/// without look data gets a plain look that depends on its ID. After them come the undersides of
/// slopes.
pub fn looks(catalog: &Catalog, numbers: &ItemNumbers, spaces: &Spaces) -> (Looks, Vec<Material>) {
    let unknown = std::iter::once((None, ""));
    let entries = unknown.chain((numbers.entries()).map(|(number, id)| (Some(number), id)));
    let known = 1 + numbers.entries().count();
    let mut insides = Vec::new();
    let looks = entries.map(|(number, id)| {
        let block = catalog.item(id).and_then(|item| item.block.as_ref());
        let look = colored_look(block.and_then(|block| block.look.as_ref()), id);
        let (mut shape, material) = look_of(&look);
        shape.light = catalog.item(id).and_then(|item| item.light).unwrap_or(0) as u8;
        shape.role = spaces.role(number);
        if let Some(slopes) = block.and_then(|block| block.slopes.as_ref()) {
            shape.inside = (known + insides.len()) as u16;
            insides.push(look_of(&slopes.inside));
        }
        (shape, material)
    });
    let looks: Vec<_> = looks.collect();
    let (looks, materials) = looks.into_iter().chain(insides).unzip();
    (Looks(looks), materials)
}

/// The look for the item with this ID. Without any colors, it gets some that depend on the ID.
pub fn colored_look(look: Option<&Look>, id: &str) -> Look {
    let mut look = look.cloned().unwrap_or_default();
    if look.colors.is_empty() {
        look.colors = colors_from_id(id).to_vec();
    }
    look
}

/// What the mesh and what the shader need for a look.
pub fn look_of(look: &Look) -> (BlockLook, Material) {
    (block_look(look), material(look))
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
            Some(Pattern::Leaves) => Shape::Clump,
            Some(Pattern::Plant) => Shape::Plant,
            Some(Pattern::Glass) => Shape::Pane,
            Some(Pattern::Door) => Shape::Door,
            Some(Pattern::Ladder) => Shape::Ladder,
            _ => Shape::Cube,
        },
        is_wood: look.pattern == Some(Pattern::Log),
        rounding: look.rounding,
        lumps: look.lumps.as_ref().map_or(0, |lumps| lumps.count as u8),
        tufts: look.tufts,
        flowers: chance(&look.flowers),
        autumn: chance(&look.autumn),
        light: 0,
        role: Role::Solid,
        inside: 0,
        is_wall: !matches!(look.pattern, Some(Pattern::Chest | Pattern::Lamp)),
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
    let mut layers = [Layer::default(); MAX_LAYERS];
    let given = look.layers.as_ref().map(|layers| layers.0.as_slice());
    for (number, (to, layer)) in layers.iter_mut().zip(given.unwrap_or_default()).enumerate() {
        let [r, g, b, _] = colors[usize::from(layer.color.unwrap_or(2)) - 1];
        *to = Layer {
            color: [r, g, b],
            kind: layer.kind as u32,
            strength: layer.strength.unwrap_or(1.0),
            amount: layer.amount.unwrap_or(0.5),
            number: number as f32,
            _unused: 0.0,
        };
    }
    let pattern = look.pattern.unwrap_or(Pattern::Plain) as u32;
    Material {
        colors,
        lumps: (look.lumps.as_ref()).map_or([0.0; 4], |lumps| to_linear(lumps.color)),
        flowers: sprinkled(&look.flowers),
        autumn: sprinkled(&look.autumn),
        pattern: match given {
            Some(given) => [LAYERED, given.len() as u32, 0, 0],
            None => [pattern, 0, 0, 0],
        },
        layers,
    }
}

/// Three colors that are always the same for an ID, and most likely unlike those of others.
fn colors_from_id(id: &str) -> [Color; MAX_COLORS] {
    let mut random = Random::from_text(id);
    let mut random = || random.fraction();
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

pub fn to_linear(Color(channels): Color) -> LinearColor {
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
mod tests {
    use game_core::catalog::{ITEMS, Item, Layer, LayerKind, Layers};

    use super::*;

    #[test]
    fn everything_in_the_catalog_looks_different() {
        let catalog = Catalog::parse(&ITEMS).unwrap();
        let mut entries = vec![(1, "gone".to_owned())];
        entries.extend((2..).zip(catalog.items().iter().map(|item| item.id.clone())));
        let numbers = ItemNumbers::from_entries(entries).unwrap();

        let (looks, materials) = looks(&catalog, &numbers, &Spaces::new(&catalog, &numbers));

        let has_slopes = |item: &&Item| item.block.as_ref().is_some_and(|b| b.slopes.is_some());
        let undersides = catalog.items().iter().filter(has_slopes).count();
        assert_eq!(looks.0.len(), catalog.items().len() + 2 + undersides);
        assert_eq!(materials.len(), looks.0.len());
        // Rich ore has the colors of ore, but more and larger lumps.
        let has_large_lumps = |index: usize| looks.0[index].lumps > 5;
        for (index, material) in materials.iter().enumerate() {
            for (number, other) in materials[..index].iter().enumerate() {
                // By any of the colors that show on the sides.
                let colors = |m: &Material| [m.colors[0], m.colors[1], m.colors[2], m.lumps];
                let difference = (colors(material).as_flattened().iter())
                    .zip(colors(other).as_flattened())
                    .map(|(a, b)| (a - b).abs())
                    .fold(0.0, f32::max);
                let differs =
                    difference > 0.05 || has_large_lumps(index) != has_large_lumps(number);
                assert!(differs, "{index}: {material:?} {other:?}");
            }
        }
    }

    #[test]
    fn blocks_shine_as_far_as_their_number_says() {
        let catalog = Catalog::parse(&ITEMS).unwrap();
        let mut numbers = ItemNumbers::default();
        numbers.extend(&catalog).unwrap();
        let (looks, _) = looks(&catalog, &numbers, &Spaces::new(&catalog, &numbers));
        for (number, id) in numbers.entries() {
            let light = catalog.item(id).and_then(|item| item.light);
            assert_eq!(i64::from(looks.light(number)), light.unwrap_or(0), "{id}");
        }
        assert!(numbers.entries().any(|(number, _)| looks.light(number) > 0));
        assert_eq!(looks.light(game_core::catalog::AIR), 0);
    }

    #[test]
    fn a_block_without_look_data_keeps_its_colors() {
        assert_eq!(colors_from_id("mud"), colors_from_id("mud"));
        assert_ne!(colors_from_id("mud"), colors_from_id("mug"));
    }

    #[test]
    fn layers_reach_the_shader_in_their_order() {
        let layer = |kind| Layer {
            name: String::new(),
            kind,
            color: None,
            strength: None,
            amount: None,
        };
        let look = Look {
            colors: [10, 20, 30].map(|channel| Color([channel; 3])).to_vec(),
            layers: Some(Layers(vec![
                layer(LayerKind::Pebbles),
                Layer {
                    color: Some(3),
                    strength: Some(0.2),
                    amount: Some(0.3),
                    ..layer(LayerKind::Patches)
                },
            ])),
            ..Look::default()
        };
        let material = material(&look);
        assert_eq!(material.pattern[..2], [LAYERED, 2]);
        let color = |number: usize| <[f32; 3]>::try_from(&material.colors[number][..3]).unwrap();
        let painted = material.layers.map(|layer| {
            (
                layer.kind,
                layer.color,
                layer.strength,
                layer.amount,
                layer.number,
            )
        });
        assert_eq!(
            painted[..2],
            [
                (LayerKind::Pebbles as u32, color(1), 1.0, 0.5, 0.0),
                (LayerKind::Patches as u32, color(2), 0.2, 0.3, 1.0),
            ]
        );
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
