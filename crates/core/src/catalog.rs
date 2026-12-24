//! The items and recipes that exist in the game, read from the text of the files in `data/`.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::num::NonZeroU32;

use serde::Deserialize;

/// One kind of thing in the game. An item with a `block` behavior can exist in the world.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    /// Permanent text ID.
    pub id: String,
    /// Name shown to players.
    pub name: String,
    pub category: String,
    pub texture: String,
    /// Gathered from the world, not crafted.
    #[serde(default)]
    pub raw: bool,
    /// Can no longer be crafted. Existing ones still work.
    #[serde(default)]
    pub retired: bool,
    pub block: Option<Block>,
    /// Light level the item gives off.
    pub light: Option<u8>,
}

/// Behavior of an item that can be placed in the world.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Block {
    /// Whether players collide with it.
    pub solid: bool,
    #[serde(default)]
    pub look: Look,
}

/// How a block is drawn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Look {
    /// A full cube that hides what is behind it.
    #[default]
    Opaque,
    /// A full cube with see-through pixels.
    Cutout,
    /// Two crossed upright squares with see-through pixels, for plants.
    Cross,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub output: RecipeOutput,
    /// Count needed of each item, by item ID.
    pub inputs: BTreeMap<String, NonZeroU32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeOutput {
    pub item: String,
    pub count: NonZeroU32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ItemFile {
    item: Vec<Item>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecipeFile {
    recipe: Vec<Recipe>,
}

/// A validated set of items and recipes.
#[derive(Debug, Clone)]
pub struct Catalog {
    items: Vec<Item>,
    recipes: Vec<Recipe>,
    index: HashMap<String, usize>,
}

impl Catalog {
    /// Parses and validates the text of `items.toml` and `recipes.toml`.
    pub fn parse(items: &str, recipes: &str) -> Result<Self, CatalogError> {
        let ItemFile { item: items } = toml::from_str(items).map_err(CatalogError::Items)?;
        let RecipeFile { recipe: recipes } =
            toml::from_str(recipes).map_err(CatalogError::Recipes)?;

        let mut index = HashMap::new();
        for (position, item) in items.iter().enumerate() {
            if index.insert(item.id.clone(), position).is_some() {
                return Err(CatalogError::DuplicateItem(item.id.clone()));
            }
        }
        let catalog = Self {
            items,
            recipes,
            index,
        };
        catalog.check_references()?;
        catalog.check_inputs_exist()?;
        catalog.check_inputs_are_raw()?;
        Ok(catalog)
    }

    fn check_references(&self) -> Result<(), CatalogError> {
        for recipe in &self.recipes {
            for id in recipe.inputs.keys().chain([&recipe.output.item]) {
                if self.item(id).is_none() {
                    return Err(CatalogError::UnknownItem {
                        output: recipe.output.item.clone(),
                        item: id.clone(),
                    });
                }
            }
        }
        Ok(())
    }

    /// A recipe without inputs would create items from nothing.
    fn check_inputs_exist(&self) -> Result<(), CatalogError> {
        match self.recipes.iter().find(|recipe| recipe.inputs.is_empty()) {
            Some(recipe) => Err(CatalogError::NoInputs {
                output: recipe.output.item.clone(),
            }),
            None => Ok(()),
        }
    }

    /// A design rule, not a technical limit. Nothing else relies on it.
    fn check_inputs_are_raw(&self) -> Result<(), CatalogError> {
        for recipe in &self.recipes {
            for id in recipe.inputs.keys() {
                if !self.item(id).is_some_and(|item| item.raw) {
                    return Err(CatalogError::InputNotRaw {
                        output: recipe.output.item.clone(),
                        input: id.clone(),
                    });
                }
            }
        }
        Ok(())
    }

    /// All items in file order, including retired ones.
    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn item(&self, id: &str) -> Option<&Item> {
        self.index.get(id).map(|&position| &self.items[position])
    }

    /// All recipes in file order, including those for retired items.
    pub fn recipes(&self) -> &[Recipe] {
        &self.recipes
    }

    /// The recipes players can use: those whose output is not retired.
    pub fn craftable_recipes(&self) -> impl Iterator<Item = &Recipe> {
        self.recipes.iter().filter(|recipe| {
            self.item(&recipe.output.item)
                .is_some_and(|item| !item.retired)
        })
    }
}

#[derive(Debug)]
pub enum CatalogError {
    /// The items text is not valid TOML or has wrong, missing or unknown fields.
    Items(toml::de::Error),
    /// The recipes text is not valid TOML or has wrong, missing or unknown fields.
    /// This includes counts of zero.
    Recipes(toml::de::Error),
    DuplicateItem(String),
    UnknownItem {
        output: String,
        item: String,
    },
    NoInputs {
        output: String,
    },
    InputNotRaw {
        output: String,
        input: String,
    },
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Items(error) => write!(f, "invalid items: {error}"),
            Self::Recipes(error) => write!(f, "invalid recipes: {error}"),
            Self::DuplicateItem(id) => write!(f, "item ID \"{id}\" is used twice"),
            Self::UnknownItem { output, item } => {
                write!(
                    f,
                    "recipe for \"{output}\" refers to unknown item \"{item}\""
                )
            }
            Self::NoInputs { output } => write!(f, "recipe for \"{output}\" has no inputs"),
            Self::InputNotRaw { output, input } => {
                write!(
                    f,
                    "recipe for \"{output}\" uses \"{input}\", which is not raw"
                )
            }
        }
    }
}

impl std::error::Error for CatalogError {}

/// The number for air, which is not an item.
pub const AIR: u16 = 0;

/// One world's permanent mapping between item IDs and the compact numbers stored in chunks.
///
/// Numbers are given out in order from 1 and never change or get reused, even if an item
/// leaves the catalog.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ItemNumbers {
    /// The ID with number `n` is at `n - 1`.
    ids: Vec<String>,
    numbers: HashMap<String, u16>,
}

impl ItemNumbers {
    /// Rebuilds a saved mapping from its [`entries`](Self::entries), in any order.
    pub fn from_entries(
        entries: impl IntoIterator<Item = (u16, String)>,
    ) -> Result<Self, ItemNumbersError> {
        let mut entries: Vec<_> = entries.into_iter().collect();
        entries.sort();
        let mut mapping = Self::default();
        for (number, id) in entries {
            if mapping.numbers.contains_key(&id) || mapping.add(&id)? != number {
                return Err(ItemNumbersError::Corrupt { number, id });
            }
        }
        Ok(mapping)
    }

    /// Every number and its ID, to be saved with the world.
    pub fn entries(&self) -> impl Iterator<Item = (u16, &str)> {
        (1..=u16::MAX).zip(self.ids.iter().map(String::as_str))
    }

    /// Gives a number to each catalog item that has none. Existing numbers stay the same.
    pub fn extend(&mut self, catalog: &Catalog) -> Result<(), ItemNumbersError> {
        for item in catalog.items() {
            if !self.numbers.contains_key(&item.id) {
                self.add(&item.id)?;
            }
        }
        Ok(())
    }

    pub fn number(&self, id: &str) -> Option<u16> {
        self.numbers.get(id).copied()
    }

    /// The item ID for a number, or `None` for [`AIR`] and numbers not in use.
    pub fn id(&self, number: u16) -> Option<&str> {
        let position = usize::from(number).checked_sub(1)?;
        self.ids.get(position).map(String::as_str)
    }

    fn add(&mut self, id: &str) -> Result<u16, ItemNumbersError> {
        let number = u16::try_from(self.ids.len() + 1).map_err(|_| ItemNumbersError::Full)?;
        self.ids.push(id.to_owned());
        self.numbers.insert(id.to_owned(), number);
        Ok(number)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ItemNumbersError {
    /// All numbers are in use.
    Full,
    /// A saved entry repeats an ID or number, uses the number for air, or follows a gap.
    Corrupt { number: u16, id: String },
}

impl fmt::Display for ItemNumbersError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Full => write!(f, "no item numbers are left"),
            Self::Corrupt { number, id } => {
                write!(f, "saved item number {number} for \"{id}\" is inconsistent")
            }
        }
    }
}

impl std::error::Error for ItemNumbersError {}
