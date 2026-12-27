//! What the server says about its world when the client joins: the rules of movement, the
//! blocks and how they look.

use std::error::Error;

use game_core::catalog::{Catalog, ItemNumbers};
use game_core::movement::{Settings, Spaces};
use game_draw::{Looks, Material, looks};

pub struct World {
    pub catalog: Catalog,
    pub numbers: ItemNumbers,
    pub movement: Settings,
    pub spaces: Spaces,
    pub looks: Looks,
    /// For the same numbers as `looks`, and then the undersides of slopes.
    pub materials: Vec<Material>,
}

impl World {
    /// Reads the files of items and the movement file, which may be untrusted, and the item ID
    /// of each block number.
    pub fn parse(
        items: &[(impl AsRef<str>, impl AsRef<str>)],
        movement: &str,
        numbers: impl IntoIterator<Item = (u16, String)>,
    ) -> Result<Self, Box<dyn Error>> {
        let catalog = Catalog::parse(items)?;
        let numbers = ItemNumbers::from_entries(numbers)?;
        let spaces = Spaces::new(&catalog, &numbers);
        let (looks, materials) = looks(&catalog, &numbers, &spaces);
        Ok(Self {
            movement: Settings::parse(movement)?,
            spaces,
            looks,
            materials,
            catalog,
            numbers,
        })
    }
}

#[cfg(test)]
pub mod tests {
    use game_core::catalog::ITEMS;
    use game_proto::ItemFile;

    pub const MOVEMENT: &str = include_str!("../../../../data/movement.toml");
    pub const HERDS: &str = include_str!("../../../../data/herds.toml");
    pub const BUILDING: &str = include_str!("../../../../data/building.toml");

    /// All items, as the server sends them.
    pub fn item_files() -> Vec<ItemFile> {
        let file = |(id, text): &(String, String)| ItemFile {
            id: id.to_owned(),
            text: text.to_owned(),
        };
        ITEMS.iter().map(file).collect()
    }
}
