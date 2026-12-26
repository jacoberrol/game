#[path = "../item_files.rs"]
mod item_files;

use std::fs;
use std::path::Path;

use game_core::catalog::{
    AIR, Catalog, CatalogError, Color, Dig, ITEMS, ItemNumbers, ItemNumbersError, Look, Lumps,
    Material, Pattern, Sprinkle,
};
use game_core::inventory::Inventory;

const PUBLISHED_IDS: &str = include_str!("../../../data/published_ids.txt");

/// A file for each `(id, everything but the name and the category)`.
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
    let catalog = Catalog::parse(ITEMS).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(catalog.items().iter().filter(|item| item.raw).count(), 5);
}

#[test]
fn every_block_has_a_look() {
    let catalog = Catalog::parse(ITEMS).unwrap();
    let missing: Vec<_> = (catalog.items().iter())
        .filter(|item| (item.block.as_ref()).is_some_and(|block| block.look.is_none()))
        .map(|item| item.id.as_str())
        .collect();
    assert!(missing.is_empty(), "these blocks have no look: {missing:?}");
}

#[test]
fn every_item_has_a_material() {
    let catalog = Catalog::parse(ITEMS).unwrap();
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
    let catalog = Catalog::parse(ITEMS).unwrap();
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
    let ids: Vec<_> = ITEMS.iter().map(|(id, _)| *id).collect();
    let listed: Vec<_> = PUBLISHED_IDS.lines().collect();
    let missing: Vec<_> = listed.iter().filter(|id| !ids.contains(id)).collect();
    assert!(
        missing.is_empty(),
        "these files are gone from data/items; retire items instead: {missing:?}"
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
        pattern: Pattern::Rock,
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
    };
    let text = "pattern = \"rock\"\ncolors = [\"#0a0B0c\"]\nrounding = 0.4\ntufts = 1.0\n\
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
        ("pattern = \"shiny\"", "Choose one of: plain, grass, dirt"),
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
    let good = "thickness = 0.5\ninside = { pattern = \"planks\" }";
    let catalog = parse(&[("box", &text("solid = true", good))]).unwrap();
    let block = catalog.item("box").unwrap().block.as_ref().unwrap();
    assert_eq!(block.slopes.as_ref().unwrap().thickness, 0.5);
    let brick = "solid = true\nlook = { pattern = \"brick\" }";
    assert!(parse(&[("box", &text(brick, good))]).is_ok());

    let no_cube = "leaves, plant, glass, door, ladder";
    let no_solid = "slopes must have block.solid = true";
    assert_wrong(&text("solid = false", good), "[block.slopes]", no_solid);
    for pattern in no_cube.split(", ") {
        let block = format!("solid = true\nlook = {{ pattern = \"{pattern}\" }}");
        assert_wrong(&text(&block, good), "[block.slopes]", no_cube);
        let slopes = good.replace("planks", pattern);
        assert_wrong(&text("solid = true", &slopes), "inside", no_cube);
    }
    let slopes = good.replace("pattern = \"planks\"", "rounding = 0.5");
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
    let catalog = Catalog::parse(ITEMS).unwrap();
    for item in catalog.items().iter().filter(|item| item.block.is_some()) {
        let is_fixed = item.id.ends_with("_deposit") || item.id == "bedrock";
        assert_eq!(dig(&catalog, &item.id).is_none(), is_fixed, "{}", item.id);
    }
}

#[test]
fn nobody_can_get_the_bottom_of_the_world() {
    let catalog = Catalog::parse(ITEMS).unwrap();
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
    let catalog = Catalog::parse(ITEMS).unwrap();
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
        "mud.toml: there are two items with this name"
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
        "box.toml, line 3: \"lihgt\" is not known here. Known are: name, category, raw, retired, \
         block, light, tool, storage, door, ladder, material, recipe\n    lihgt = 3"
    );
    let line = "a line must look like name = \"Stone\" or light = 4 or raw = true";
    let number = "is not a number. Write numbers like 4 or 0.5, with a point";
    let list = "this list needs a ] at the end, a , between its parts, and quotes around each";
    let group = "this group needs a } at the end, a , between its parts, and in each part a name";
    let header = "write it like [block.look] or [[recipe]]";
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
    assert_wrong(below, "light", "above the first line that starts with [");
    let error = mistake(&block_with("colours = []"));
    assert!(error.problem.ends_with("flowers, autumn"), "{error}");
    let rich = Catalog::parse(&[("box", "{\\rtf1 name = \"Box\"")]).unwrap_err();
    assert!(rich.problem.contains("not plain text"), "{rich}");
    let first = Catalog::parse(&[("box", "nmae = \"Box\"")]).unwrap_err();
    assert_eq!(first.line, Some((1, "nmae = \"Box\"".to_owned())));
    // Something that is missing is in no line.
    let error = Catalog::parse(&[("box", "category = \"test\"")]).unwrap_err();
    assert_eq!((error.line, &*error.item), (None, "box"));
    assert!(error.problem.starts_with("\"name\" is missing"));
}

#[test]
fn a_file_with_a_wrong_ending_is_named() {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("wrong_ending");
    fs::create_dir_all(folder.join("items")).unwrap();
    fs::write(folder.join("published_ids.txt"), "").unwrap();
    for name in [".DS_Store", "._box.toml", "box.toml"] {
        fs::write(folder.join("items").join(name), "").unwrap();
    }
    let wrong = folder.join("items/lamp.toml.txt");
    let _ = fs::remove_file(&wrong);
    let files = item_files::read(&folder).unwrap();
    assert_eq!(files, [("box".to_owned(), String::new())]);
    fs::write(wrong, "").unwrap();
    let error = item_files::read(&folder).unwrap_err();
    assert_eq!(
        error,
        "the name of data/items/lamp.toml.txt must end with .toml"
    );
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
