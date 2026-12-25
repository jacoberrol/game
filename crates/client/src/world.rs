//! What the server says about its world when the client joins: the rules of movement, the
//! blocks and how they look.

use std::error::Error;

use game_core::catalog::{Catalog, ItemNumbers, Look};
use game_core::movement::{Settings, SolidBlocks};

use crate::mesh::{BlockLook, Looks};
use crate::textures::Texture;

/// Most layers that every graphics device supports in a texture array.
const MAX_TEXTURES: usize = 256;

pub struct World {
    pub movement: Settings,
    pub solid: SolidBlocks,
    pub looks: Looks,
    /// The layers of the texture array.
    pub textures: Vec<Texture>,
}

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
        let (looks, textures) = looks(&catalog, &numbers)?;
        Ok(Self {
            movement: Settings::parse(movement)?,
            solid: SolidBlocks::new(&catalog, &numbers),
            looks,
            textures,
        })
    }
}

/// The texture of blocks that are not in the catalog.
pub fn unknown_texture() -> Texture {
    Texture {
        name: "unknown".to_owned(),
        look: Look::Opaque,
    }
}

/// How each block number looks, and the textures for that.
fn looks(
    catalog: &Catalog,
    numbers: &ItemNumbers,
) -> Result<(Looks, Vec<Texture>), Box<dyn Error>> {
    let mut textures = vec![unknown_texture()];
    let unknown = BlockLook {
        look: textures[0].look,
        layer: 0,
    };
    let mut by_number = vec![unknown];
    for (_, id) in numbers.entries() {
        let item = catalog.item(id);
        let block = item.and_then(|item| Some((&item.texture, item.block.as_ref()?.look)));
        by_number.push(match block {
            Some((texture, look)) => {
                // The name becomes part of a path.
                let allowed = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
                if !texture.chars().all(allowed) {
                    return Err(format!("invalid texture name {texture:?}").into());
                }
                if textures.len() == MAX_TEXTURES {
                    return Err("too many blocks with textures".into());
                }
                let layer = u16::try_from(textures.len())?;
                textures.push(Texture {
                    name: texture.clone(),
                    look,
                });
                BlockLook { look, layer }
            }
            None => unknown,
        });
    }
    Ok((Looks { unknown, by_number }, textures))
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub const ITEMS: &str = include_str!("../../../data/items.toml");
    pub const RECIPES: &str = include_str!("../../../data/recipes.toml");
    pub const MOVEMENT: &str = include_str!("../../../data/movement.toml");

    #[test]
    fn every_block_in_the_catalog_gets_its_look_and_texture() {
        let catalog = Catalog::parse(ITEMS, RECIPES).unwrap();
        let mut entries = vec![(1, "gone".to_owned())];
        entries.extend((2..).zip(catalog.items().iter().map(|item| item.id.clone())));
        let numbers = ItemNumbers::from_entries(entries).unwrap();

        let (looks, textures) = looks(&catalog, &numbers).unwrap();

        assert_eq!(looks.by_number[1], looks.unknown);
        for item in catalog.items() {
            let look = looks.by_number[usize::from(numbers.number(&item.id).unwrap())];
            match &item.block {
                Some(block) => assert_eq!(
                    textures[usize::from(look.layer)],
                    Texture {
                        name: item.texture.clone(),
                        look: block.look
                    }
                ),
                None => assert_eq!(look, looks.unknown),
            }
        }
    }

    #[test]
    fn textures_that_cannot_be_used_are_errors() {
        let parse = |texture: &str, count: u16| {
            let ids = (1..=count).map(|number| (number, format!("item{number}")));
            let items: String = (ids.clone())
                .map(|(_, id)| {
                    format!(
                        "[[item]]\nid = \"{id}\"\nname = \"\"\ncategory = \"\"\n\
                         texture = \"{texture}\"\nblock = {{ solid = true }}\n"
                    )
                })
                .collect();
            World::parse(&items, "recipe = []", MOVEMENT, ids)
        };
        assert!(parse("stone", 255).is_ok());
        assert!(parse("stone", 256).is_err());
        assert!(parse("../secret", 1).is_err());
    }
}
