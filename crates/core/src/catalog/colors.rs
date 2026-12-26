//! The names of colors in `data/colors.toml`. Only the files of items use them: they are replaced
//! as those are read.

use std::collections::BTreeMap;

use toml::Spanned;
use toml::de::{DeTable, DeValue};

use super::{CatalogError, Color, NOT_A_COLOR};

/// Each name and its color, written as `"#rrggbb"`.
#[derive(Debug)]
pub struct Colors(BTreeMap<String, String>);

impl Colors {
    /// Reads the text of `data/colors.toml`.
    pub fn parse(text: &str) -> Result<Self, CatalogError> {
        const FILE: &str = "colors";
        let table = DeTable::parse(text).map_err(|error| {
            let mut error = CatalogError::explained(FILE, FILE, text, &error);
            // The rest of the advice is for items.
            let fits = ["not plain text", "a quote \" is missing", "is there twice"];
            if !fits.iter().any(|part| error.problem.contains(part)) {
                error.problem = "a line must look like moss_light = \"#9dba6a\"".to_owned();
            }
            error
        })?;
        let mut colors = BTreeMap::new();
        for (name, value) in table.into_inner() {
            let start = Some(name.span().start);
            let name = name.into_inner().into_owned();
            let is_allowed = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
            if name.is_empty() || !name.chars().all(is_allowed) {
                let problem = format!(
                    "\"{name}\" cannot be the name of a color. A name has only small letters, \
                     digits and _, such as moss_light"
                );
                return Err(CatalogError::new(FILE, FILE, text, start, problem));
            }
            let color = value.get_ref().as_str().unwrap_or_default();
            if Color::try_from(color.to_owned()).is_err() {
                let problem = format!("write a color in quotes, like {name} = \"#a5aeb0\"");
                let start = Some(value.span().start);
                return Err(CatalogError::new(FILE, FILE, text, start, problem));
            }
            colors.insert(name, color.to_owned());
        }
        Ok(Self(colors))
    }

    /// Replaces the names in each `color` and `colors` of an item. If one is unknown, returns where
    /// it is and what is wrong.
    pub(super) fn replace_names(&self, item: &mut DeTable) -> Result<(), (usize, String)> {
        for (key, value) in item.iter_mut() {
            match value.get_mut() {
                // Their colors are the numbers of those of the block.
                DeValue::Table(_) if key.get_ref() == "layers" => {}
                DeValue::Table(table) => self.replace_names(table)?,
                DeValue::Array(list) if key.get_ref() == "colors" => {
                    list.iter_mut().try_for_each(|color| self.replace(color))?;
                }
                _ if key.get_ref() == "color" => self.replace(value)?,
                _ => {}
            }
        }
        Ok(())
    }

    fn replace(&self, color: &mut Spanned<DeValue>) -> Result<(), (usize, String)> {
        let start = color.span().start;
        if let DeValue::String(name) = color.get_mut()
            && !name.starts_with('#')
        {
            let color = self.0.get(name.as_ref());
            let color = color.ok_or_else(|| (start, self.unknown(name)))?;
            *name = color.clone().into();
        }
        Ok(())
    }

    fn unknown(&self, name: &str) -> String {
        let mut names: Vec<_> = self.0.keys().map(String::as_str).collect();
        names.sort_by_cached_key(|known| distance(name, known));
        names.truncate(3);
        let similar = if names.is_empty() {
            String::new()
        } else {
            format!(" The most similar are: {}.", names.join(", "))
        };
        format!(
            "\"{name}\" {NOT_A_COLOR} in data/colors.toml.{similar} A color without a name is like \
             \"#a5aeb0\""
        )
    }
}

/// How many letters must be added, taken away or changed to make one text from the other.
fn distance(from: &str, to: &str) -> usize {
    let mut row: Vec<_> = (0..=to.chars().count()).collect();
    for (line, a) in from.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = line + 1;
        for (column, b) in to.chars().enumerate() {
            let changed = diagonal + usize::from(a != b);
            diagonal = row[column + 1];
            row[column + 1] = changed.min(diagonal + 1).min(row[column] + 1);
        }
    }
    row[to.chars().count()]
}
