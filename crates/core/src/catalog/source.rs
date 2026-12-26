//! Splits the files in `data/items/` into items. A file is one item, or a family: what its items
//! share, and then each of them in `[item.<id>]`.

use std::mem;

use serde::Deserialize;
use toml::Spanned;
use toml::de::{DeTable, DeValue, Deserializer};

use super::{Catalog, CatalogError, Colors};

const SHARED_RECIPE: &str =
    "items cannot share a recipe. Write it below its item, like [[item.slate_block.recipe]]";

/// What the files say about one item, with what its family shares. It is not checked yet.
#[derive(Debug, Clone)]
pub struct ItemSource<'a> {
    pub id: String,
    /// The name of its file, such as `building/glass`.
    pub file: &'a str,
    /// The text of the whole file. The places in `table` are in this text.
    pub(super) text: &'a str,
    pub(super) category: String,
    pub(super) table: Spanned<DeTable<'a>>,
    /// A color with an unknown name.
    pub(super) mistake: Option<CatalogError>,
}

/// The ID and the text of each item in the files, in the order of the list of IDs, and then those
/// that are not in it. `colors` is the text of `data/colors.toml`. Each text has everything about one
/// item, so nobody else needs to know about folders, families, names of colors and what a file can
/// leave out.
pub fn whole_items(
    files: &[(impl AsRef<str>, impl AsRef<str>)],
    colors: &str,
    list: &str,
) -> Result<Vec<(String, String)>, CatalogError> {
    let colors = Colors::parse(colors)?;
    let mut sources = Vec::new();
    for (file, text) in files {
        sources.extend(ItemSource::read(file.as_ref(), text.as_ref(), &colors)?);
    }
    sources.sort_by_cached_key(|source| {
        let place = list.lines().position(|line| line == source.id);
        (place.unwrap_or(usize::MAX), source.id.clone())
    });
    Catalog::from_sources(&sources)?;
    let items = sources.into_iter();
    Ok(items.map(|item| (item.id.clone(), item.whole())).collect())
}

impl<'a> ItemSource<'a> {
    /// All items in the file with this name, such as `building/glass`, and this text.
    pub fn read(file: &'a str, text: &'a str, colors: &Colors) -> Result<Vec<Self>, CatalogError> {
        let (category, name) = file.split_once('/').unwrap_or_default();
        let mistake = |start, problem| Err(CatalogError::new(name, file, text, start, problem));
        let mut shared = DeTable::parse(text)
            .map_err(|error| CatalogError::explained(name, file, text, &error))?;
        let mut tables = Vec::new();
        if let Some((key, family)) = shared.get_mut().remove_entry("item") {
            let start = key.span().start;
            // A list is `[[item.slate_block]]`, which gets its own message.
            let is_item = |item: &Spanned<DeValue>| {
                let item = item.get_ref();
                item.is_table() || item.is_array()
            };
            let family = match family.into_inner() {
                DeValue::Table(family) if !family.is_empty() && family.values().all(is_item) => {
                    family
                }
                _ => {
                    let problem =
                        "write each item of a family with its ID, like [item.slate_block]";
                    return mistake(Some(start), problem.to_owned());
                }
            };
            let first = family.keys().map(|id| id.span().start).min();
            if let Some(place) = first.and_then(|first| after(shared.get_ref(), first)) {
                // The item that it is written below.
                let above = family.keys().filter(|id| id.span().start < place);
                let id = above.max_by_key(|id| id.span().start);
                let id = id.map_or("", |id| id.get_ref());
                let problem = format!(
                    "this is for all items, so it must be above the first [item. If it is only for \
                     {id}, write it like [item.{id}.block.look] or [[item.{id}.recipe]]"
                );
                return mistake(Some(place), problem);
            }
            for (own, problem) in [
                ("recipe", SHARED_RECIPE),
                (
                    "name",
                    "items cannot share a name. Write one below each line like [item.slate_block]",
                ),
            ] {
                if let Some((key, _)) = shared.get_ref().get_key_value(own) {
                    return mistake(Some(key.span().start), problem.to_owned());
                }
            }
            for (id, item) in family {
                let (span, start) = (item.span(), id.span().start);
                let DeValue::Table(mut item) = item.into_inner() else {
                    let problem = match id.get_ref().as_ref() {
                        // The ID is missing.
                        "recipe" => SHARED_RECIPE.to_owned(),
                        id => format!("write this item like [item.{id}]"),
                    };
                    return mistake(Some(start), problem);
                };
                add_missing(&mut item, shared.get_ref());
                tables.push((id.into_inner().into_owned(), Spanned::new(span, item)));
            }
        } else {
            tables.push((name.to_owned(), shared));
        }
        let mut sources = Vec::new();
        for (id, mut table) in tables {
            if let Some((key, _)) = table.get_ref().get_key_value("category") {
                let problem = format!(
                    "take this line away. The category is the folder of the file, which is \
                     \"{category}\""
                );
                return mistake(Some(key.span().start), problem);
            }
            fill_in(table.get_mut(), &id);
            let named = colors.replace_names(table.get_mut());
            let mistake = named
                .err()
                .map(|(start, problem)| CatalogError::new(&id, file, text, Some(start), problem));
            sources.push(Self {
                id,
                file,
                text,
                category: category.to_owned(),
                table,
                mistake,
            });
        }
        Ok(sources)
    }

    /// Where the item starts, unless it is the whole file.
    pub(super) fn start(&self) -> Option<usize> {
        Some(self.table.span().start).filter(|start| *start > 0)
    }

    /// An item in the form of [`whole_items`].
    pub(super) fn from_whole(id: &'a str, text: &'a str) -> Result<Self, CatalogError> {
        let mut table =
            DeTable::parse(text).map_err(|error| CatalogError::explained(id, id, text, &error))?;
        let category = table.get_mut().remove("category");
        let category = category.as_ref().and_then(|name| name.get_ref().as_str());
        Ok(Self {
            id: id.to_owned(),
            file: id,
            text,
            category: category.unwrap_or_default().to_owned(),
            table,
            mistake: None,
        })
    }

    /// Everything about the item, as TOML with one line for each part. It must have no mistakes.
    fn whole(self) -> String {
        let mut table = toml::Table::deserialize(Deserializer::from(self.table))
            .expect("an item without mistakes is a table");
        table.insert("category".to_owned(), self.category.into());
        let lines = table
            .iter()
            .map(|(name, value)| format!("{name} = {value}\n"));
        lines.collect()
    }
}

/// Where something in the table starts that is after `place`.
fn after(table: &DeTable, place: usize) -> Option<usize> {
    table.iter().find_map(|(name, value)| {
        let start = name.span().start;
        let inside = || after(value.get_ref().as_table()?, place);
        (start > place).then_some(start).or_else(inside)
    })
}

/// Adds everything to an item that it does not say itself, also inside of its groups. What is shared
/// comes first, in its order, because layers are painted in the order of the file.
fn add_missing<'a>(item: &mut DeTable<'a>, shared: &DeTable<'a>) {
    let mut rest = mem::take(item);
    for (name, value) in shared {
        let Some((own_name, mut own)) = rest.remove_entry(name.get_ref().as_ref()) else {
            item.insert(name.clone(), value.clone());
            continue;
        };
        if let DeValue::Table(shared) = value.get_ref() {
            match own.get_mut() {
                // The item leaves out this layer.
                DeValue::Boolean(false) if shared.contains_key("kind") => continue,
                // What a block gives is one thing. Otherwise an item could only give more. A layer
                // with a kind is a new one, which may not have the same settings.
                DeValue::Table(own) if name.get_ref() != "gives" && !own.contains_key("kind") => {
                    add_missing(own, shared);
                }
                _ => {}
            }
        }
        item.insert(own_name, own);
    }
    item.extend(rest);
}

/// Adds what a file can leave out: a block is solid, and gives itself if it can be dug.
fn fill_in(item: &mut DeTable, id: &str) {
    // They are nowhere in the text.
    fn add<'a>(table: &mut DeTable<'a>, name: String, value: DeValue<'a>) {
        if !table.contains_key(&*name) {
            table.insert(Spanned::new(0..0, name.into()), Spanned::new(0..0, value));
        }
    }
    let Some(DeValue::Table(block)) = item.get_mut("block").map(Spanned::get_mut) else {
        return;
    };
    add(block, "solid".to_owned(), DeValue::Boolean(true));
    if let Some(DeValue::Table(dig)) = block.get_mut("dig").map(Spanned::get_mut) {
        let one = DeValue::parse("1").expect("1 is a number").into_inner();
        let mut gives = DeTable::new();
        add(&mut gives, id.to_owned(), one);
        add(dig, "gives".to_owned(), DeValue::Table(gives));
    }
}
