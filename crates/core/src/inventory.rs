//! What a player carries or a block stores, and crafting from it.

use std::collections::BTreeMap;
use std::fmt;
use std::num::NonZeroU32;

use crate::TICKS_PER_SECOND;
use crate::catalog::{Catalog, Dig, ItemCounts, Recipe};

/// Counts of items, with a limit on all of them together. Every change happens completely or
/// not at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inventory {
    /// By item ID, without zeros.
    counts: BTreeMap<String, u32>,
    /// Only above the limit if it was when loaded.
    total: u32,
    limit: u32,
    is_endless: bool,
}

impl Inventory {
    /// The count of each item in an [endless](Self::endless) inventory, and of all together.
    pub const ENDLESS: u32 = u32::MAX;

    /// Every item that is not retired, without limit. Nothing in it is ever used up, and what is
    /// added disappears.
    pub fn endless(catalog: &Catalog) -> Self {
        let items = catalog.items().iter().filter(|item| !item.retired);
        Self {
            counts: (items.map(|item| (item.id.clone(), Self::ENDLESS))).collect(),
            total: Self::ENDLESS,
            limit: Self::ENDLESS,
            is_endless: true,
        }
    }

    pub fn is_endless(&self) -> bool {
        self.is_endless
    }

    /// An empty inventory that can hold `limit` items.
    pub fn new(limit: u32) -> Self {
        Self {
            counts: BTreeMap::new(),
            total: 0,
            limit,
            is_endless: false,
        }
    }

    /// An inventory that already holds items, such as a saved one. It keeps all of them even if
    /// they are above the limit, and then has no room until there are fewer. `None` if there are
    /// more than a `u32` can count.
    pub fn with_items(limit: u32, items: impl IntoIterator<Item = (String, u32)>) -> Option<Self> {
        let mut inventory = Self::new(limit);
        for (item, count) in items.into_iter().filter(|&(_, count)| count > 0) {
            inventory.total = inventory.total.checked_add(count)?;
            *inventory.counts.entry(item).or_default() += count;
        }
        Some(inventory)
    }

    pub fn count(&self, item: &str) -> u32 {
        self.counts.get(item).copied().unwrap_or(0)
    }

    /// Every item that is there, by ID.
    pub fn counts(&self) -> impl Iterator<Item = (&str, u32)> {
        (self.counts.iter()).map(|(item, &count)| (item.as_str(), count))
    }

    /// How many items there are of all kinds together.
    pub fn total(&self) -> u32 {
        self.total
    }

    pub fn add(&mut self, items: &ItemCounts) -> Result<(), InventoryError> {
        self.exchange(&ItemCounts::new(), items)
    }

    pub fn take(&mut self, items: &ItemCounts) -> Result<(), InventoryError> {
        self.exchange(items, &ItemCounts::new())
    }

    /// The most items it can hold, unless it was loaded with more.
    pub fn limit(&self) -> u32 {
        self.limit
    }

    /// How many more items fit.
    pub fn room(&self) -> u32 {
        if self.is_endless {
            return Self::ENDLESS;
        }
        self.limit.saturating_sub(self.total)
    }

    /// The same items with another limit. All of them stay, even if they are above it.
    pub fn with_limit(self, limit: u32) -> Self {
        Self { limit, ..self }
    }

    /// Moves items of one kind to another inventory: all of them, or none after an error.
    pub fn move_to(
        &mut self,
        other: &mut Self,
        item: &str,
        count: NonZeroU32,
    ) -> Result<(), InventoryError> {
        let items = ItemCounts::from([(item.to_owned(), count)]);
        let mut left = self.clone();
        left.take(&items)?;
        other.add(&items)?;
        *self = left;
        Ok(())
    }

    /// Takes the inputs of a recipe this many times and adds as much of its output. The inputs
    /// make room for it.
    pub fn craft(
        &mut self,
        catalog: &Catalog,
        recipe: &Recipe,
        times: NonZeroU32,
    ) -> Result<(), InventoryError> {
        if !catalog.is_craftable(recipe) {
            return Err(InventoryError::NotCraftable);
        }
        let mut inputs = ItemCounts::new();
        for (item, count) in &recipe.inputs {
            // Nobody has more than a `u32` can count.
            let count = (count.checked_mul(times))
                .ok_or_else(|| InventoryError::Missing { item: item.clone() })?;
            inputs.insert(item.clone(), count);
        }
        let count = (recipe.output.count.checked_mul(times)).ok_or(InventoryError::Full)?;
        let output = ItemCounts::from([(recipe.output.item.clone(), count)]);
        self.exchange(&inputs, &output)
    }

    /// The most times that a recipe can be crafted at once, or `None` if it cannot. That is once
    /// in an endless inventory, where more makes no difference.
    pub fn most_crafts(&self, catalog: &Catalog, recipe: &Recipe) -> Option<NonZeroU32> {
        if !catalog.is_craftable(recipe) {
            return None;
        }
        if self.is_endless {
            return Some(NonZeroU32::MIN);
        }
        let inputs = || recipe.inputs.iter();
        let by_inputs = inputs().map(|(item, count)| self.count(item) / count.get());
        let by_inputs = i64::from(by_inputs.min()?);
        // How many more items there are after each time, and how many more there can be.
        let taken: i64 = inputs().map(|(_, count)| i64::from(count.get())).sum();
        let more = i64::from(recipe.output.count.get()) - taken;
        let room = i64::from(self.limit) - i64::from(self.total);
        let times = if more > 0 {
            by_inputs.min(room / more)
        } else if more * by_inputs <= room {
            by_inputs
        } else {
            0
        };
        NonZeroU32::new(times.max(0) as u32)
    }

    /// How long digging takes with the fastest tool in here, or by hand without one.
    pub fn dig_seconds(&self, catalog: &Catalog, dig: &Dig) -> f64 {
        let speed = (self.counts.keys())
            .filter_map(|id| catalog.item(id)?.tool.as_ref())
            .fold(1.0, |fastest: f64, tool| fastest.max(tool.speed));
        dig.seconds / speed
    }

    /// [`dig_seconds`](Self::dig_seconds) in simulation steps, which is how many inputs in a
    /// row have to dig the block.
    pub fn dig_steps(&self, catalog: &Catalog, dig: &Dig) -> u32 {
        let steps = self.dig_seconds(catalog, dig) * f64::from(TICKS_PER_SECOND);
        // Rounding errors must not add a step.
        ((steps - 1e-6).ceil() as u32).max(1)
    }

    fn exchange(&mut self, take: &ItemCounts, add: &ItemCounts) -> Result<(), InventoryError> {
        if self.is_endless {
            let missing = take.keys().find(|item| !self.counts.contains_key(*item));
            return missing.map_or(Ok(()), |item| {
                Err(InventoryError::Missing { item: item.clone() })
            });
        }
        // Changing a copy leaves everything as it was after an error.
        let mut new = self.clone();
        for (item, count) in take {
            let left = (self.count(item).checked_sub(count.get()))
                .ok_or_else(|| InventoryError::Missing { item: item.clone() })?;
            new.total -= count.get();
            if left == 0 {
                new.counts.remove(item);
            } else {
                new.counts.insert(item.clone(), left);
            }
        }
        for (item, count) in add {
            new.total = (new.total.checked_add(count.get()))
                .filter(|&total| total <= self.limit)
                .ok_or(InventoryError::Full)?;
            // No count is above the total, so this cannot overflow.
            *new.counts.entry(item.clone()).or_default() += count.get();
        }
        *self = new;
        Ok(())
    }
}

/// Why an inventory did not change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InventoryError {
    /// There is no room for everything.
    Full,
    /// There is not enough of this item.
    Missing { item: String },
    /// The output is retired or not in the catalog.
    NotCraftable,
}

impl fmt::Display for InventoryError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Full => write!(f, "there is no room for that many items"),
            Self::Missing { item } => write!(f, "there is not enough \"{item}\""),
            Self::NotCraftable => write!(f, "this cannot be crafted"),
        }
    }
}

impl std::error::Error for InventoryError {}
