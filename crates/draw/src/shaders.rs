//! Joins the files of a shader to one text, because WGSL has no way to include others.

use game_core::catalog::{LayerKind, MAX_LAYERS, Pattern};
use wgpu::naga;

use crate::looks::LAYERED;

/// Makes a list. It does not compile if a value of the type or its file is missing.
macro_rules! list {
    ($(#[$doc:meta])* $list:ident, $type:ident in $folder:literal: $($value:ident $name:literal,)*) => {
        $(#[$doc])*
        const $list: &[($type, &str, Part)] = &[$((
            $type::$value,
            $name,
            (
                concat!($folder, "/", $name, ".wgsl"),
                include_str!(concat!($folder, "/", $name, ".wgsl")),
            ),
        ),)*];

        const _: fn($type) = |value| match value {
            $($type::$value => (),)*
        };
    };
}

list! {
    /// Each pattern, its name in the item files, and its file.
    PATTERNS, Pattern in "patterns":
    Plain "plain",
    Grass "grass",
    Log "log",
    Leaves "leaves",
    Plant "plant",
    Glass "glass",
    Lamp "lamp",
    Chest "chest",
    Door "door",
    Ladder "ladder",
}

list! {
    /// The same for each kind of layer.
    LAYERS, LayerKind in "layers":
    Patches "patches",
    Cracks "cracks",
    Pebbles "pebbles",
    Boards "boards",
    Bricks "bricks",
    Tiles "tiles",
    Stripes "stripes",
    Stitches "stitches",
    Plates "plates",
}

/// The name of a file and what is in it.
type Part = (&'static str, &'static str);

const COMMON: Part = ("common.wgsl", include_str!("common.wgsl"));
const SHARED: Part = ("patterns/shared.wgsl", include_str!("patterns/shared.wgsl"));
const SCENE: Part = ("scene.wgsl", include_str!("scene.wgsl"));

/// The whole text of a shader, and where its files are in it.
pub struct Source {
    pub text: String,
    /// The name of each file, and how many lines come before it.
    files: Vec<(&'static str, usize)>,
}

impl Source {
    /// Starts with constants from the code. Light, sky and noise come next.
    pub fn new(constants: &str, parts: &[Part]) -> Self {
        let mut source = Self {
            text: String::new(),
            files: Vec::new(),
        };
        source.add("constants in render.rs", constants);
        for (name, text) in [&[COMMON], parts].concat() {
            source.add(name, text);
        }
        source
    }

    /// The shader of blocks, with all patterns and layers.
    pub fn of_blocks(constants: &str) -> Self {
        let mut parts = vec![SHARED];
        parts.extend(PATTERNS.iter().map(|(_, _, file)| *file));
        parts.extend(LAYERS.iter().map(|(_, _, file)| *file));
        let mut source = Self::new(constants, &parts);
        source.add("choice of the pattern or layer in shaders.rs", &choice());
        source.add(SCENE.0, SCENE.1);
        source
    }

    fn add(&mut self, name: &'static str, text: &str) {
        self.files.push((name, self.text.lines().count()));
        self.text.push_str(text);
        assert!(text.ends_with('\n'), "{name} must end with a new line");
    }

    /// The last file, which decides what the shader draws.
    pub fn name(&self) -> &'static str {
        self.files.last().expect("there are files").0
    }

    /// Fails with the file and line of the first mistake.
    ///
    /// For a value of the wrong type that is assigned to a whole variable, it is the line where the
    /// value comes from, because `naga` does not say where the assignment is.
    pub fn check(&self) -> Result<(naga::Module, naga::valid::ModuleInfo), String> {
        let text = &self.text;
        let module = naga::front::wgsl::parse_str(text)
            .map_err(|error| self.explain(error.location(text), error.emit_to_string(text)))?;
        let mut validator = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        );
        let info = validator.validate(&module).map_err(|error| {
            // The function and the values that are used come before the mistake itself.
            let places = error.spans().map(|(span, _)| span.location(text));
            self.explain(
                places.max_by_key(|at| at.offset),
                error.emit_to_string(text),
            )
        })?;
        Ok((module, info))
    }

    fn explain(&self, at: Option<naga::SourceLocation>, error: String) -> String {
        let Some(at) = at else {
            return error;
        };
        let line = at.line_number as usize;
        let file = self.files.iter().rev().find(|(_, before)| *before < line);
        let (name, before) = file.expect("the first file starts at 0");
        let line = line - before;
        format!("{name}, line {line} (below, lines are counted through all files):\n{error}")
    }
}

/// The names of the numbers of patterns, and functions that call the one of a pattern or layer.
fn choice() -> String {
    let mut constants = format!("const LAYERED = {LAYERED}u;\nconst MAX_LAYERS = {MAX_LAYERS}u;\n");
    let mut cases = String::new();
    for (pattern, name, _) in PATTERNS {
        let number = *pattern as u32;
        constants += &format!("const {} = {number}u;\n", name.to_uppercase());
        // They are no cubes. As the underside of a slope, they are plain.
        if !matches!(pattern, Pattern::Leaves | Pattern::Plant) {
            cases += &format!("        case {number}u: {{ return {name}(place); }}\n");
        }
    }
    let mut layers = String::new();
    for (kind, name, _) in LAYERS {
        let number = *kind as u32;
        layers +=
            &format!("        case {number}u: {{ return {name}_layer(layer, place, below); }}\n");
    }
    format!(
        "{constants}fn paint_pattern(pattern: u32, place: Place) -> Paint {{\n    \
         switch pattern {{\n{cases}        default: {{ return plain(place); }}\n    }}\n}}\n\
         fn paint_layer(layer: Layer, place: Place, below: Paint) -> Paint {{\n    \
         switch layer.kind {{\n{layers}        default: {{ return below; }}\n    }}\n}}\n"
    )
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::fmt::Debug;
    use std::path::Path;

    use serde::de::DeserializeOwned;
    use serde::de::value::{Error, StrDeserializer};

    use super::*;

    #[test]
    fn each_file_has_a_pattern_or_layer_with_its_name() {
        assert_files(PATTERNS, "patterns", "`Pattern`");
        assert_files(LAYERS, "layers", "`LayerKind`");
    }

    fn assert_files<T: DeserializeOwned + Debug + PartialEq>(
        list: &[(T, &str, Part)],
        folder: &str,
        kind: &str,
    ) {
        for (value, name, _) in list {
            let read = T::deserialize(StrDeserializer::<Error>::new(name));
            assert_eq!(
                read.as_ref(),
                Ok(value),
                "{name} is not its name in item files"
            );
        }
        let names: BTreeSet<_> = list.iter().map(|(_, name, _)| *name).collect();
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join(folder);
        for file in path.read_dir().unwrap() {
            let file = file.unwrap().file_name().into_string().unwrap();
            // Finder and editors leave files of their own.
            let Some(name) = file.strip_suffix(".wgsl") else {
                continue;
            };
            assert!(
                name == "shared" || names.contains(name),
                "{folder}/{file} is not used: add it to {kind} in crates/core and to the list in \
                 shaders.rs"
            );
        }
    }

    #[test]
    fn a_mistake_is_found_in_its_file() {
        const BROKEN: &str = "// A comment.\nfn broken() -> f32 {\n    return 1.0 +;\n}\n";
        const WRONG: &str = "fn wrong() -> f32 {\n    return vec2f();\n}\n";
        const WRONG_VALUE: &str = "struct Ink { ink: f32 }\nfn wrong() -> Ink {\n    \
                                   let b = vec3f();\n    var paint = Ink(0.0);\n    \
                                   paint.ink = b;\n    return paint;\n}\n";
        for (text, line) in [(BROKEN, 3), (WRONG, 2), (WRONG_VALUE, 5)] {
            let parts = [
                ("good.wgsl", "const GOOD = 1;\n"),
                ("bad.wgsl", text),
                ("last.wgsl", "const LAST = 1;\n"),
            ];
            // Without the light, which needs its constants.
            let mut source = Source {
                text: String::new(),
                files: Vec::new(),
            };
            for (name, text) in parts {
                source.add(name, text);
            }
            let message = source.check().unwrap_err();
            let start = format!("bad.wgsl, line {line} ");
            assert!(message.starts_with(&start), "{message}");
        }
    }
}
