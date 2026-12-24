//! The world to draw and how its blocks look.

use std::error::Error;

use game_core::catalog::{Catalog, ItemNumbers, Look};
use game_core::worldgen::{Settings, WorldGenerator};
use glam::Vec3;

use crate::mesh::{BlockLook, Looks};
use crate::textures::Texture;

const ITEMS: &str = include_str!("../../../data/items.toml");
const RECIPES: &str = include_str!("../../../data/recipes.toml");
const WORLDGEN: &str = include_str!("../../../data/worldgen.toml");

/// Used until the world comes from a server.
const SEED: u64 = 1;

pub struct World {
    pub generator: WorldGenerator,
    pub looks: Looks,
    /// The layers of the texture array.
    pub textures: Vec<Texture>,
}

impl World {
    pub fn load() -> Result<Self, Box<dyn Error>> {
        let catalog = Catalog::parse(ITEMS, RECIPES)?;
        let mut numbers = ItemNumbers::default();
        numbers.extend(&catalog)?;
        let settings = Settings::parse(WORLDGEN, &catalog)?;
        let generator = WorldGenerator::new(SEED, &settings, &numbers)?;
        let (looks, textures) = looks(&catalog, &numbers)?;
        Ok(Self {
            generator,
            looks,
            textures,
        })
    }

    /// Where the feet of new players are.
    pub fn spawn(&self) -> Vec3 {
        let block = self.generator.spawn();
        Vec3::new(
            block.x() as f32 + 0.5,
            block.y() as f32,
            block.z() as f32 + 0.5,
        )
    }
}

/// How each block number looks, and the textures for that.
fn looks(
    catalog: &Catalog,
    numbers: &ItemNumbers,
) -> Result<(Looks, Vec<Texture>), Box<dyn Error>> {
    let unknown = BlockLook {
        look: Look::Opaque,
        layer: 0,
    };
    let mut textures = vec![Texture {
        name: "unknown".to_owned(),
        look: unknown.look,
    }];
    let mut by_number = vec![unknown];
    for (_, id) in numbers.entries() {
        let item = catalog.item(id);
        let block = item.and_then(|item| Some((&item.texture, item.block.as_ref()?.look)));
        by_number.push(match block {
            Some((texture, look)) => {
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
mod tests {
    use super::*;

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
}
