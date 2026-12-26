//! Reads the files of all items. The build of this crate runs it, and the client includes it for
//! the preview of an item. It is not part of the crate, which does no I/O.

use std::fs;
use std::path::{Path, PathBuf};

/// The name and the text of each file in the folders of `items/` in the data folder. A name is like
/// `building/glass`.
pub fn read(data: &Path) -> Result<Vec<(String, String)>, String> {
    let mut files = Vec::new();
    for (folder, path) in list(&data.join("items"))? {
        if !path.is_dir() {
            return Err(format!(
                "data/items/{folder} must be in a folder, which is its heading in the menus, such \
                 as data/items/building/{folder}"
            ));
        }
        for (name, path) in list(&path)? {
            if path.is_dir() {
                return Err(format!(
                    "data/items/{folder}/{name} is a folder in a folder. Move its files to \
                     data/items/{folder}"
                ));
            }
            let Some(id) = name.strip_suffix(".toml") else {
                let problem = "must end with .toml";
                return Err(format!("the name of data/items/{folder}/{name} {problem}"));
            };
            let text = fs::read_to_string(&path).map_err(|error| cannot_read(&path, error))?;
            files.push((format!("{folder}/{id}"), text));
        }
    }
    Ok(files)
}

/// The name and the path of everything in a folder, sorted.
fn list(folder: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let entries = fs::read_dir(folder).map_err(|error| cannot_read(folder, error))?;
    let mut list: Vec<_> = (entries.flatten())
        .map(|entry| (entry.file_name().to_string_lossy().into(), entry.path()))
        // Hidden files are from the system or an editor, such as `.DS_Store` and `.#coal.toml`.
        .filter(|(name, _): &(String, _)| !name.starts_with('.'))
        .collect();
    list.sort();
    Ok(list)
}

fn cannot_read(path: &Path, error: std::io::Error) -> String {
    format!("cannot read {}: {error}", path.display())
}
