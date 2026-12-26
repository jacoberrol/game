//! The items and recipes that exist in the game, read from the text of the files in `data/items/`.

mod colors;
mod layers;
mod source;

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::num::NonZeroU32;
use std::sync::LazyLock;

use serde::Deserialize;
use toml::Spanned;
use toml::de::{DeTable, DeValue, Deserializer};

use crate::block::MAX_ITEM_NUMBER;
pub use colors::Colors;
pub use layers::{Layer, LayerKind, Layers, MAX_LAYERS};
pub use source::{ItemSource, whole_items};

/// The name and the text of each file in `data/items/`, built in.
const FILES: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/items.rs"));
const COLORS: &str = include_str!("../../../data/colors.toml");
const PUBLISHED_IDS: &str = include_str!("../../../data/published_ids.txt");

/// The [`built_in_items`], which must have no mistakes.
pub static ITEMS: LazyLock<Vec<(String, String)>> =
    LazyLock::new(|| built_in_items().unwrap_or_else(|error| panic!("{error}")));

/// The [whole items](whole_items) in `data/items/`, in the order of `data/published_ids.txt`.
pub fn built_in_items() -> Result<Vec<(String, String)>, CatalogError> {
    whole_items(FILES, COLORS, PUBLISHED_IDS)
}

/// One kind of thing in the game. An item with a `block` behavior can exist in the world.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    /// Permanent text ID, which is the name of its file or of its part of a family.
    #[serde(skip)]
    pub id: String,
    /// Name shown to players.
    pub name: String,
    /// The folder of its file. Only a heading in the menus.
    #[serde(skip)]
    pub category: String,
    /// Gathered from the world, not crafted.
    #[serde(default)]
    pub raw: bool,
    /// Can no longer be crafted. Existing ones still work.
    #[serde(default)]
    pub retired: bool,
    pub block: Option<Block>,
    /// How many blocks far it shines when it is placed, from 1 to [`MAX_LIGHT`].
    // Wide enough for any number that somebody could write, so that the check says what is allowed.
    pub light: Option<i64>,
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
    #[serde(default)]
    recipe: Vec<ItemRecipe>,
}

/// A way to make the item that it is written for.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct ItemRecipe {
    /// How many it makes.
    count: NonZeroU32,
    inputs: ItemCounts,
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
    /// Without it and without layers, it is plain.
    pub pattern: Option<Pattern>,
    /// Up to 3. [`Pattern`] or the layers say what they are for. The client works out missing ones.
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
    /// What is painted on the first color, instead of a pattern.
    pub layers: Option<Layers>,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            pattern: None,
            colors: Vec::new(),
            rounding: 0.06,
            lumps: None,
            tufts: 0.0,
            flowers: None,
            autumn: None,
            layers: None,
        }
    }
}

/// How the sides of a block are painted, and for some, its shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pattern {
    /// Main color, light patches and dark dots.
    Plain,
    /// Two greens on top that hang over the soil, which has the third color.
    Grass,
    /// Two colors of bark, and the wood at the ends.
    Log,
    /// One soft mass with the leaves next to it: the middle, the top and the bottom. It can
    /// stick out of the block by up to half a block.
    Leaves,
    /// A small plant: two colors of leaves, and the heads.
    Plant,
    /// Two colors of bricks, and a third for a few of them.
    Brick,
    /// A frame with holes to see through: the glare and the frame. The third color is not
    /// used.
    Glass,
    /// Rows of round tiles in two colors, and a third for a few of them.
    Tiles,
    /// Stripes in two colors, and the stitches along the outer edges.
    Cloth,
    /// A smooth metal plate with rivets: the plate, its sheen and rivets, and its dark parts.
    Plates,
    /// A frame around panes that shine: the frame, the light, and the light at the edges.
    Lamp,
    /// Two colors of boards with a lid, and the lock on the side it faces.
    Chest,
    /// Upright boards in two colors, with handle and hinges in the third. One above another
    /// makes one tall door.
    Door,
    /// The rails and the rungs. The third color is not used.
    Ladder,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lumps {
    /// On each side, from 1 to 8.
    pub count: i64,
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
            .ok_or_else(|| format!("{text:?} {NOT_A_COLOR}. A color is like \"#a5aeb0\""))?
            .to_be_bytes();
        Ok(Self([r, g, b]))
    }
}

/// The farthest that a block can shine.
pub const MAX_LIGHT: u8 = 15;

/// Most colors in one list.
pub const MAX_COLORS: usize = 3;

impl Look {
    /// Whether it is painted on a whole cube that hides what is behind it.
    pub fn is_cube(&self) -> bool {
        use Pattern::{Door, Glass, Ladder, Leaves, Plant};
        !matches!(self.pattern, Some(Leaves | Plant | Glass | Door | Ladder))
    }

    /// The first wrong part and what is wrong with it. Looks can come from an untrusted server.
    fn problem(&self) -> Option<(&'static str, &'static str)> {
        // Not a number is in no range.
        let is_part = |part: f32| (0.0..=1.0).contains(&part);
        if self.pattern.is_some() && self.layers.is_some() {
            return Some((
                "pattern",
                "a block has a pattern or layers, but not both. Take one of them away",
            ));
        } else if self.colors.len() > MAX_COLORS {
            return Some(("colors", "there can be at most 3 colors"));
        } else if !(0.0..=0.4).contains(&self.rounding) {
            return Some(("rounding", "rounding must be from 0 to 0.4"));
        } else if (self.lumps.iter()).any(|lumps| !(1..=8).contains(&lumps.count)) {
            return Some(("lumps.count", "the count of lumps must be from 1 to 8"));
        } else if !is_part(self.tufts) {
            return Some(("tufts", "tufts must be from 0 to 1"));
        }
        for (name, sprinkle) in [("flowers", &self.flowers), ("autumn", &self.autumn)] {
            let Some(Sprinkle { chance, colors }) = sprinkle else {
                continue;
            };
            if !is_part(*chance) {
                return Some((name, "chance must be from 0 to 1"));
            } else if !(1..=MAX_COLORS).contains(&colors.len()) {
                return Some((name, "there must be 1 to 3 colors"));
            }
        }
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recipe {
    pub output: RecipeOutput,
    pub inputs: ItemCounts,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecipeOutput {
    pub item: String,
    pub count: NonZeroU32,
}

/// A validated set of items and recipes.
#[derive(Debug, Clone)]
pub struct Catalog {
    items: Vec<Item>,
    recipes: Vec<Recipe>,
    index: HashMap<String, usize>,
}

impl Catalog {
    /// Reads and checks the ID and the text of each item, as [`whole_items`] writes them.
    pub fn parse(items: &[(impl AsRef<str>, impl AsRef<str>)]) -> Result<Self, CatalogError> {
        let sources: Result<Vec<_>, _> = (items.iter())
            .map(|(id, text)| ItemSource::from_whole(id.as_ref(), text.as_ref()))
            .collect();
        Self::from_sources(&sources?)
    }

    /// Checks the items and puts them together.
    pub fn from_sources(sources: &[ItemSource]) -> Result<Self, CatalogError> {
        let mut catalog = Self {
            items: Vec::new(),
            recipes: Vec::new(),
            index: HashMap::new(),
        };
        for source in sources {
            if let Some(mistake) = &source.mistake {
                return Err(mistake.clone());
            }
            let ItemSource { id, file, text, .. } = source;
            let mut item = Item::deserialize(Deserializer::from(source.table.clone()))
                .map_err(|error| CatalogError::explained(id, file, text, &error))?;
            item.id.clone_from(id);
            item.category.clone_from(&source.category);
            for ItemRecipe { count, inputs } in &item.recipe {
                let (item, count) = (id.to_owned(), *count);
                catalog.recipes.push(Recipe {
                    output: RecipeOutput { item, count },
                    inputs: inputs.clone(),
                });
            }
            let position = catalog.items.len();
            if let Some(other) = catalog.index.insert(id.to_owned(), position) {
                let other = sources[other].file;
                let problem = format!("there is already an item called \"{id}\" in {other}.toml");
                return Err(CatalogError::new(id, file, text, source.start(), problem));
            }
            catalog.items.push(item);
        }
        for (item, source) in catalog.items.iter().zip(sources) {
            if let Some((path, problem)) = catalog.problem(item) {
                let ItemSource { id, file, text, .. } = source;
                let start = start_of(&source.table, &path);
                return Err(CatalogError::new(id, file, text, start, problem));
            }
        }
        Ok(catalog)
    }

    /// The first wrong field of an item, as a path in its file, and what is wrong with it.
    fn problem(&self, item: &Item) -> Option<(String, String)> {
        let block = item.block.as_ref();
        let is_solid = block.map(|block| block.solid);
        let look = block.and_then(|block| block.look.as_ref());
        let dig = block.and_then(|block| block.dig.as_ref());
        let slopes = block.and_then(|block| block.slopes.as_ref());
        let inside = slopes.map(|slopes| &slopes.inside);
        for (path, look) in [("block.look", look), ("block.slopes.inside", inside)] {
            if let Some((part, problem)) = look.and_then(Look::problem) {
                return Some((format!("{path}.{part}"), problem.to_owned()));
            }
            let layers = look.and_then(|look| look.layers.as_ref());
            if let Some((part, problem)) = layers.and_then(Layers::problem) {
                return Some((format!("{path}.layers.{part}"), problem));
            }
        }
        let unknown = |id: &String| {
            let help = "Items are called like their files in data/items, or like slate_block in \
                        [item.slate_block]";
            let is_unknown = self.item(id).is_none();
            is_unknown.then(|| format!("there is no item called \"{id}\". {help}"))
        };
        for id in dig.iter().flat_map(|dig| dig.gives.keys()) {
            if let Some(problem) = unknown(id) {
                return Some((format!("block.dig.gives.{id}"), problem));
            }
        }
        for (number, recipe) in item.recipe.iter().enumerate() {
            let path = format!("recipe.{number}.inputs");
            // It would make items from nothing.
            if recipe.inputs.is_empty() {
                let problem = "a recipe must use something, such as inputs = { wood = 1 }";
                return Some((path, problem.to_owned()));
            }
            for id in recipe.inputs.keys() {
                if let Some(problem) = unknown(id).or_else(|| self.not_raw(id)) {
                    return Some((format!("{path}.{id}"), problem));
                }
            }
        }
        // Not a number is in no range.
        let has_wrong_time = |dig: &Dig| !(dig.seconds > 0.0 && dig.seconds <= 600.0);
        let (path, problem) = if dig.is_some_and(has_wrong_time) {
            let problem = "seconds must be more than 0 and at most 600";
            ("block.dig.seconds", problem)
        } else if (item.tool.iter()).any(|tool| !(1.0..=100.0).contains(&tool.speed)) {
            ("tool.speed", "speed must be from 1 to 100")
        } else if (item.light.iter()).any(|light| !(1..=MAX_LIGHT.into()).contains(light)) {
            ("light", "light must be from 1 to 15")
        } else if item.raw && block.is_some() {
            (
                "block",
                "a raw item is only gathered and carried, so it cannot be a block",
            )
        } else if item.raw && !item.recipe.is_empty() {
            (
                "recipe",
                "a raw item is gathered from the world, so it cannot have a recipe",
            )
        } else if item.storage.is_some() && block.is_none() {
            ("storage", "only a block can be a storage")
        } else if (item.storage.iter()).any(|storage| !(1..=1_000_000).contains(&storage.limit)) {
            ("storage.limit", "limit must be from 1 to 1000000")
        } else if item.door && is_solid != Some(true) {
            ("door", "a door must have block.solid = true")
        } else if item.ladder && is_solid != Some(false) {
            ("ladder", "a ladder must have block.solid = false")
        } else if item.door && item.storage.is_some() {
            ("door", "a door cannot also be a storage")
        // A slope is drawn as a cube with a part cut off, which must be solid to be walked on.
        } else if slopes.is_some() && is_solid != Some(true) {
            ("block.slopes", "slopes must have block.solid = true")
        } else if slopes.is_some() && look.is_some_and(|look| !look.is_cube()) {
            ("block.slopes", NO_CUBE)
        } else if inside.is_some_and(|inside| !inside.is_cube()) {
            ("block.slopes.inside.pattern", NO_CUBE)
        } else if slopes.is_some_and(|slopes| !(0.1..=1.0).contains(&slopes.thickness)) {
            ("block.slopes.thickness", "thickness must be from 0.1 to 1")
        } else {
            return None;
        };
        Some((path.to_owned(), problem.to_owned()))
    }

    /// Why recipes cannot use the item, if so. A design rule, not a technical limit. Nothing else
    /// relies on it.
    fn not_raw(&self, id: &str) -> Option<String> {
        if self.item(id).is_some_and(|item| item.raw) {
            return None;
        }
        let raw = self.items.iter().filter(|item| item.raw);
        let raw: Vec<_> = raw.map(|item| item.id.as_str()).collect();
        let raw = raw.join(", ");
        Some(format!("a recipe cannot use \"{id}\". It can use: {raw}"))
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

const NOT_A_COLOR: &str = "is not a color";
const NO_CUBE: &str =
    "slopes cannot have one of these patterns: leaves, plant, glass, door, ladder";

/// A mistake in the file of an item, explained for people who do not program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogError {
    /// The ID of the item, or the name of the file if it is about the whole file.
    pub item: String,
    /// The name of the file, such as `building/glass`.
    pub file: String,
    /// The number of the line, from 1, and what is in it. Not if something is missing that could be
    /// in any line.
    pub line: Option<(usize, String)>,
    /// What is wrong, and what is allowed.
    pub problem: String,
}

impl CatalogError {
    /// `start` is where the mistake starts in the text, if it is in one place.
    fn new(item: &str, file: &str, text: &str, start: Option<usize>, problem: String) -> Self {
        let line = start.map(|start| {
            // Something that is missing at the end belongs to the last line with text.
            let before = text.get(..start.min(text.trim_end().len()));
            let number = before.unwrap_or_default().matches('\n').count();
            let line = text.lines().nth(number).unwrap_or_default();
            (number + 1, line.trim().to_owned())
        });
        Self {
            item: item.to_owned(),
            file: file.to_owned(),
            line,
            problem,
        }
    }

    /// Explains why the text could not be read.
    fn explained(item: &str, file: &str, text: &str, error: &toml::de::Error) -> Self {
        // What is missing in the whole file has an empty place.
        let is_missing = error.message().starts_with("missing field");
        let span = error.span().filter(|span| !is_missing || !span.is_empty());
        let start = span.map(|span| span.start);
        let (start, problem) =
            unreadable(error, text).unwrap_or_else(|| (start, explain(error, text, item)));
        Self::new(item, file, text, start, problem)
    }
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let Self {
            item,
            file,
            line,
            problem,
        } = self;
        write!(f, "{file}.toml")?;
        if let Some((number, _)) = line {
            write!(f, ", line {number}")?;
        }
        // Only in a family is it not the name of the file.
        if file.rsplit('/').next() != Some(item) {
            write!(f, " ({item})")?;
        }
        write!(f, ": {problem}")?;
        match line {
            Some((_, line)) => write!(f, "\n    {line}"),
            None => Ok(()),
        }
    }
}

impl std::error::Error for CatalogError {}

/// Where the last part of a path such as `block.look.colors` starts that is in the item.
fn start_of(item: &Spanned<DeTable>, path: &str) -> Option<usize> {
    let mut value = &DeValue::Table(item.get_ref().clone());
    let mut start = None;
    for part in path.split('.') {
        let next = match value {
            DeValue::Table(table) => (table.get_key_value(part))
                .map(|(name, value)| (name.span().start, value.get_ref())),
            DeValue::Array(list) => (part.parse().ok())
                .and_then(|number: usize| list.get(number))
                .map(|value| (value.span().start, value.get_ref())),
            _ => None,
        };
        let Some(next) = next else { break };
        (start, value) = (Some(next.0), next.1);
    }
    start
}

/// Where the list or group starts that is still open at the end of the text, and its bracket.
fn open_bracket(text: &str) -> Option<(usize, char)> {
    let mut open = Vec::new();
    let mut quote = None;
    let mut is_line_start = true;
    let mut chars = text.char_indices();
    while let Some((start, char)) = chars.next() {
        match char {
            '\n' => (quote, is_line_start) = (None, true),
            '\\' if quote == Some('"') => _ = chars.next(),
            _ if quote.is_some() => quote = quote.filter(|quote| *quote != char),
            '"' | '\'' => quote = Some(char),
            // Comments, and lines like `[block.look]`.
            '#' | '[' if char == '#' || is_line_start && open.is_empty() => {
                is_line_start = chars.any(|(_, char)| char == '\n');
            }
            '[' | '{' => open.push((start, char)),
            ']' | '}' => _ = open.pop(),
            _ => is_line_start &= char.is_whitespace(),
        }
    }
    open.pop()
}

/// Where the mistake is and how to write it, if the text does not follow the rules of TOML.
fn unreadable(error: &toml::de::Error, text: &str) -> Option<(Option<usize>, String)> {
    let is_toml = |text: &str| DeTable::parse(text).is_ok();
    let message = error.message();
    if is_toml(text) || message.starts_with("duplicate key") {
        return None;
    }
    let start = error.span().unwrap_or_default().start;
    let before = text.get(..start).unwrap_or_default();
    let line_start = before.rfind('\n').map_or(0, |end| end + 1);
    let line = text[line_start..].lines().next().unwrap_or_default();
    let value = before[line_start..].rfind('=');
    let value = value.map_or("", |equals| line[equals + 1..].trim_start());
    let end = value.char_indices().find(|&(at, char)| match char {
        // `0,04` is one wrong number, but `4,coal` is a number and what comes next.
        ',' => !value[at + 1..].starts_with(|next: char| next.is_ascii_digit()),
        _ => " }]".contains(char),
    });
    let value = end.map_or(value, |(end, _)| &value[..end]);
    let is_number = value.starts_with(|char: char| char.is_ascii_digit() || "+-.".contains(char));

    let (start, problem) = if text.starts_with("{\\rtf") {
        let problem = "this file is not plain text. Save it as plain text";
        (start, problem.to_owned())
    } else if message.starts_with("invalid basic string") {
        let problem = "a quote \" is missing at the end of the text";
        (start, problem.to_owned())
    } else if is_number && !is_toml(&format!("a = {value}")) {
        let problem = "is not a number. Write numbers like 4 or 0.5, with a point and nothing else";
        (start, format!("{value} {problem}"))
    } else if let Some((start, bracket)) = open_bracket(before) {
        let problem = if bracket == '[' {
            "this list needs a ] at the end, a , between its parts, and quotes around each color, \
             such as [\"#a5aeb0\", \"#bac1bf\"]"
        } else {
            "this group needs a } at the end, a , between its parts, and in each part a name \
             without spaces, = and a value, such as { wood = 4, stone = 2 }"
        };
        (start, problem.to_owned())
    } else if line.trim_start().starts_with('[') {
        let problem =
            "write it like [block.look], [item.slate_block] or [[recipe]], with as many ] as [";
        (start, problem.to_owned())
    } else {
        let problem = "a line must look like name = \"Stone\" or light = 4 or raw = true, with \
                       straight quotes around text";
        (start, format!("{problem} ({message})"))
    };
    Some((Some(start), problem))
}

/// The layers for a name that was a pattern once, as they are written in a file.
fn old_pattern(name: &str) -> Option<&'static str> {
    Some(match name.trim_matches(['"', '\'']) {
        "rock" => {
            "layers.light = { kind = \"patches\", color = 2 }\n    \
             layers.dark = { kind = \"patches\", color = 3, strength = 0.5, amount = 0.25 }\n    \
             layers.cracks = { kind = \"cracks\" }"
        }
        "dirt" => {
            "layers.light = { kind = \"patches\", color = 2 }\n    \
             layers.stones = { kind = \"stones\", color = 3, strength = 0.6 }"
        }
        "planks" => "layers.boards = { kind = \"boards\", color = 2 }",
        _ => return None,
    })
}

/// Says in plain words why the text could not be read. Words that are not known here stay as they
/// are.
fn explain(error: &toml::de::Error, text: &str, item: &str) -> String {
    let message = error.message();
    let span = error.span().unwrap_or_default();
    let found = text.get(span.clone()).unwrap_or_default();
    let found = found.lines().next().unwrap_or_default();
    // The names in it are between backticks.
    let (what, expected) = message.split_once(", expected ").unwrap_or((message, ""));
    let names = || {
        let names = expected.trim_start_matches("one of ");
        names.replace('`', "").replace(" or ", ", ")
    };
    let what = what.split(['`', ':']).next().unwrap_or_default().trim();
    // Such as `[item.slate_block.recipe]`, also with spaces and quotes.
    let is_recipe = found.starts_with('[')
        && found
            .trim_end_matches([']', ' ', '\t', '"', '\''])
            .ends_with("recipe");
    let header = format!("between two brackets: [{found}]");
    let needed = match expected {
        "a string" => "text in quotes, such as \"Stone\"",
        "a boolean" => "true or false, without quotes",
        "i64" => "a whole number, such as 4",
        // Only the limit of a storage.
        "u32" => "a whole number from 1 to 1000000",
        "a nonzero u32" => "a whole number from 1 to 4294967295",
        // Only the color of a layer.
        "u8" => "1, 2 or 3, which is one of the colors of the block",
        "struct Layer" => {
            "a group such as { kind = \"cracks\" }. Only a layer of the family can be false, which \
             leaves it out"
        }
        "layers" => "a group of layers, such as layers.cracks = { kind = \"cracks\" }",
        "f32" | "f64" => "a number, such as 0.5",
        "a sequence" if is_recipe => &header,
        "a sequence" => "a list, such as [\"#a5aeb0\", \"#bac1bf\"]",
        _ => "a group in { }, such as { wood = 4 }",
    };
    match what {
        "unknown field" => {
            // It is about the whole item if it is known there.
            let above = toml::from_str::<Item>(&format!("{found} = 0"));
            let is_known = above.is_err_and(|error| !error.message().starts_with("unknown field"));
            let hint = if is_known {
                ". Lines about the whole item must be above lines like [block.look]"
            } else {
                ""
            };
            format!(
                "\"{found}\" is not known here. Known are: {}{hint}",
                names()
            )
        }
        "unknown variant" => {
            let is_pattern = expected.contains("`plain`");
            match old_pattern(found).filter(|_| is_pattern) {
                // The line itself comes behind it.
                Some(layers) => {
                    format!("{found} is made from layers now. Write\n    {layers}\ninstead of")
                }
                None => format!("{found} is not known. Choose one of: {}", names()),
            }
        }
        "missing field" => {
            let name = message.split('`').nth(1).unwrap_or_default();
            // `solid` is missing in `[block]`, but it is `block.solid` above `[block.look]`.
            let is_name = found != item && found.starts_with(char::is_alphabetic);
            let name = if is_name {
                &format!("{found}.{name}")
            } else {
                name
            };
            format!("\"{name}\" is missing. Write {name} = and then a value")
        }
        "invalid type" | "invalid value" => format!("{found} must be {needed}"),
        "wanted string or table" => format!("{found} must be text in quotes"),
        "duplicate key" => format!("\"{found}\" is there twice. Keep only one of them"),
        _ if message.contains(NOT_A_COLOR) => message.to_owned(),
        _ => format!("this cannot be read: {message}"),
    }
}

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
