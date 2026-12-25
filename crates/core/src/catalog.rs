//! The items and recipes that exist in the game, read from the text of the files in `data/`.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::num::NonZeroU32;

use serde::Deserialize;

use crate::block::MAX_ITEM_NUMBER;

/// One kind of thing in the game. An item with a `block` behavior can exist in the world.
#[derive(Debug, Clone, PartialEq, Deserialize)]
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
    /// How many blocks far it shines when it is placed, from 1 to [`MAX_LIGHT`].
    pub light: Option<u8>,
    pub tool: Option<Tool>,
    pub storage: Option<Storage>,
    /// Whether players can open and close the block. Closed, nobody can walk through it. Doors of
    /// one kind that are above each other and face the same way open together.
    #[serde(default)]
    pub door: bool,
    /// Whether players can climb the block.
    #[serde(default)]
    pub ladder: bool,
    /// What it sounds like. Without one, it sounds like the default.
    pub material: Option<Material>,
}

/// What an item sounds like when it is dug, placed or walked on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Material {
    /// Also for items without a material, because it is the least remarkable sound.
    #[default]
    Earth,
    Stone,
    Wood,
    Metal,
    Glass,
    Cloth,
    Leaves,
}

impl Material {
    pub const ALL: [Self; 7] = [
        Self::Earth,
        Self::Stone,
        Self::Wood,
        Self::Metal,
        Self::Glass,
        Self::Cloth,
        Self::Leaves,
    ];
}

/// Behavior of an item that makes digging faster for whoever carries it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tool {
    /// How many times as fast as by hand, from 1 to 100.
    pub speed: f64,
}

/// Behavior of a block that players can put items into.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Storage {
    /// The most items in one block, all kinds together, from 1 to 1,000,000.
    pub limit: u32,
}

/// How many of each item, by item ID.
pub type ItemCounts = BTreeMap<String, NonZeroU32>;

/// Behavior of an item that can be placed in the world.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Block {
    /// Whether players collide with it.
    pub solid: bool,
    /// Whether such blocks become one smooth [slope](crate::slope) where they are laid as stairs.
    pub slopes: Option<Slopes>,
    /// Without it, the block cannot be dug.
    pub dig: Option<Dig>,
    /// Without one, the client makes up a plain look from the item's ID.
    pub look: Option<Look>,
}

/// How blocks form slopes.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slopes {
    /// From the top straight down to the underside, in blocks, from 0.1 to 1.
    pub thickness: f64,
    /// How the underside is drawn.
    pub inside: Look,
}

/// How a block is dug.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dig {
    /// Time it takes by hand, above 0 and at most 600.
    pub seconds: f64,
    /// May be nothing.
    #[serde(default)]
    pub gives: ItemCounts,
}

/// How a block is drawn. Every part is optional.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Look {
    pub pattern: Pattern,
    /// Up to 3. [`Pattern`] says what they are for. The client works out missing ones.
    pub colors: Vec<Color>,
    /// Radius of the outer edges in blocks, from 0 to 0.4.
    pub rounding: f32,
    /// Lumps that stick out of each side.
    pub lumps: Option<Lumps>,
    /// The part of these blocks, from 0 to 1, with a small tuft on top.
    pub tufts: f32,
    /// The part of these blocks with a flower on top. Each has one of the colors.
    pub flowers: Option<Sprinkle>,
    /// The part of the trees whose leaves have turned. Each has one of the colors.
    pub autumn: Option<Sprinkle>,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            pattern: Pattern::default(),
            colors: Vec::new(),
            rounding: 0.06,
            lumps: None,
            tufts: 0.0,
            flowers: None,
            autumn: None,
        }
    }
}

/// How the sides of a block are painted, and for some, its shape. The numbers are known to
/// the client's shader.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pattern {
    /// Main color, light patches and dark dots.
    #[default]
    Plain = 0,
    /// Two greens on top that hang over the soil, which has the third color.
    Grass = 1,
    /// Main color, light patches and dark stones.
    Dirt = 2,
    /// Main color, light and dark patches, and cracks.
    Rock = 3,
    /// Two colors of bark, and the wood at the ends.
    Log = 4,
    /// One soft mass with the leaves next to it: the middle, the top and the bottom. It can
    /// stick out of the block by up to half a block.
    Leaves = 5,
    /// A small plant: two colors of leaves, and the heads.
    Plant = 6,
    /// Two colors of boards. The third color is not used.
    Planks = 7,
    /// Two colors of bricks, and a third for a few of them.
    Brick = 8,
    /// A frame with holes to see through: the glare and the frame. The third color is not
    /// used.
    Glass = 9,
    /// Rows of round tiles in two colors, and a third for a few of them.
    Tiles = 10,
    /// Stripes in two colors, and the stitches along the outer edges.
    Cloth = 11,
    /// A smooth metal plate with rivets: the plate, its sheen and rivets, and its dark parts.
    Plates = 12,
    /// A frame around panes that shine: the frame, the light, and the light at the edges.
    Lamp = 13,
    /// Two colors of boards with a lid, and the lock on the side it faces.
    Chest = 14,
    /// Upright boards in two colors, with handle and hinges in the third. One above another
    /// makes one tall door.
    Door = 15,
    /// The rails and the rungs. The third color is not used.
    Ladder = 16,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lumps {
    /// On each side, from 1 to 8.
    pub count: u8,
    pub color: Color,
}

/// Something that only some places get.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sprinkle {
    /// From 0 to 1.
    pub chance: f32,
    /// From 1 to 3.
    pub colors: Vec<Color>,
}

/// Red, green and blue in sRGB, written as `"#rrggbb"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct Color(pub [u8; 3]);

impl TryFrom<String> for Color {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        let digits = (text.strip_prefix('#'))
            .filter(|digits| digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit()));
        let number = digits.and_then(|digits| u32::from_str_radix(digits, 16).ok());
        let [_, r, g, b] = number
            .ok_or_else(|| format!("color {text:?} is not like \"#rrggbb\""))?
            .to_be_bytes();
        Ok(Self([r, g, b]))
    }
}

/// The farthest that a block can shine.
pub const MAX_LIGHT: u8 = 15;

/// Most colors in one list.
pub const MAX_COLORS: usize = 3;

impl Pattern {
    /// Whether it is painted on a whole cube that hides what is behind it.
    pub fn is_cube(self) -> bool {
        !matches!(
            self,
            Self::Leaves | Self::Plant | Self::Glass | Self::Door | Self::Ladder
        )
    }
}

impl Look {
    /// What is wrong with the numbers, if anything. They can come from an untrusted server.
    fn problem(&self) -> Option<&'static str> {
        // Not a number is in no range.
        let is_part = |part: f32| (0.0..=1.0).contains(&part);
        let sprinkles = || self.flowers.iter().chain(&self.autumn);
        if self.colors.len() > MAX_COLORS {
            Some("it has more than 3 colors")
        } else if !(0.0..=0.4).contains(&self.rounding) {
            Some("rounding must be from 0 to 0.4")
        } else if (self.lumps.iter()).any(|lumps| !(1..=8).contains(&lumps.count)) {
            Some("the count of lumps must be from 1 to 8")
        } else if !is_part(self.tufts) || sprinkles().any(|s| !is_part(s.chance)) {
            Some("tufts and chances must be from 0 to 1")
        } else if sprinkles().any(|s| !(1..=MAX_COLORS).contains(&s.colors.len())) {
            Some("flowers and autumn need 1 to 3 colors")
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub output: RecipeOutput,
    pub inputs: ItemCounts,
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
        catalog.check_looks()?;
        catalog.check_digging()?;
        catalog.check_tools()?;
        catalog.check_lights()?;
        catalog.check_storages()?;
        catalog.check_doors_and_ladders()?;
        catalog.check_slopes()?;
        catalog.check_references()?;
        catalog.check_inputs_exist()?;
        catalog.check_inputs_are_raw()?;
        Ok(catalog)
    }

    fn check_looks(&self) -> Result<(), CatalogError> {
        for item in &self.items {
            let look = item.block.as_ref().and_then(|block| block.look.as_ref());
            if let Some(problem) = look.and_then(Look::problem) {
                return Err(CatalogError::Look {
                    item: item.id.clone(),
                    problem,
                });
            }
        }
        Ok(())
    }

    fn check_digging(&self) -> Result<(), CatalogError> {
        for item in &self.items {
            let Some(dig) = item.block.as_ref().and_then(|block| block.dig.as_ref()) else {
                continue;
            };
            // Not a number is in no range.
            let problem = if !(dig.seconds > 0.0 && dig.seconds <= 600.0) {
                "seconds must be above 0 and at most 600"
            } else if dig.gives.keys().any(|id| self.item(id).is_none()) {
                "it gives an unknown item"
            } else {
                continue;
            };
            return Err(CatalogError::Dig {
                item: item.id.clone(),
                problem,
            });
        }
        Ok(())
    }

    fn check_tools(&self) -> Result<(), CatalogError> {
        let is_wrong = |tool: &Tool| !(1.0..=100.0).contains(&tool.speed);
        match (self.items.iter()).find(|item| item.tool.as_ref().is_some_and(is_wrong)) {
            Some(item) => Err(CatalogError::Tool {
                item: item.id.clone(),
            }),
            None => Ok(()),
        }
    }

    fn check_lights(&self) -> Result<(), CatalogError> {
        let is_wrong = |light: u8| !(1..=MAX_LIGHT).contains(&light);
        match (self.items.iter()).find(|item| item.light.is_some_and(is_wrong)) {
            Some(item) => Err(CatalogError::Light {
                item: item.id.clone(),
            }),
            None => Ok(()),
        }
    }

    fn check_storages(&self) -> Result<(), CatalogError> {
        for item in &self.items {
            let Some(storage) = &item.storage else {
                continue;
            };
            let problem = if item.block.is_none() {
                "only a block can be a storage"
            } else if !(1..=1_000_000).contains(&storage.limit) {
                "limit must be from 1 to 1000000"
            } else {
                continue;
            };
            return Err(CatalogError::Storage {
                item: item.id.clone(),
                problem,
            });
        }
        Ok(())
    }

    fn check_doors_and_ladders(&self) -> Result<(), CatalogError> {
        for item in &self.items {
            let is_solid = item.block.as_ref().map(|block| block.solid);
            let problem = if item.door && is_solid != Some(true) {
                "a door must be a solid block"
            } else if item.ladder && is_solid != Some(false) {
                "a ladder must be a block that is not solid"
            } else if item.door && item.storage.is_some() {
                "a door cannot be a storage"
            } else {
                continue;
            };
            return Err(CatalogError::DoorOrLadder {
                item: item.id.clone(),
                problem,
            });
        }
        Ok(())
    }

    /// A slope is drawn as a cube with a part cut off, which must be solid to be walked on.
    fn check_slopes(&self) -> Result<(), CatalogError> {
        let is_wrong = |item: &&Item| {
            item.block.as_ref().is_some_and(|block| {
                let look = block.look.clone().unwrap_or_default();
                block.slopes.as_ref().is_some_and(|slopes| {
                    !block.solid
                        || !look.pattern.is_cube()
                        || !slopes.inside.pattern.is_cube()
                        || slopes.inside.problem().is_some()
                        || !(0.1..=1.0).contains(&slopes.thickness)
                })
            })
        };
        match self.items.iter().find(is_wrong) {
            Some(item) => Err(CatalogError::Slope {
                item: item.id.clone(),
            }),
            None => Ok(()),
        }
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

    /// Whether players can use the recipe: its output is not retired.
    pub(crate) fn is_craftable(&self, recipe: &Recipe) -> bool {
        self.item(&recipe.output.item)
            .is_some_and(|item| !item.retired)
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
    /// A number in the look of a block is out of range.
    Look {
        item: String,
        problem: &'static str,
    },
    /// The digging data of a block is wrong.
    Dig {
        item: String,
        problem: &'static str,
    },
    /// The speed of a tool is out of range.
    Tool {
        item: String,
    },
    /// It shines too far, or not at all.
    Light {
        item: String,
    },
    /// An item cannot be a storage, or not with this limit.
    Storage {
        item: String,
        problem: &'static str,
    },
    /// An item cannot be a door or a ladder.
    DoorOrLadder {
        item: String,
        problem: &'static str,
    },
    /// A block cannot form slopes.
    Slope {
        item: String,
    },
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
            Self::Look { item, problem } => write!(f, "invalid look of \"{item}\": {problem}"),
            Self::Dig { item, problem } => {
                write!(f, "invalid digging data of \"{item}\": {problem}")
            }
            Self::Tool { item } => {
                write!(f, "invalid tool \"{item}\": speed must be from 1 to 100")
            }
            Self::Light { item } => {
                write!(
                    f,
                    "invalid light of \"{item}\": it must be from 1 to {MAX_LIGHT}"
                )
            }
            Self::Storage { item, problem } => {
                write!(f, "invalid storage \"{item}\": {problem}")
            }
            Self::DoorOrLadder { item, problem } => {
                write!(f, "invalid door or ladder \"{item}\": {problem}")
            }
            Self::Slope { item } => {
                write!(
                    f,
                    "\"{item}\" cannot form slopes: it must be solid, look like a cube on both sides, and \
                     have a thickness from 0.1 to 1"
                )
            }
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

/// The number for air, which is not an item. Also the only block value for it.
pub const AIR: u16 = 0;

/// One world's permanent mapping between item IDs and the compact numbers in block values.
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
        let number = u16::try_from(self.ids.len() + 1).ok();
        let number = number.filter(|number| *number <= MAX_ITEM_NUMBER);
        let number = number.ok_or(ItemNumbersError::Full)?;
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
