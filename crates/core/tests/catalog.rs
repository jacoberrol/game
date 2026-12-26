#[path = "../item_files.rs"]
mod item_files;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use game_core::catalog::{
    AIR, Catalog, CatalogError, Color, Dig, ITEMS, ItemNumbers, ItemNumbersError, Layer, LayerKind,
    Look, Lumps, Material, Pattern, Sprinkle, whole_items,
};
use game_core::inventory::Inventory;

const COLORS: &str = include_str!("../../../data/colors.toml");
const PUBLISHED_IDS: &str = include_str!("../../../data/published_ids.txt");

/// An item for each `(id, everything but the name and the category)`.
fn parse(items: &[(&str, &str)]) -> Result<Catalog, CatalogError> {
    let files: Vec<_> = (items.iter())
        .map(|(id, more)| (id, format!("name = \"{id}\"\ncategory = \"test\"\n{more}")))
        .collect();
    Catalog::parse(&files)
}

fn catalog(ids: &[&str]) -> Catalog {
    let items: Vec<_> = ids.iter().map(|id| (*id, "")).collect();
    parse(&items).unwrap()
}

/// The mistake in the item `box`, next to a raw item `mud`.
#[track_caller]
fn mistake(more: &str) -> CatalogError {
    let error = parse(&[("mud", "raw = true"), ("box", more)]).unwrap_err();
    assert_eq!(error.item, "box", "{error}");
    error
}

/// Checks that the item `box` with this text has a mistake in the line with `line`.
#[track_caller]
fn assert_wrong(more: &str, line: &str, problem: &str) {
    let error = mistake(more);
    let (number, found) = error.line.clone().unwrap();
    assert!(found.contains(line), "{error}");
    // After the name and the category.
    assert_eq!(more.lines().nth(number - 3).unwrap().trim(), found);
    assert!(error.problem.contains(problem), "{error}");
}

#[test]
fn game_data_is_valid() {
    let catalog = Catalog::parse(&ITEMS).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(catalog.items().iter().filter(|item| item.raw).count(), 5);
}

#[test]
fn every_block_has_a_look() {
    let catalog = Catalog::parse(&ITEMS).unwrap();
    let missing: Vec<_> = (catalog.items().iter())
        .filter(|item| (item.block.as_ref()).is_some_and(|block| block.look.is_none()))
        .map(|item| item.id.as_str())
        .collect();
    assert!(missing.is_empty(), "these blocks have no look: {missing:?}");
}

#[test]
fn every_item_has_a_material() {
    let catalog = Catalog::parse(&ITEMS).unwrap();
    for item in catalog.items() {
        assert!(item.material.is_some(), "{} has no material", item.id);
    }
}

#[test]
fn materials_are_optional_and_from_a_fixed_list() {
    let material = |line: &str| parse(&[("a", line)]).unwrap().items()[0].material;
    assert_eq!(material(""), None);
    let names = [
        "earth", "stone", "wood", "metal", "glass", "cloth", "leaves",
    ];
    let all = names.map(|name| material(&format!("material = \"{name}\"")));
    assert_eq!(all, Material::ALL.map(Some));
    for wrong in ["\"jelly\"", "\"Stone\""] {
        let problem = format!("{wrong} is not known. Choose one of: {}", names.join(", "));
        assert_wrong(&format!("material = {wrong}"), "material", &problem);
    }
}

#[test]
fn every_crafted_item_has_a_recipe() {
    let catalog = Catalog::parse(&ITEMS).unwrap();
    // Terrain blocks, including deposits, are generated with the world.
    let missing: Vec<_> = catalog
        .items()
        .iter()
        .filter(|item| !item.raw && !item.retired && item.category != "terrain")
        .map(|item| item.id.as_str())
        .filter(|id| !catalog.recipes().iter().any(|r| r.output.item == *id))
        .collect();
    assert!(
        missing.is_empty(),
        "these items have no recipe: {missing:?}"
    );
}

#[test]
fn the_files_are_those_that_are_listed() {
    let ids: Vec<_> = ITEMS.iter().map(|(id, _)| id.as_str()).collect();
    let listed: Vec<_> = PUBLISHED_IDS.lines().collect();
    let missing: Vec<_> = listed.iter().filter(|id| !ids.contains(id)).collect();
    assert!(
        missing.is_empty(),
        "these items are gone from data/items; retire items instead: {missing:?}"
    );
    let new: Vec<_> = ids.iter().filter(|id| !listed.contains(id)).collect();
    assert!(
        new.is_empty(),
        "add these lines at the end of data/published_ids.txt: {new:?}"
    );
    let twice = (1..listed.len()).find(|&line| listed[..line].contains(&listed[line]));
    let twice = twice.map(|line| listed[line]);
    assert_eq!(twice, None, "this line is twice in data/published_ids.txt");
    assert_eq!(ids, listed);
}

#[test]
fn parses_behaviors_and_recipes() {
    let catalog = parse(&[
        ("mud", "raw = true"),
        (
            "lamp",
            "block = { solid = false }\nlight = 7\n\
             [[recipe]]\ncount = 2\ninputs = { mud = 3 }\n\
             [[recipe]]\ncount = 1\ninputs = { mud = 1 }",
        ),
    ])
    .unwrap();

    let mud = catalog.item("mud").unwrap();
    assert!(mud.raw && mud.block.is_none() && mud.light.is_none());
    let lamp = catalog.item("lamp").unwrap();
    assert!(!lamp.raw && !lamp.block.as_ref().unwrap().solid);
    assert_eq!((&*lamp.id, lamp.light), ("lamp", Some(7)));

    assert_eq!(catalog.recipes().len(), 2);
    let first = &catalog.recipes()[0];
    assert_eq!((&*first.output.item, first.output.count.get()), ("lamp", 2));
    assert_eq!(first.inputs["mud"].get(), 3);
}

/// The text of a block with `look` in lines of their own.
fn block_with(look: &str) -> String {
    format!("[block]\nsolid = true\n[block.look]\n{look}")
}

#[test]
fn looks_are_optional_and_so_are_their_parts() {
    let look = |text: &str| {
        let catalog = parse(&[("box", text)]).unwrap();
        catalog.items()[0].block.clone().unwrap().look
    };
    assert_eq!(look("block.solid = true"), None);
    assert_eq!(look(&block_with("")), Some(Look::default()));

    let expected = Look {
        pattern: Some(Pattern::Log),
        colors: vec![Color([10, 11, 12])],
        rounding: 0.4,
        lumps: Some(Lumps {
            count: 8,
            color: Color([255; 3]),
        }),
        tufts: 1.0,
        flowers: Some(Sprinkle {
            chance: 0.5,
            colors: vec![Color([0; 3]), Color([1, 2, 3])],
        }),
        autumn: None,
        layers: None,
    };
    let text = "pattern = \"log\"\ncolors = [\"#0a0B0c\"]\nrounding = 0.4\ntufts = 1.0\n\
                lumps = { count = 8, color = \"#ffffff\" }\n\
                flowers = { chance = 0.5, colors = [\"#000000\", \"#010203\"] }";
    assert_eq!(look(&block_with(text)), Some(expected));
}

#[test]
fn rejects_looks_that_cannot_be_drawn() {
    let white = "\"#ffffff\"";
    let rounding = "rounding must be from 0 to 0.4";
    let count = "the count of lumps must be from 1 to 8";
    let chance = "chance must be from 0 to 1";
    for (wrong, problem) in [
        (
            &*format!("colors = [{white}, {white}, {white}, {white}]"),
            "at most 3 colors",
        ),
        ("rounding = 0.41", rounding),
        ("rounding = -0.1", rounding),
        ("rounding = nan", rounding),
        ("tufts = inf", "tufts must be from 0 to 1"),
        (&format!("lumps = {{ count = 0, color = {white} }}"), count),
        (
            &format!("lumps = {{ count = 300, color = {white} }}"),
            count,
        ),
        (
            &format!("flowers = {{ chance = 1.1, colors = [{white}] }}"),
            chance,
        ),
        ("autumn = { chance = 0.1, colors = [] }", "1 to 3 colors"),
        ("pattern = \"shiny\"", "Choose one of: plain, grass, log"),
        ("pattern = 1", "1 must be text in quotes"),
        ("shine = 1", "Known are: pattern, colors, rounding"),
        ("colors = \"#ffffff\"", "must be a list, such as ["),
        ("colors = [\"ffffff\"]", "\"ffffff\" is not a color"),
        ("colors = [\"#fffff\"]", "\"#fffff\" is not a color"),
        ("colors = [\"#+fffff\"]", "\"#+fffff\" is not a color"),
        ("colors = [\"#ééé\"]", "A color is like \"#a5aeb0\""),
    ] {
        // With something after it, so that the line is not just the last.
        assert_wrong(&block_with(&format!("{wrong}\n# The end")), wrong, problem);
    }
}

/// The name of each layer of the item, its kind, color, strength and amount.
type Layers = Vec<(String, LayerKind, Option<u8>, Option<f32>, Option<f32>)>;

fn layers(catalog: &Catalog, id: &str) -> Layers {
    let block = catalog.item(id).unwrap().block.clone().unwrap();
    let layers = block.look.unwrap().layers.unwrap().0.into_iter();
    layers
        .map(|layer| {
            let Layer {
                name,
                kind,
                color,
                strength,
                amount,
            } = layer;
            (name, kind, color, strength, amount)
        })
        .collect()
}

#[test]
fn layers_keep_their_order_and_have_limits() {
    use LayerKind::{Boards, Bricks, Cracks, Patches, Pebbles, Plates, Stitches, Stripes, Tiles};
    let patches = "layers.a = { kind = \"patches\"";
    let text = "layers.z = { kind = \"pebbles\", color = 3, strength = 0 }\n\
                layers.a = { kind = \"cracks\" }\n\
                layers.m = { kind = \"patches\", color = 1, strength = 1, amount = 0.9 }\n\
                layers.b = { kind = \"boards\" }";
    let catalog = parse(&[("box", &block_with(text))]).unwrap();
    let expected = [
        ("z".to_owned(), Pebbles, Some(3), Some(0.0), None),
        ("a".to_owned(), Cracks, None, None, None),
        ("m".to_owned(), Patches, Some(1), Some(1.0), Some(0.9)),
        ("b".to_owned(), Boards, None, None, None),
    ];
    assert_eq!(layers(&catalog, "box"), expected);
    // Mossy bricks and the others that have only a color.
    let text = "layers.bricks = { kind = \"bricks\", color = 2 }\n\
                layers.moss = { kind = \"patches\", color = 3, amount = 0.2 }\n\
                layers.tiles = { kind = \"tiles\", color = 1 }\n\
                layers.stripes = { kind = \"stripes\" }\n\
                layers.hem = { kind = \"stitches\", color = 3 }\n\
                layers.plates = { kind = \"plates\", color = 2 }";
    let catalog = parse(&[("box", &block_with(text))]).unwrap();
    let expected = [
        ("bricks".to_owned(), Bricks, Some(2), None, None),
        ("moss".to_owned(), Patches, Some(3), None, Some(0.2)),
        ("tiles".to_owned(), Tiles, Some(1), None, None),
        ("stripes".to_owned(), Stripes, None, None, None),
        ("hem".to_owned(), Stitches, Some(3), None, None),
        ("plates".to_owned(), Plates, Some(2), None, None),
    ];
    assert_eq!(layers(&catalog, "box"), expected);
    // A smooth block in one color.
    let catalog = parse(&[("box", &block_with("layers = {}"))]).unwrap();
    assert_eq!(layers(&catalog, "box"), []);

    let color = "1, 2 or 3, which is one of the colors of the block";
    for (wrong, problem) in [
        (", color = 0 }", &*format!("color must be {color}")),
        (", color = 4 }", color),
        (", color = 300 }", color),
        (", color = \"#ffffff\" }", color),
        (", strength = 1.1 }", "strength must be from 0 to 1"),
        (", strength = nan }", "strength must be from 0 to 1"),
        (", amount = 0.0 }", "amount must be from 0.1 to 0.9"),
        (", amount = inf }", "amount must be from 0.1 to 0.9"),
        (", size = 1 }", "Known are: kind, color, strength, amount"),
    ] {
        let wrong = format!("{patches}{wrong}");
        assert_wrong(&block_with(&wrong), &wrong, problem);
    }
    for (wrong, problem) in [
        (
            "{ kind = \"cracks\", color = 2 }",
            "cracks have no color. Write only { kind = \"cracks\" }",
        ),
        (
            "{ kind = \"pebbles\", amount = 0.5 }",
            "pebbles have no amount. They have: color, strength",
        ),
        ("{ kind = \"boards\", strength = 0.5 }", "They have: color"),
        (
            "{ kind = \"rust\" }",
            "\"rust\" is not known. Choose one of: patches, cracks, pebbles, boards, bricks",
        ),
        (
            "{ kind = \"stones\", color = 3 }",
            "\"stones\" is called \"pebbles\" now. Write kind = \"pebbles\"",
        ),
        ("{ color = 2 }", "\"kind\" is missing"),
        ("false", "Only a layer of the family can be false"),
        ("3", "3 must be a group such as { kind = \"cracks\" }"),
    ] {
        let wrong = format!("layers.a = {wrong}");
        assert_wrong(&block_with(&wrong), &wrong, problem);
    }
    let problem = "3 must be a group of layers, such as layers.cracks";
    assert_wrong(&block_with("layers = 3"), "layers = 3", problem);
    let both = "pattern = \"plain\"\nlayers.a = { kind = \"cracks\" }";
    let problem = "a pattern or layers, but not both";
    assert_wrong(&block_with(both), "pattern", problem);
    let line = |number| format!("layers.a{number} = {{ kind = \"cracks\" }}\n");
    let many = |count| block_with(&(1..=count).map(line).collect::<String>());
    assert!(parse(&[("box", &many(8))]).is_ok());
    assert_wrong(&many(10), "layers.a9 ", "there can be at most 8 layers");
    // The underside of a slope too.
    let inside = "[block]\nsolid = true\n[block.slopes]\nthickness = 0.5\n\
                  inside.layers.a = { kind = \"boards\", color = 0 }";
    assert_wrong(inside, "inside", color);
}

/// The message for the item in a file or family with this text.
#[track_caller]
fn mistake_in_file(text: &str) -> String {
    read_family(text, "").unwrap_err().to_string()
}

#[test]
fn a_name_that_was_a_pattern_once_leads_to_the_guide() {
    let guide = include_str!("../../../docs/new-item.md");
    assert!(guide.contains("\n## Layers\n"));
    for name in [
        "rock", "dirt", "planks", "brick", "tiles", "cloth", "plates",
    ] {
        for (before, line, after) in [
            ("[block.look]\n", "pattern = NAME", ""),
            ("", "block.look.pattern = NAME", ""),
            ("", "block.look = { rounding = 0.1, pattern = NAME }", ""),
            (
                "[block.slopes]\nthickness = 0.5\n",
                "inside.pattern = NAME",
                "",
            ),
            (
                "[item.a]\nname = \"A\"\n",
                "block.look.pattern = NAME",
                "\n[item.b]",
            ),
        ] {
            let line = line.replace("NAME", &format!("\"{name}\""));
            let title = if before.contains("item") {
                ""
            } else {
                "name = \"A\"\n"
            };
            let error = mistake_in_file(&format!("{title}{before}{line}{after}"));
            let problem = format!(
                "\"{name}\" is not a pattern any more. This look is made of layers now. Read about \
                 them below \"Layers\" in docs/new-item.md\n    {line}"
            );
            assert!(error.ends_with(&problem), "{error}");
        }
    }
    let material = "\"rock\" is not known. Choose one of: earth";
    assert_wrong("material = \"rock\"", "material", material);
}

/// In all ways to write them. What the message says to write must work.
#[test]
fn mistakes_with_the_names_of_layers_are_explained() {
    const FAMILY: &str = "[block.look]\nlayers.light = { kind = \"patches\" }\n\
                          [block.slopes]\nthickness = 0.5\n\
                          inside.layers.light = { kind = \"patches\" }\n\
                          [item.a]\nname = \"A\"\n";
    let one = "name = \"A\"\n";
    let places = [
        format!("{FAMILY}block.look.LINE\n"),
        format!("{FAMILY}[item.a.block.look]\nLINE\n"),
        format!("{FAMILY}block.look = {{ LINE }}\n"),
        format!("{FAMILY}block.slopes.inside.LINE\n"),
        format!("{one}block.look.LINE\n"),
        format!("{one}[block.look]\nLINE\n"),
        format!("{one}block.slopes = {{ thickness = 0.5, inside = {{ LINE }} }}\n"),
    ];
    let new = "A new layer needs its kind inside the braces, like nope = \
               { kind = \"patches\", color = 2 }\n";
    for place in places {
        let is_family = place.starts_with(FAMILY);
        for (wrong, right, problem) in [
            (
                "layers.nope.amount = 0.2",
                "layers.nope = { kind = \"patches\", color = 2 }",
                new,
            ),
            (
                "layers = { nope = { amount = 0.2 } }",
                "layers = { nope = { kind = \"patches\", color = 2 } }",
                new,
            ),
            (
                "layers.\"a.b\" = { kind = \"cracks\" }",
                "layers.light = { kind = \"cracks\" }",
                "\"a.b\" cannot be the name of a layer. A name has only small letters",
            ),
            (
                "layers = {}",
                "layers = { light = false }",
                "Leave out each of them, like layers = { light = false }\n",
            ),
        ] {
            if wrong == "layers = {}" && !is_family {
                continue;
            }
            let good = place.replace("LINE", right);
            read_family(&good, "").unwrap_or_else(|error| panic!("{error}\n{good}"));
            let error = mistake_in_file(&place.replace("LINE", wrong));
            assert!(error.contains(problem), "{error}");
            assert!(error.lines().last().unwrap().contains(wrong), "{error}");
            let no_layer = error.contains("the family has no layer nope to change");
            assert_eq!(no_layer, is_family && problem == new, "{error}");
        }
    }
    // In what the family shares.
    let error = mistake_in_file(&FAMILY.replacen("light", "\"a.b\"", 1));
    assert!(error.contains("line 2: \"a.b\" cannot be"), "{error}");
}

fn dig(catalog: &Catalog, id: &str) -> Option<Dig> {
    catalog.item(id)?.block.as_ref()?.dig.clone()
}

#[test]
fn parses_digging_and_tools() {
    let catalog = parse(&[
        (
            "rock",
            "block = { solid = true, dig = { seconds = 600, gives = { mud = 2, pick = 1 } } }",
        ),
        ("mud", "block = { solid = true, dig = { seconds = 0.1 } }"),
        ("base", "block = { solid = true }"),
        ("pick", "tool = { speed = 1.5 }"),
    ])
    .unwrap();
    let rock = dig(&catalog, "rock").unwrap();
    assert_eq!(rock.seconds, 600.0);
    assert_eq!((rock.gives["mud"].get(), rock.gives["pick"].get()), (2, 1));
    assert!(dig(&catalog, "mud").unwrap().gives.is_empty());
    assert_eq!(dig(&catalog, "base"), None);
    let speed = |id| catalog.item(id).unwrap().tool.as_ref().map(|t| t.speed);
    assert_eq!((speed("pick"), speed("mud")), (Some(1.5), None));
}

#[test]
fn rejects_impossible_digging_and_tools() {
    let seconds = "seconds must be more than 0 and at most 600";
    let count = "must be a whole number from 1 to 4294967295";
    for (dig, problem) in [
        ("seconds = 0.0", seconds),
        ("seconds = -1.0", seconds),
        ("seconds = 600.1", seconds),
        ("seconds = nan", seconds),
        ("gives = { mud = 1 }", "\"seconds\" is missing"),
        ("seconds = \"1\"", "\"1\" must be a number, such as 0.5"),
        ("seconds = 1.0, gives = { mud = 0 }", count),
        ("seconds = 1.0, gives = { mud = -1 }", count),
        ("seconds = 1.0, gives = { mud = 1.5 }", count),
        ("seconds = 1.0, gives = 1", "1 must be a group in { }"),
        (
            "seconds = 1.0, gives = { sand = 1 }",
            "there is no item called \"sand\"",
        ),
        ("seconds = 1.0, speed = 1.0", "Known are: seconds, gives"),
    ] {
        let text = format!("block.solid = true\nblock.dig = {{ {dig} }}\nlight = 3");
        assert_wrong(&text, "block.dig", problem);
    }
    for speed in ["0.9", "100.1", "nan", "-inf"] {
        let text = format!("light = 3\n[tool]\nspeed = {speed}");
        assert_wrong(&text, "speed", "speed must be from 1 to 100");
    }
}

#[test]
fn storages_are_blocks_with_a_limit() {
    let block = "block.solid = true\n";
    for limit in [1, 1_000_000] {
        let text = format!("{block}storage = {{ limit = {limit} }}");
        let catalog = parse(&[("box", &text)]).unwrap();
        let storage = catalog.item("box").unwrap().storage.as_ref();
        assert_eq!(storage.unwrap().limit, limit);
    }
    let no_block = "storage = { limit = 5 }";
    assert_wrong(no_block, "storage", "only a block can be a storage");
    for (wrong, problem) in [
        ("{ limit = 0 }", "limit must be from 1 to 1000000"),
        ("{ limit = 1_000_001 }", "limit must be from 1 to 1000000"),
        (
            "{ limit = -1 }",
            "-1 must be a whole number from 1 to 1000000",
        ),
        ("{ limit = 5000000000 }", "whole number from 1 to 1000000"),
        ("{}", "\"limit\" is missing"),
        ("{ limit = 5, size = 1 }", "\"size\" is not known"),
    ] {
        assert_wrong(&format!("{block}storage = {wrong}"), "storage", problem);
    }
}

#[test]
fn doors_are_solid_blocks_and_ladders_are_not() {
    let solid = "block = { solid = true }\n";
    let free = "block = { solid = false }\n";
    let door = parse(&[("box", &format!("{solid}door = true"))]).unwrap();
    assert!(door.item("box").unwrap().door);
    let ladder = parse(&[("box", &format!("{free}ladder = true"))]).unwrap();
    assert!(ladder.item("box").unwrap().ladder);
    let no_door = "a door must have block.solid = true";
    let no_ladder = "a ladder must have block.solid = false";
    for (block, behavior, line, problem) in [
        ("", "door = true", "door", no_door),
        ("", "ladder = true", "ladder", no_ladder),
        (free, "door = true", "door", no_door),
        (solid, "ladder = true", "ladder", no_ladder),
        (solid, "door = true\nladder = true", "ladder", no_ladder),
        (
            solid,
            "door = true\nstorage = { limit = 5 }",
            "door",
            "a door cannot also be a storage",
        ),
    ] {
        assert_wrong(&format!("{block}{behavior}"), line, problem);
    }
}

#[test]
fn only_solid_cubes_form_slopes() {
    let text = |block: &str, slopes: &str| format!("[block]\n{block}\n[block.slopes]\n{slopes}");
    let good = "thickness = 0.5\ninside = { pattern = \"log\" }";
    let catalog = parse(&[("box", &text("solid = true", good))]).unwrap();
    let block = catalog.item("box").unwrap().block.as_ref().unwrap();
    assert_eq!(block.slopes.as_ref().unwrap().thickness, 0.5);
    let log = "solid = true\nlook = { pattern = \"log\" }";
    assert!(parse(&[("box", &text(log, good))]).is_ok());

    let no_cube = "leaves, plant, glass, door, ladder";
    let no_solid = "slopes must have block.solid = true";
    assert_wrong(&text("solid = false", good), "[block.slopes]", no_solid);
    for pattern in no_cube.split(", ") {
        let block = format!("solid = true\nlook = {{ pattern = \"{pattern}\" }}");
        assert_wrong(&text(&block, good), "[block.slopes]", no_cube);
        let slopes = good.replace("log", pattern);
        assert_wrong(&text("solid = true", &slopes), "inside", no_cube);
    }
    let slopes = good.replace("pattern = \"log\"", "rounding = 0.5");
    let problem = "rounding must be from 0 to 0.4";
    assert_wrong(&text("solid = true", &slopes), "inside", problem);
    for thickness in ["0.0", "1.1", "nan"] {
        let slopes = good.replace("0.5", thickness);
        let problem = "thickness must be from 0.1 to 1";
        assert_wrong(&text("solid = true", &slopes), "thickness", problem);
    }
}

#[test]
fn only_deposits_and_the_bottom_of_the_world_cannot_be_dug() {
    let catalog = Catalog::parse(&ITEMS).unwrap();
    for item in catalog.items().iter().filter(|item| item.block.is_some()) {
        let is_fixed = item.id.ends_with("_deposit") || item.id == "bedrock";
        assert_eq!(dig(&catalog, &item.id).is_none(), is_fixed, "{}", item.id);
    }
}

#[test]
fn nobody_can_get_the_bottom_of_the_world() {
    let catalog = Catalog::parse(&ITEMS).unwrap();
    assert!((catalog.recipes().iter()).all(|recipe| recipe.output.item != "bedrock"));
    for item in catalog.items() {
        let gives = dig(&catalog, &item.id).map(|dig| dig.gives);
        assert!(!gives.is_some_and(|gives| gives.contains_key("bedrock")));
    }
    let everything = Inventory::endless(&catalog);
    assert_eq!(everything.count("bedrock"), 0);
    // Solo players keep all other blocks, also those that cannot be dug.
    assert_eq!(everything.count("coal_deposit"), Inventory::ENDLESS);
}

/// Otherwise placing and digging would create or lose items.
#[test]
fn blocks_that_players_can_get_give_themselves() {
    let catalog = Catalog::parse(&ITEMS).unwrap();
    let crafted = catalog.recipes().iter().map(|r| r.output.item.clone());
    let dug = (catalog.items().iter())
        .filter_map(|item| dig(&catalog, &item.id))
        .flat_map(|dig| dig.gives.into_keys());
    for id in crafted.chain(dug) {
        if let Some(dig) = dig(&catalog, &id) {
            let gives: Vec<_> = dig
                .gives
                .iter()
                .map(|(i, n)| (i.as_str(), n.get()))
                .collect();
            assert_eq!(gives, [(id.as_str(), 1)]);
        }
    }
}

#[test]
fn rejects_duplicate_ids() {
    let error = parse(&[("mud", ""), ("mud", "")]).unwrap_err();
    assert_eq!(
        error.to_string(),
        "mud.toml: there is already an item called \"mud\" in mud.toml"
    );
}

#[test]
fn rejects_wrong_recipes() {
    let count = "0 must be a whole number from 1 to 4294967295";
    for (wrong, line, problem) in [
        ("count = 0\ninputs = { mud = 1 }", "count", count),
        ("count = 1\ninputs = { mud = 0 }", "inputs", count),
        ("count = 1", "[[recipe]]", "\"inputs\" is missing"),
        ("count = 1\ninputs = {}", "inputs", "must use something"),
        (
            "count = 1\ninputs = { mud = 1, sand = 1 }",
            "inputs",
            "there is no item called \"sand\"",
        ),
        (
            "count = 1\n[recipe.inputs]\nmud = 1\nbox = 1",
            "box",
            "cannot use \"box\". It can use: mud",
        ),
        ("time = 3\ncount = 1", "time", "Known are: count, inputs"),
    ] {
        // Behind a good one.
        let good = "[[recipe]]\ncount = 1\ninputs = { mud = 1 }";
        assert_wrong(&format!("{good}\n[[recipe]]\n{wrong}"), line, problem);
    }
    let one = "[recipe]\ncount = 1";
    assert_wrong(one, "[recipe]", "between two brackets: [[recipe]]");
}

#[test]
fn light_reaches_1_to_15_blocks() {
    for light in [1, 12, 15] {
        let catalog = parse(&[("lamp", &format!("light = {light}"))]).unwrap();
        assert_eq!(catalog.item("lamp").unwrap().light, Some(light));
    }
    for light in ["0", "16", "300", "-1"] {
        let text = format!("light = {light}");
        assert_wrong(&text, "light", "light must be from 1 to 15");
    }
}

#[test]
fn a_mistake_tells_what_is_wrong_and_where() {
    let error = mistake("lihgt = 3\nraw = true");
    assert_eq!(
        error.to_string(),
        "box.toml, line 3: \"lihgt\" is not known here. Known are: name, raw, retired, \
         block, light, tool, storage, door, ladder, material, recipe\n    lihgt = 3"
    );
    let line = "a line must look like name = \"Stone\" or light = 4 or raw = true";
    let number = "is not a number. Write numbers like 4 or 0.5, with a point";
    let list = "this list needs a ] at the end, a , between its parts, and quotes around each";
    let group = "this group needs a } at the end, a , between its parts, and in each part a name";
    let header = "write it like [block.look], [item.slate_block] or [[recipe]]";
    for (wrong, problem) in [
        ("light = \"a\"", "\"a\" must be a whole number, such as 4"),
        ("raw = \"yes\"", "\"yes\" must be true or false"),
        ("material = Stone", line),
        ("material = “stone”", line),
        ("material = stone\"", line),
        ("material: \"stone\"", line),
        ("raw = True", line),
        ("raw", line),
        ("raw = true light = 3", line),
        ("material = \"stone", "a quote \" is missing"),
        ("tool.speed = 0,04", number),
        ("tool.speed = .04", number),
        ("tool.speed = 1.", number),
        ("light = 03", number),
        ("tool = { speed = 4% }", "4% is not a number"),
        ("colors = [\"#aa3322\", #bb4433]", list),
        ("colors = [#aa3322]", list),
        ("colors = [\"#aa3322\"", list),
        ("colors = [\"#aa3322\" \"#bb4433\"]", list),
        ("inputs = { wood = 1 stone = 2 }", group),
        ("inputs = { stone: 4 }", group),
        ("inputs = { stone = 4,coal 1 }", group),
        ("inputs = { stone brick = 4 }", group),
        ("inputs = { stone }", group),
        ("tool = { speed = \"[\", stone }", group),
        ("inputs = { stone = 4", group),
        ("[[recipe]", header),
        ("[block.look", header),
        ("name = \"again\"", "\"name\" is there twice"),
        ("block = 3", "3 must be a group in { }"),
        ("block.look = {}", "\"block.solid\" is missing"),
    ] {
        // Brackets in comments and text are not open.
        let text = format!("# [Before\n{wrong}\n\nretired = true\n[[recipe]]");
        assert_wrong(&text, wrong, problem);
    }
    let below = "block.solid = true\n[block.look]\nlight = 3";
    assert_wrong(below, "light", "above lines like [block.look]");
    let error = mistake(&block_with("colours = []"));
    assert!(error.problem.ends_with("autumn, layers"), "{error}");
    let rich = Catalog::parse(&[("box", "{\\rtf1 name = \"Box\"")]).unwrap_err();
    assert!(rich.problem.contains("not plain text"), "{rich}");
    let first = Catalog::parse(&[("box", "nmae = \"Box\"")]).unwrap_err();
    assert_eq!(first.line, Some((1, "nmae = \"Box\"".to_owned())));
    // Something that is missing is in no line.
    let error = Catalog::parse(&[("box", "category = \"test\"")]).unwrap_err();
    assert_eq!((error.line, &*error.item), (None, "box"));
    assert!(error.problem.starts_with("\"name\" is missing"));
}

/// An empty data folder, except for these files in `items`.
fn data_with(name: &str, files: &[&str]) -> PathBuf {
    let data = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&data);
    for file in files {
        let file = data.join("items").join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "").unwrap();
    }
    data
}

#[test]
fn files_must_be_in_one_level_of_folders() {
    let good = [
        ".DS_Store",
        "a/.DS_Store",
        "a/._box.toml",
        "a/box.toml",
        "b/a.toml",
    ];
    let files = item_files::read(&data_with("good_files", &good)).unwrap();
    let names: Vec<_> = files.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["a/box", "b/a"]);
    for (name, file, problem) in [
        (
            "wrong_ending",
            "a/lamp.toml.txt",
            "the name of data/items/a/lamp.toml.txt must end with .toml",
        ),
        (
            "no_folder",
            "lamp.toml",
            "data/items/lamp.toml must be in a folder, which is its heading in the menus, such as \
             data/items/building/lamp.toml",
        ),
        (
            "two_folders",
            "a/b/lamp.toml",
            "data/items/a/b is a folder in a folder. Move its files to data/items/a",
        ),
    ] {
        let error = item_files::read(&data_with(name, &["a/box.toml", file])).unwrap_err();
        assert_eq!(error, problem);
    }
}

const FAMILY: &str = "\
material = \"stone\"
block.dig = { seconds = 1.0, gives = { mud = 1 } }
[block.look]
pattern = \"log\"
rounding = 0.1
lumps = { count = 2, color = \"#000000\" }

[item.slate]
name = \"Slate\"
light = 3
block.solid = false
block.dig.seconds = 2.0
block.dig.gives = { slate = 2 }
block.look.lumps.color = \"#ffffff\"
[[item.slate.recipe]]
count = 1
inputs = { mud = 1 }

[item.granite]
name = \"Granite\"
material = \"metal\"
[item.granite.block.look]
rounding = 0.2
";

/// The files of the family and of `mud`, read in the order of `list`.
fn read_family(family: &str, list: &str) -> Result<Catalog, CatalogError> {
    let files = [
        ("stones/family", family),
        ("earth/mud", "name = \"Mud\"\nraw = true"),
    ];
    Catalog::parse(&whole_items(&files, COLORS, list)?)
}

#[test]
fn items_of_a_family_share_what_they_do_not_say_themselves() {
    let catalog = read_family(FAMILY, "granite\nmud").unwrap();
    let ids: Vec<_> = catalog.items().iter().map(|item| &*item.id).collect();
    assert_eq!(ids, ["granite", "mud", "slate"]);
    let categories = catalog.items().iter().map(|item| &*item.category);
    assert_eq!(
        categories.collect::<Vec<_>>(),
        ["stones", "earth", "stones"]
    );

    let [granite, _, slate] = catalog.items() else {
        panic!("{ids:?}");
    };
    assert_eq!(granite.material, Some(Material::Metal));
    assert_eq!(slate.material, Some(Material::Stone));
    assert_eq!((granite.light, slate.light), (None, Some(3)));
    let [first, second] = [granite, slate].map(|item| item.block.clone().unwrap());
    assert_eq!((first.solid, second.solid), (true, false));
    let [first_dig, second_dig] = [first.dig.unwrap(), second.dig.unwrap()];
    assert_eq!((first_dig.seconds, second_dig.seconds), (1.0, 2.0));
    // What an item gives replaces all that the family gives.
    let gives = |dig: &Dig| {
        dig.gives
            .iter()
            .map(|(id, n)| (id.clone(), n.get()))
            .collect::<Vec<_>>()
    };
    assert_eq!(gives(&first_dig), [("mud".to_owned(), 1)]);
    assert_eq!(gives(&second_dig), [("slate".to_owned(), 2)]);
    let [first, second] = [first.look.unwrap(), second.look.unwrap()];
    assert_eq!(
        (first.pattern, second.pattern),
        (Some(Pattern::Log), Some(Pattern::Log))
    );
    assert_eq!((first.rounding, second.rounding), (0.2, 0.1));
    let [first, second] = [first.lumps.unwrap(), second.lumps.unwrap()];
    assert_eq!(
        (first.count, first.color, second.count, second.color),
        (2, Color([0; 3]), 2, Color([255; 3]))
    );
    assert_eq!(catalog.recipes().len(), 1);
    assert_eq!(catalog.recipes()[0].output.item, "slate");
}

#[test]
fn an_item_can_change_leave_out_and_add_a_layer_of_its_family() {
    use LayerKind::{Cracks, Patches, Pebbles};
    let family = "\
[block.look]
layers.light = { kind = \"patches\", color = 2 }
layers.dark = { kind = \"patches\", color = 3, strength = 0.5 }
layers.cracks = { kind = \"cracks\" }
[item.same]
name = \"Same\"
[item.other]
name = \"Other\"
block.look.layers.pebbles = { kind = \"pebbles\" }
block.look.layers.dark.amount = 0.2
block.look.layers.light = false
[item.new]
name = \"New\"
block.look.layers.dark = { kind = \"pebbles\" }
";
    let light = ("light".to_owned(), Patches, Some(2), None, None);
    let dark = |amount| ("dark".to_owned(), Patches, Some(3), Some(0.5), amount);
    let cracks = ("cracks".to_owned(), Cracks, None, None, None);
    let pebbles = |name: &str| (name.to_owned(), Pebbles, None, None, None);
    let catalog = read_family(family, "").unwrap();
    assert_eq!(
        layers(&catalog, "same"),
        [light.clone(), dark(None), cracks.clone()]
    );
    // What changes keeps its place, and what is added comes last.
    assert_eq!(
        layers(&catalog, "other"),
        [dark(Some(0.2)), cracks.clone(), pebbles("pebbles")]
    );
    // One with a kind is new, so it has nothing from the one before.
    assert_eq!(layers(&catalog, "new"), [light, pebbles("dark"), cracks]);

    let wrong = family.replace("layers.light = false", "layers.lihgt = false");
    let error = read_family(&wrong, "").unwrap_err().to_string();
    let line = "stones/family.toml, line 11 (other): false must be a group";
    assert!(error.starts_with(line), "{error}");
}

#[test]
fn a_file_can_leave_out_what_most_blocks_do() {
    let block = |lines: &str| {
        let text = format!("name = \"Box\"\n{lines}");
        let catalog = Catalog::parse(&whole_items(&[("a/box", text)], "", "").unwrap()).unwrap();
        catalog.items()[0].block.clone()
    };
    assert_eq!(block(""), None);
    let fixed = block("[block]").unwrap();
    assert_eq!((fixed.solid, fixed.dig), (true, None));
    assert!(!block("block.solid = false").unwrap().solid);
    let dig = block("block.dig.seconds = 1.0").unwrap().dig.unwrap();
    assert_eq!((dig.gives.len(), dig.gives["box"].get()), (1, 1));
    let nothing = block("block.dig = { seconds = 1.0, gives = {} }").unwrap();
    assert!(nothing.dig.unwrap().gives.is_empty());
}

#[test]
fn mistakes_in_families_name_the_file_the_line_and_the_item() {
    for (from, to, message) in [
        // In the shared lines and in those of an item.
        (
            "rounding = 0.1",
            "rounding = 5",
            "line 5 (slate): rounding must be from 0 to 0.4\n    rounding = 5",
        ),
        (
            "rounding = 0.2",
            "rounding = 6",
            "line 23 (granite): rounding must be from 0 to 0.4\n    rounding = 6",
        ),
        (
            "\"stone\"",
            "\"stoen\"",
            "line 1 (slate): \"stoen\" is not known. Choose one of: earth",
        ),
        ("\"metal\"", "metal", "line 21: a line must look like"),
        (
            "name = \"Granite\"\n",
            "",
            "line 19 (granite): \"name\" is missing",
        ),
        (
            "{ slate = 2 }",
            "{ salt = 2 }",
            "line 13 (slate): there is no item called \"salt\"",
        ),
        (
            "[item.granite]",
            "[item.slate]",
            "line 19: \"slate\" is there twice. Keep only one of them",
        ),
        (
            "light = 3",
            "category = \"stones\"",
            "line 10: take this line away. The category is the folder",
        ),
        (
            "[block.look]",
            "[[recipe]]\ncount = 1\n[block.look]",
            "line 3: items cannot share a recipe",
        ),
        (
            "[[item.slate.recipe]]",
            "[[recipe]]",
            "line 15: this is for all items, so it must be above the first [item. If it \
             is only for slate, write it like [item.slate.block.look] or [[item.slate.recipe]]",
        ),
        (
            "[item.granite.block.look]",
            "[block.slopes]",
            "line 22: this is for all items",
        ),
        (
            "[item.slate]",
            "[item]",
            "line 8: write each item of a family with its ID, like [item.slate_block]",
        ),
        (
            "material = \"metal\"",
            "raw = true",
            "a raw item is only gathered and carried, so it cannot be a block",
        ),
    ] {
        assert!(FAMILY.contains(from));
        let error = read_family(&FAMILY.replacen(from, to, 1), "").unwrap_err();
        let error = error.to_string();
        assert!(error.starts_with("stones/family.toml, line "), "{error}");
        assert!(error.contains(message), "{error}\n{message}");
    }
    let family = format!("{FAMILY}[item.glass]\nname = \"Glass\"");
    let files = [("a/glass", "name = \"Glass\""), ("stones/family", &family)];
    let error = whole_items(&files, "", "").unwrap_err().to_string();
    let twice = "stones/family.toml, line 24 (glass): there is already an item called \"glass\" in \
                 a/glass.toml\n    [item.glass]";
    assert_eq!(error, twice);
    // An item without a line of its own.
    let error = read_family("[item.a.block]", "").unwrap_err().to_string();
    let missing = "stones/family.toml, line 1 (a): \"name\" is missing";
    assert!(error.starts_with(missing), "{error}");
    for (family, message) in [
        (
            "item = 3",
            "line 1: write each item of a family with its ID",
        ),
        (
            "light = 3\n[item]",
            "line 2: write each item of a family with its ID",
        ),
        (
            "name = \"A\"\n[item.a]",
            "line 1: items cannot share a name",
        ),
        (
            "light = 3\n[item.a]\nname = \"A\"\n[item.a.light]\nhigh = 3",
            "line 4 (a): [item.a.light] must be a whole number",
        ),
        (
            "[item.a]\nname = \"A\"\n[[item.b]]\nname = \"B\"",
            "line 3: write this item like [item.b]",
        ),
        (
            "[item.a]\nname = \"A\"\n[item.a.recipe]\ncount = 1",
            "line 3 (a): [item.a.recipe] must be between two brackets: [[item.a.recipe]]",
        ),
        (
            "[item.a]\nname = \"A\"\n[ item.a.\"recipe\" ]\ncount = 1",
            "must be between two brackets: [[ item.a.\"recipe\" ]]",
        ),
        (
            "[item.a]\nname = \"A\"\n[item.a.block.look.colors]\na = \"#111111\"",
            "line 3 (a): [item.a.block.look.colors] must be a list, such as [\"#a5aeb0\"",
        ),
        (
            "[item.a]\nname = \"A\"\n[[item.recipe]]\ncount = 1",
            "line 3: items cannot share a recipe. Write it below its item, like [[item.slate_block",
        ),
    ] {
        let error = read_family(family, "").unwrap_err().to_string();
        assert!(error.contains(message), "{error}\n{message}");
    }
}

const LOOK: &str = "\
name = \"Box\"
[block.look]
colors = [\"moss\", \"#010203\"]
lumps = { count = 1, color = \"moss_dark\" }
[block.slopes]
thickness = 0.5
inside.colors = [
    \"moss_dark\",
]
";
const MOSS: &str = "moss = \"#6f9e63\"\nmoss_dark = \"#0A0b0c\"\npine = \"#4d7d64\"";

#[test]
fn colors_are_names_or_codes_in_files_and_only_codes_in_whole_items() {
    let items = whole_items(&[("a/box", LOOK)], MOSS, "").unwrap();
    let catalog = Catalog::parse(&items).unwrap();
    let block = catalog.items()[0].block.clone().unwrap();
    let (look, dark) = (block.look.unwrap(), Color([10, 11, 12]));
    assert_eq!(look.colors, [Color([111, 158, 99]), Color([1, 2, 3])]);
    assert_eq!(look.lumps.unwrap().color, dark);
    assert_eq!(block.slopes.unwrap().inside.colors, [dark]);
}

#[test]
fn an_unknown_color_tells_where_it_is_and_the_most_similar_names() {
    let read = |files: &[(&str, &str)], colors| {
        let error = whole_items(files, colors, "").unwrap_err();
        error.to_string()
    };
    let more = format!("{MOSS}\nmoss_light = \"#9dba6a\"");
    let wrong = LOOK.replace("    \"moss_dark\"", "    \"mos_drak\"");
    assert_eq!(
        read(&[("a/box", &wrong)], &more),
        "a/box.toml, line 8: \"mos_drak\" is not a color in data/colors.toml. The most similar \
         are: moss_dark, moss, moss_light. A color without a name is like \"#a5aeb0\"\n    \
         \"mos_drak\","
    );
    // In a family, both in what is shared and in one item.
    let family = FAMILY.replace("#ffffff", "mos");
    let error = read(&[("a/family", &family)], MOSS);
    assert!(
        error.starts_with("a/family.toml, line 14 (slate): \"mos\" is not a color"),
        "{error}"
    );
    let family = FAMILY.replace("#000000", "mos");
    let error = read(&[("a/family", &family)], MOSS);
    assert!(
        error.starts_with("a/family.toml, line 6 (granite): \"mos\" is not a color"),
        "{error}"
    );
    // A wrong code is explained as before.
    let error = read(&[("a/box", &LOOK.replace("#010203", "#01020"))], MOSS);
    assert!(error.contains("line 3: \"#01020\" is not a color. A color is like"));
}

#[test]
fn mistakes_in_the_list_of_colors_are_explained() {
    for (line, problem) in [
        ("fern = 6f9e63", "a line must look like moss_light ="),
        ("[greens", "a line must look like moss_light ="),
        ("fern = \"6f9e63\"", "write a color in quotes, like fern ="),
        ("fern = \"moss\"", "write a color in quotes, like fern ="),
        ("fern = 3", "write a color in quotes, like fern ="),
        ("moss = \"#000000\"", "\"moss\" is there twice"),
        ("fern = #6f9e63", "a line must look like moss_light ="),
        (
            "light fern = \"#6f9e63\"",
            "a line must look like moss_light =",
        ),
        (
            "Moss = \"#6f9e63\"",
            "\"Moss\" cannot be the name of a color",
        ),
        ("light-fern = \"#6f9e63\"", "\"light-fern\" cannot be"),
        ("\"light fern\" = \"#6f9e63\"", "\"light fern\" cannot be"),
        ("\"#fern\" = \"#6f9e63\"", "\"#fern\" cannot be"),
        ("\"\" = \"#6f9e63\"", "\"\" cannot be"),
        (
            "fern.light = \"#6f9e63\"",
            "write a color in quotes, like fern =",
        ),
    ] {
        let error = whole_items(&[("a/box", LOOK)], &format!("{MOSS}\n{line}\n"), "");
        let error = error.unwrap_err().to_string();
        let start = format!("colors.toml, line 4: {problem}");
        assert!(error.starts_with(&start), "{error}");
        assert!(error.ends_with(line), "{error}");
    }
}

#[test]
fn every_color_has_one_name_and_is_used() {
    let files = item_files::read(Path::new("../../data")).unwrap();
    let colors: HashMap<String, String> = toml::from_str(COLORS).unwrap();
    let mut names = HashMap::new();
    for (name, color) in &colors {
        if let Some(other) = names.insert(color.to_lowercase(), name) {
            panic!("{name} and {other} in data/colors.toml are the same color. Keep one");
        }
        // Without it, an item must miss it.
        let mut others = colors.clone();
        others.remove(name);
        let others = toml::to_string(&others).unwrap();
        assert!(
            whole_items(&files, &others, "").is_err(),
            "no item uses {name} in data/colors.toml. Take it away"
        );
    }
}

#[test]
fn raw_items_are_only_gathered_and_carried() {
    let problem = "it cannot be a block";
    assert_wrong("raw = true\nblock.solid = true", "block.solid", problem);
    let recipe = "raw = true\n[[recipe]]\ncount = 1\ninputs = { mud = 1 }";
    assert_wrong(recipe, "[[recipe]]", "it cannot have a recipe");
}

#[test]
fn retired_item_stays_valid_but_cannot_be_crafted() {
    let recipe = "[[recipe]]\ncount = 1\ninputs = { mud = 1 }";
    let catalog = parse(&[
        ("mud", "raw = true"),
        ("old", &format!("retired = true\n{recipe}")),
        ("new", recipe),
    ])
    .unwrap();
    let mut numbers = ItemNumbers::default();
    numbers.extend(&catalog).unwrap();

    assert!(catalog.item("old").is_some());
    assert!(numbers.number("old").is_some());
    let bag = Inventory::with_items(10, [("mud".to_owned(), 1)]).unwrap();
    let craftable: Vec<_> = (catalog.recipes().iter())
        .filter(|recipe| bag.most_crafts(&catalog, recipe).is_some())
        .map(|recipe| recipe.output.item.as_str())
        .collect();
    assert_eq!(craftable, ["new"]);
}

#[test]
fn numbers_survive_saving_reordering_adding_and_removing() {
    let mut numbers = ItemNumbers::default();
    numbers.extend(&catalog(&["a", "b", "c"])).unwrap();
    assert_eq!(numbers.id(AIR), None);
    let before: Vec<_> = numbers
        .entries()
        .map(|(number, id)| (number, id.to_owned()))
        .collect();

    // A database may return rows in any order.
    let mut reloaded = ItemNumbers::from_entries(before.iter().rev().cloned()).unwrap();
    assert_eq!(reloaded, numbers);

    // "b" has left the catalog, "d" and "e" are new, and the order has changed.
    reloaded.extend(&catalog(&["d", "c", "e", "a"])).unwrap();
    for (number, id) in &before {
        assert_eq!(reloaded.number(id), Some(*number));
        assert_eq!(reloaded.id(*number), Some(id.as_str()));
    }
    assert_eq!(reloaded.entries().count(), 5);
    for id in ["d", "e"] {
        let number = reloaded.number(id).unwrap();
        assert!(number != AIR && before.iter().all(|(used, _)| *used != number));
        assert_eq!(reloaded.id(number), Some(id));
    }
}

#[test]
fn rejects_corrupt_saved_numbers() {
    for entries in [
        vec![(0, "a")],
        vec![(1, "a"), (1, "b")],
        vec![(1, "a"), (2, "a")],
        vec![(1, "a"), (3, "b")],
    ] {
        let entries = entries.into_iter().map(|(n, id)| (n, id.to_owned()));
        assert!(matches!(
            ItemNumbers::from_entries(entries),
            Err(ItemNumbersError::Corrupt { .. })
        ));
    }
}

#[test]
fn item_numbers_leave_room_for_how_a_block_was_placed() {
    let entries = |count: u16| (1..=count).map(|number| (number, number.to_string()));
    let mut full = ItemNumbers::from_entries(entries(8190)).unwrap();
    let error = full.extend(&catalog(&["more"])).unwrap_err();
    assert_eq!(error, ItemNumbersError::Full);
    let error = ItemNumbers::from_entries(entries(8191)).unwrap_err();
    assert_eq!(error, ItemNumbersError::Full);
}
