//! Looks that are put together from layers.

use std::fmt;

use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};

use super::MAX_COLORS;

/// The most layers of one look.
pub const MAX_LAYERS: usize = 8;

/// What is painted over the first color of a block, in the order of the file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Layers(pub Vec<Layer>);

/// Something that is painted over the layers before it. It has only the settings that its kind
/// [has](LayerKind::settings).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layer {
    /// Only for people, and so that an item can change a layer of its family.
    #[serde(skip)]
    pub name: String,
    pub kind: LayerKind,
    /// Which color of the block it has, from 1 to 3. Without it, the second.
    pub color: Option<u8>,
    /// How much of what is below it covers, from 0 to 1. Without it, 1.
    pub strength: Option<f32>,
    /// The part of the block that it is on, from 0.1 to 0.9. Without it, 0.5.
    pub amount: Option<f32>,
}

/// How a layer is painted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayerKind {
    /// Uneven patches, a little wider than high.
    Patches,
    /// A few thin lines.
    Cracks,
    /// Small round stones, as in dirt.
    Pebbles,
    /// Long boards, each with more or less of the color.
    Boards,
    /// Bricks with dark joints, each with more or less of the color.
    Bricks,
    /// Rows of round tiles, each with more or less of the color.
    Tiles,
    /// Broad stripes of cloth, with folds.
    Stripes,
    /// Stitches along the outer edges.
    Stitches,
    /// A metal plate on each block, with rivets and a sheen in the color.
    Plates,
}

impl LayerKind {
    /// The names of the settings that change how it looks.
    fn settings(self) -> &'static [&'static str] {
        match self {
            Self::Patches => &["color", "strength", "amount"],
            Self::Cracks => &[],
            Self::Pebbles => &["color", "strength"],
            Self::Boards
            | Self::Bricks
            | Self::Tiles
            | Self::Stripes
            | Self::Stitches
            | Self::Plates => &["color"],
        }
    }
}

impl Layers {
    /// The first wrong part and what is wrong with it. Looks can come from an untrusted server.
    pub(super) fn problem(&self) -> Option<(String, String)> {
        if let Some(layer) = self.0.get(MAX_LAYERS) {
            let problem = format!("there can be at most {MAX_LAYERS} layers");
            return Some((layer.name.clone(), problem));
        }
        self.0.iter().find_map(|layer| {
            let (setting, problem) = layer.problem()?;
            Some((format!("{}.{setting}", layer.name), problem))
        })
    }
}

impl Layer {
    fn problem(&self) -> Option<(&'static str, String)> {
        // Not a number is in no range.
        let is_in = |value: Option<f32>, low, high| value.is_none_or(|v| (low..=high).contains(&v));
        let color = 1..=MAX_COLORS as u8;
        for (name, is_given, is_right, range) in [
            (
                "color",
                self.color.is_some(),
                self.color.is_none_or(|number| color.contains(&number)),
                "1, 2 or 3, which is one of the colors of the block",
            ),
            (
                "strength",
                self.strength.is_some(),
                is_in(self.strength, 0.0, 1.0),
                "from 0 to 1",
            ),
            (
                "amount",
                self.amount.is_some(),
                is_in(self.amount, 0.1, 0.9),
                "from 0.1 to 0.9",
            ),
        ] {
            let known = self.kind.settings();
            if is_given && !known.contains(&name) {
                let kind = format!("{:?}", self.kind).to_lowercase();
                let known = match known {
                    [] => format!("Write only {{ kind = \"{kind}\" }}"),
                    _ => format!("They have: {}", known.join(", ")),
                };
                return Some((name, format!("{kind} have no {name}. {known}")));
            } else if !is_right {
                return Some((name, format!("{name} must be {range}")));
            }
        }
        None
    }
}

/// Keeps the order, which a map would not.
impl<'de> Deserialize<'de> for Layers {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct InOrder;

        impl<'de> Visitor<'de> for InOrder {
            type Value = Layers;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("layers")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Layers, A::Error> {
                let mut layers = Vec::new();
                while let Some((name, layer)) = map.next_entry::<String, Layer>()? {
                    layers.push(Layer { name, ..layer });
                }
                Ok(Layers(layers))
            }
        }

        deserializer.deserialize_map(InOrder)
    }
}
