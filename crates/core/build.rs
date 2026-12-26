//! Builds the files of all items into the game. Mistakes in them are found when the game reads them.

mod item_files;

use std::error::Error;
use std::path::Path;
use std::{env, fs};

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed=../../data/items");
    println!("cargo::rerun-if-changed=../../data/published_ids.txt");
    let files = item_files::read(Path::new("../../data"))?;
    let path = Path::new(&env::var("OUT_DIR")?).join("items.rs");
    // Printed like this, they are Rust code.
    fs::write(path, format!("&{files:?}"))?;
    Ok(())
}
