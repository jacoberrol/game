//! The list of textures to make, read from `assets/manifest.toml`.

use std::collections::HashSet;

use serde::{Deserialize, Deserializer, de::Error};

use crate::picture::parse_color;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Texture {
    /// Matches `texture` in the item catalog, and names the finished file.
    pub name: String,
    pub prompt: String,
    /// Whether pixels may be fully see-through.
    #[serde(default)]
    pub transparent: bool,
    /// Colors of the raw image that become see-through.
    #[serde(default, deserialize_with = "colors")]
    pub clear: Vec<[u8; 3]>,
    /// Whether opposite edges must meet without a seam.
    #[serde(default = "yes")]
    pub tiles: bool,
}

fn yes() -> bool {
    true
}

fn colors<'de, D: Deserializer<'de>>(input: D) -> Result<Vec<[u8; 3]>, D::Error> {
    Vec::<String>::deserialize(input)?
        .iter()
        .map(|text| parse_color(text).map_err(D::Error::custom))
        .collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestFile {
    texture: Vec<Texture>,
}

pub fn parse(text: &str) -> Result<Vec<Texture>, String> {
    let ManifestFile { texture: textures } =
        toml::from_str(text).map_err(|error| error.to_string())?;
    let mut names = HashSet::new();
    for texture in &textures {
        let name = &texture.name;
        // Names become file names, so they must not be able to leave the folder.
        let valid = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
        if name.is_empty() || !name.chars().all(valid) {
            return Err(format!(
                "texture name {name:?} may only use a-z, 0-9 and underscores"
            ));
        }
        if !names.insert(name) {
            return Err(format!("texture {name} is listed twice"));
        }
        if !texture.clear.is_empty() && !texture.transparent {
            return Err(format!(
                "texture {name} has `clear` colors, so it needs `transparent = true`"
            ));
        }
    }
    Ok(textures)
}

#[cfg(test)]
mod tests {
    use game_core::catalog::Catalog;

    use super::*;

    #[test]
    fn every_texture_in_the_manifest_is_used_by_an_item() {
        let catalog = Catalog::parse(
            include_str!("../../../data/items.toml"),
            include_str!("../../../data/recipes.toml"),
        )
        .unwrap();
        for texture in parse(include_str!("../../../assets/manifest.toml")).unwrap() {
            assert!(
                catalog
                    .items()
                    .iter()
                    .any(|item| item.texture == texture.name),
                "no item uses {}",
                texture.name
            );
        }
    }

    #[test]
    fn bad_names_are_rejected() {
        let entry = |name: &str| format!("[[texture]]\nname = \"{name}\"\nprompt = \"x\"\n");
        assert!(parse(&entry("moss_2")).is_ok());
        assert!(parse(&entry("../moss")).is_err());
        assert!(parse(&entry("")).is_err());
        assert!(parse(&(entry("moss") + &entry("moss"))).is_err());
    }

    #[test]
    fn clear_colors_must_be_valid_and_allowed() {
        let entry = |rest: &str| {
            parse(&format!(
                "[[texture]]\nname = \"pane\"\nprompt = \"x\"\n{rest}"
            ))
        };
        let textures = entry("transparent = true\nclear = [\"c81e1e\", \"0a0B0c\"]").unwrap();
        assert_eq!(textures[0].clear, [[200, 30, 30], [10, 11, 12]]);
        for bad in ["#c81e1e", "c81e1", "red", ""] {
            let rest = format!("transparent = true\nclear = [\"{bad}\"]");
            assert!(entry(&rest).is_err(), "{bad:?} was accepted");
        }
        let error = entry("clear = [\"c81e1e\"]").unwrap_err();
        assert!(error.contains("transparent = true"), "{error}");
    }
}
