//! What a player carries, and crafting from it.

use std::collections::BTreeMap;
use std::fmt;

use crate::catalog::{Catalog, Dig, ItemCounts, Recipe};

/// Counts of items, with a limit on all of them together. Every change happens completely or
/// not at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inventory {
    /// By item ID, without zeros.
    counts: BTreeMap<String, u32>,
    /// Never above the limit.
    total: u32,
    limit: u32,
}

impl Inventory {
    /// An empty inventory that can hold `limit` items.
    pub fn new(limit: u32) -> Self {
        Self {
            counts: BTreeMap::new(),
            total: 0,
            limit,
        }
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

    /// Takes the inputs of a recipe and adds its output. The inputs make room for it.
    pub fn craft(&mut self, catalog: &Catalog, recipe: &Recipe) -> Result<(), InventoryError> {
        if !catalog.is_craftable(recipe) {
            return Err(InventoryError::NotCraftable);
        }
        let output = ItemCounts::from([(recipe.output.item.clone(), recipe.output.count)]);
        self.exchange(&recipe.inputs, &output)
    }

    /// How long digging takes with the fastest tool in here, or by hand without one.
    pub fn dig_seconds(&self, catalog: &Catalog, dig: &Dig) -> f64 {
        let speed = (self.counts.keys())
            .filter_map(|id| catalog.item(id)?.tool.as_ref())
            .fold(1.0, |fastest: f64, tool| fastest.max(tool.speed));
        dig.seconds / speed
    }

    fn exchange(&mut self, take: &ItemCounts, add: &ItemCounts) -> Result<(), InventoryError> {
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
