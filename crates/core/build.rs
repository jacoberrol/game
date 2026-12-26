//! Builds the files of all items into the game. Mistakes in them are found when the game reads them.

mod item_files;

use std::error::Error;
use std::path::Path;
use std::{env, fs};

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed=../../data/items");
    match item_files::read(Path::new("../../data")) {
        // Printed like this, they are Rust code.
        Ok(files) => fs::write(
            Path::new(&env::var("OUT_DIR")?).join("items.rs"),
            format!("&{files:?}"),
        )?,
        Err(problem) => println!("cargo::error={problem}"),
    }
    Ok(())
}
