//! Reads the files of all items. The build of this crate runs it, and the client includes it for
//! the preview of an item. It is not part of the crate, which does no I/O.

use std::fs;
use std::path::Path;

/// The ID and the text of each file in `items/` of the data folder. They are in the order of
/// `published_ids.txt`, and then come those that are not listed there yet.
pub fn read(data: &Path) -> Result<Vec<(String, String)>, String> {
    let read = |path: &Path| {
        fs::read_to_string(path).map_err(|error| format!("cannot read {}: {error}", path.display()))
    };
    let list = read(&data.join("published_ids.txt"))?;
    let folder = data.join("items");
    let entries = fs::read_dir(&folder)
        .map_err(|error| format!("cannot read {}: {error}", folder.display()))?;
    let mut files = Vec::new();
    for path in entries.flatten().map(|entry| entry.path()) {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        // Hidden files are from the system or an editor, such as `.DS_Store` and `.#coal.toml`.
        if name.starts_with('.') {
            continue;
        }
        let Some(id) = name.strip_suffix(".toml") else {
            return Err(format!("the name of data/items/{name} must end with .toml"));
        };
        files.push((id.to_owned(), read(&path)?));
    }
    files.sort_by_cached_key(|(id, _)| {
        let place = list.lines().position(|line| line == id);
        (place.unwrap_or(usize::MAX), id.clone())
    });
    Ok(files)
}
