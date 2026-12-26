use game_core::catalog::{
    AIR, Catalog, CatalogError, Color, Dig, ItemNumbers, ItemNumbersError, Look, Lumps, Material,
    Pattern, Sprinkle,
};
use game_core::inventory::Inventory;

const ITEMS: &str = include_str!("../../../data/items.toml");
const RECIPES: &str = include_str!("../../../data/recipes.toml");
const PUBLISHED_IDS: &str = include_str!("../../../data/published_ids.txt");

const NO_RECIPES: &str = "recipe = []";

/// Items text with one entry per `(id, extra fields)`.
fn items(entries: &[(&str, &str)]) -> String {
    entries
        .iter()
        .map(|(id, extra)| {
            format!(
                "[[item]]\nid = \"{id}\"\nname = \"{id}\"\ncategory = \"test\"\n\
                 texture = \"{id}\"\n{extra}\n"
            )
        })
        .collect()
}

fn recipe(output: &str, count: u32, inputs: &str) -> String {
    format!(
        "[[recipe]]\noutput = {{ item = \"{output}\", count = {count} }}\n\
         inputs = {{ {inputs} }}\n"
    )
}

fn catalog(ids: &[&str]) -> Catalog {
    let entries: Vec<_> = ids.iter().map(|id| (*id, "")).collect();
    Catalog::parse(&items(&entries), NO_RECIPES).unwrap()
}

/// Parses recipes against a raw item `mud` and a crafted item `brick`.
fn parse_recipes(recipes: &str) -> Result<Catalog, CatalogError> {
    Catalog::parse(&items(&[("mud", "raw = true"), ("brick", "")]), recipes)
}

/// Checks that the error names the item, the field and the rule.
#[track_caller]
fn assert_wrong(error: &CatalogError, item: &str, problem: &str) {
    let expected = format!("invalid item \"{item}\": {problem}");
    assert_eq!(error.to_string(), expected);
}

fn missing_ids<'a>(published: &'a str, catalog: &Catalog) -> Vec<&'a str> {
    published
        .lines()
        .filter(|id| catalog.item(id).is_none())
        .collect()
}

#[test]
fn game_data_is_valid() {
    let catalog = Catalog::parse(ITEMS, RECIPES).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(catalog.items().iter().filter(|item| item.raw).count(), 5);
}

#[test]
fn every_block_has_a_look() {
    let catalog = Catalog::parse(ITEMS, RECIPES).unwrap();
    let missing: Vec<_> = (catalog.items().iter())
        .filter(|item| (item.block.as_ref()).is_some_and(|block| block.look.is_none()))
        .map(|item| item.id.as_str())
        .collect();
    assert!(missing.is_empty(), "these blocks have no look: {missing:?}");
}

#[test]
fn every_item_has_a_material() {
    let catalog = Catalog::parse(ITEMS, RECIPES).unwrap();
    for item in catalog.items() {
        assert!(item.material.is_some(), "{} has no material", item.id);
    }
}

#[test]
fn materials_are_optional_and_from_a_fixed_list() {
    let parse = |line: &str| {
        let catalog = Catalog::parse(&items(&[("a", line)]), NO_RECIPES)?;
        Ok::<_, CatalogError>(catalog.items()[0].material)
    };
    assert_eq!(parse("").unwrap(), None);
    let names = [
        "earth", "stone", "wood", "metal", "glass", "cloth", "leaves",
    ];
    let all = names.map(|name| parse(&format!("material = \"{name}\"")).unwrap());
    assert_eq!(all, Material::ALL.map(Some));
    for wrong in ["\"jelly\"", "\"Stone\"", "1"] {
        let error = parse(&format!("material = {wrong}")).unwrap_err();
        assert!(matches!(error, CatalogError::Items(_)), "{error}");
    }
}

#[test]
fn every_crafted_item_has_a_recipe() {
    let catalog = Catalog::parse(ITEMS, RECIPES).unwrap();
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
        "these items have no recipe in data/recipes.toml: {missing:?}"
    );
}

#[test]
fn published_ids_never_disappear() {
    let catalog = Catalog::parse(ITEMS, RECIPES).unwrap();
    let missing = missing_ids(PUBLISHED_IDS, &catalog);
    assert!(
        missing.is_empty(),
        "published IDs are gone from data/items.toml; retire items instead: {missing:?}"
    );
    let unlisted: Vec<_> = catalog
        .items()
        .iter()
        .map(|item| item.id.as_str())
        .filter(|id| !PUBLISHED_IDS.lines().any(|published| published == *id))
        .collect();
    assert!(
        unlisted.is_empty(),
        "add these IDs to data/published_ids.txt: {unlisted:?}"
    );
}

#[test]
fn removed_id_is_reported_missing() {
    assert_eq!(missing_ids("a\nb\nc\n", &catalog(&["c", "a"])), ["b"]);
}

#[test]
fn parses_behaviors_and_recipes() {
    let catalog = Catalog::parse(
        &items(&[
            ("mud", "raw = true"),
            ("lamp", "block = { solid = false }\nlight = 7"),
        ]),
        &(recipe("lamp", 2, "mud = 3") + &recipe("lamp", 1, "mud = 1")),
    )
    .unwrap();

    let mud = catalog.item("mud").unwrap();
    assert!(mud.raw && mud.block.is_none() && mud.light.is_none());
    let lamp = catalog.item("lamp").unwrap();
    assert!(!lamp.raw && !lamp.block.as_ref().unwrap().solid);
    assert_eq!(lamp.light, Some(7));

    assert_eq!(catalog.recipes().len(), 2);
    let first = &catalog.recipes()[0];
    assert_eq!(first.output.count.get(), 2);
    assert_eq!(first.inputs["mud"].get(), 3);
}

fn parse_look(look: &str) -> Result<Option<Look>, CatalogError> {
    let text = items(&[("mud", &format!("block = {{ solid = true{look} }}"))]);
    let catalog = Catalog::parse(&text, NO_RECIPES)?;
    Ok(catalog.item("mud").unwrap().block.clone().unwrap().look)
}

#[test]
fn looks_are_optional_and_so_are_their_parts() {
    assert_eq!(parse_look("").unwrap(), None);
    assert_eq!(parse_look(", look = {}").unwrap(), Some(Look::default()));

    let look = parse_look(
        ", look = { pattern = \"rock\", colors = [\"#0a0B0c\"], rounding = 0.4, tufts = 1.0, \
         lumps = { count = 8, color = \"#ffffff\" }, \
         flowers = { chance = 0.5, colors = [\"#000000\", \"#010203\"] } }",
    );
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
    assert_eq!(look.unwrap(), Some(expected));
}

#[test]
fn rejects_looks_that_cannot_be_drawn() {
    let color = "\"#ffffff\"";
    let rounding = "rounding must be from 0 to 0.4";
    let count = "lumps.count must be from 1 to 8";
    for (look, problem) in [
        (
            &*format!("colors = [{color}, {color}, {color}, {color}]"),
            "colors must be at most 3",
        ),
        ("rounding = 0.41", rounding),
        ("rounding = -0.1", rounding),
        ("rounding = nan", rounding),
        ("tufts = inf", "tufts must be from 0 to 1"),
        (&format!("lumps = {{ count = 0, color = {color} }}"), count),
        (&format!("lumps = {{ count = 9, color = {color} }}"), count),
        (
            &format!("flowers = {{ chance = 1.1, colors = [{color}] }}"),
            "flowers must have a chance from 0 to 1",
        ),
        (
            "autumn = { chance = 0.1, colors = [] }",
            "autumn must have 1 to 3 colors",
        ),
    ] {
        let error = parse_look(&format!(", look = {{ {look} }}")).unwrap_err();
        assert_wrong(&error, "mud", &format!("block.look.{problem}"));
    }
    for look in [
        "pattern = \"shiny\"",
        "colors = [\"ffffff\"]",
        "colors = [\"#fffff\"]",
        "colors = [\"#+fffff\"]",
        "colors = [\"#ééé\"]",
        "lumps = { count = 300, color = \"#ffffff\" }",
        "shine = 1",
    ] {
        let error = parse_look(&format!(", look = {{ {look} }}")).unwrap_err();
        assert!(matches!(error, CatalogError::Items(_)), "{look}: {error}");
    }
}

fn dig(catalog: &Catalog, id: &str) -> Option<Dig> {
    catalog.item(id)?.block.as_ref()?.dig.clone()
}

#[test]
fn parses_digging_and_tools() {
    let catalog = Catalog::parse(
        &items(&[
            (
                "rock",
                "block = { solid = true, dig = { seconds = 600, gives = { mud = 2, pick = 1 } } }",
            ),
            ("mud", "block = { solid = true, dig = { seconds = 0.1 } }"),
            ("base", "block = { solid = true }"),
            ("pick", "tool = { speed = 1.5 }"),
        ]),
        NO_RECIPES,
    )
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
    let parse = |extra: &str| Catalog::parse(&items(&[("mud", extra)]), NO_RECIPES).unwrap_err();
    let parse_dig = |dig: &str| parse(&format!("block = {{ solid = true, dig = {{ {dig} }} }}"));
    for seconds in ["0.0", "-1.0", "600.1", "nan"] {
        let error = parse_dig(&format!("seconds = {seconds}"));
        let problem = "block.dig.seconds must be above 0 and at most 600";
        assert_wrong(&error, "mud", problem);
    }
    let error = parse_dig("seconds = 1.0, gives = { sand = 1 }");
    assert_wrong(&error, "mud", "block.dig.gives has an unknown item");
    for dig in [
        "gives = { mud = 1 }",
        "seconds = 1.0, gives = { mud = 0 }",
        "seconds = 1.0, gives = { mud = -1 }",
        "seconds = 1.0, gives = { mud = 1.5 }",
        "seconds = 1.0, speed = 1.0",
    ] {
        assert!(matches!(parse_dig(dig), CatalogError::Items(_)), "{dig}");
    }
    for speed in ["0.9", "100.1", "nan", "-inf"] {
        let error = parse(&format!("tool = {{ speed = {speed} }}"));
        assert_wrong(&error, "mud", "tool.speed must be from 1 to 100");
    }
}

#[test]
fn storages_are_blocks_with_a_limit() {
    let parse = |extra: &str| Catalog::parse(&items(&[("box", extra)]), NO_RECIPES);
    let block = "block = { solid = true }\n";
    for limit in [1, 1_000_000] {
        let catalog = parse(&format!("{block}storage = {{ limit = {limit} }}")).unwrap();
        let storage = catalog.item("box").unwrap().storage.as_ref();
        assert_eq!(storage.unwrap().limit, limit);
    }
    let error = parse("storage = { limit = 5 }").unwrap_err();
    assert_wrong(&error, "box", "storage must be a block");
    for limit in [0, 1_000_001] {
        let error = parse(&format!("{block}storage = {{ limit = {limit} }}")).unwrap_err();
        assert_wrong(&error, "box", "storage.limit must be from 1 to 1000000");
    }
    for wrong in ["{}", "{ limit = -1 }", "{ limit = 5, size = 1 }"] {
        let error = parse(&format!("{block}storage = {wrong}")).unwrap_err();
        assert!(matches!(error, CatalogError::Items(_)), "{wrong}");
    }
}

#[test]
fn doors_are_solid_blocks_and_ladders_are_not() {
    let parse = |extra: &str| Catalog::parse(&items(&[("box", extra)]), NO_RECIPES);
    let solid = "block = { solid = true }\n";
    let free = "block = { solid = false }\n";
    let door = parse(&format!("{solid}door = true")).unwrap();
    assert!(door.item("box").unwrap().door);
    let ladder = parse(&format!("{free}ladder = true")).unwrap();
    assert!(ladder.item("box").unwrap().ladder);
    let no_door = "door must be a solid block";
    let no_ladder = "ladder must be a block that is not solid";
    for (block, behavior, problem) in [
        ("", "door = true", no_door),
        ("", "ladder = true", no_ladder),
        (free, "door = true", no_door),
        (solid, "ladder = true", no_ladder),
        (solid, "door = true\nladder = true", no_ladder),
        (
            solid,
            "door = true\nstorage = { limit = 5 }",
            "door cannot be a storage",
        ),
    ] {
        let error = parse(&format!("{block}{behavior}")).unwrap_err();
        assert_wrong(&error, "box", problem);
    }
}

#[test]
fn only_solid_cubes_form_slopes() {
    let parse = |block: &str, slopes: &str| {
        let block = format!("block = {{ slopes = {{ {slopes} }}, {block} }}");
        Catalog::parse(&items(&[("box", &block)]), NO_RECIPES)
    };
    let good = "thickness = 0.5, inside = { pattern = \"planks\" }";
    let catalog = parse("solid = true", good).unwrap();
    let block = catalog.item("box").unwrap().block.as_ref().unwrap();
    assert_eq!(block.slopes.as_ref().unwrap().thickness, 0.5);
    assert!(parse("solid = true, look = { pattern = \"brick\" }", good).is_ok());
    let check = |block: &str, slopes: &str, problem: &str| {
        let error = parse(block, slopes).unwrap_err();
        assert_wrong(&error, "box", &format!("block.slopes{problem}"));
    };
    check("solid = false", good, " must be on a solid block");
    for pattern in ["leaves", "plant", "glass", "door", "ladder"] {
        let look = format!("solid = true, look = {{ pattern = \"{pattern}\" }}");
        check(&look, good, " must be on a block that looks like a cube");
        let inside = good.replace("planks", pattern);
        let problem = ".inside.pattern must look like a cube";
        check("solid = true", &inside, problem);
    }
    let inside = good.replace("pattern = \"planks\"", "rounding = 0.5");
    let problem = ".inside.rounding must be from 0 to 0.4";
    check("solid = true", &inside, problem);
    for thickness in ["0.0", "1.1", "nan"] {
        let slopes = good.replace("0.5", thickness);
        check("solid = true", &slopes, ".thickness must be from 0.1 to 1");
    }
}

#[test]
fn only_deposits_and_the_bottom_of_the_world_cannot_be_dug() {
    let catalog = Catalog::parse(ITEMS, RECIPES).unwrap();
    for item in catalog.items().iter().filter(|item| item.block.is_some()) {
        let is_fixed = item.id.ends_with("_deposit") || item.id == "bedrock";
        assert_eq!(dig(&catalog, &item.id).is_none(), is_fixed, "{}", item.id);
    }
}

#[test]
fn nobody_can_get_the_bottom_of_the_world() {
    let catalog = Catalog::parse(ITEMS, RECIPES).unwrap();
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
    let catalog = Catalog::parse(ITEMS, RECIPES).unwrap();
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
fn rejects_unknown_items_in_recipes() {
    for text in [recipe("brick", 1, "sand = 1"), recipe("sand", 1, "mud = 1")] {
        let error = parse_recipes(&text).unwrap_err();
        assert!(matches!(error, CatalogError::UnknownItem { item, .. } if item == "sand"));
    }
}

#[test]
fn rejects_duplicate_ids() {
    let error = Catalog::parse(&items(&[("mud", ""), ("mud", "")]), NO_RECIPES).unwrap_err();
    assert!(matches!(error, CatalogError::DuplicateItem(id) if id == "mud"));
}

#[test]
fn rejects_zero_counts() {
    for text in [recipe("brick", 0, "mud = 1"), recipe("brick", 1, "mud = 0")] {
        let error = parse_recipes(&text).unwrap_err();
        assert!(matches!(error, CatalogError::Recipes(_)));
    }
}

#[test]
fn rejects_recipes_without_inputs() {
    let error = parse_recipes(&recipe("brick", 1, "")).unwrap_err();
    assert!(matches!(error, CatalogError::NoInputs { output } if output == "brick"));
}

#[test]
fn rejects_inputs_that_are_not_raw() {
    let error = parse_recipes(&recipe("brick", 1, "brick = 1")).unwrap_err();
    assert!(matches!(error, CatalogError::InputNotRaw { input, .. } if input == "brick"));
}

#[test]
fn light_reaches_1_to_15_blocks() {
    let parse =
        |light: i32| Catalog::parse(&items(&[("lamp", &format!("light = {light}"))]), NO_RECIPES);
    for light in [1, 12, 15] {
        let lamp = parse(light).unwrap().item("lamp").unwrap().light;
        assert_eq!(lamp.map(i32::from), Some(light));
    }
    for light in [0, 16, 255] {
        let error = parse(light).unwrap_err();
        assert_wrong(&error, "lamp", "light must be from 1 to 15");
    }
}

#[test]
fn rejects_unknown_fields() {
    for extra in ["lihgt = 3", "block = { solid = true, light = 3 }"] {
        let error = Catalog::parse(&items(&[("mud", extra)]), NO_RECIPES).unwrap_err();
        assert!(matches!(error, CatalogError::Items(_)));
    }
    let text = recipe("brick", 1, "mud = 1") + "time = 3\n";
    assert!(matches!(
        parse_recipes(&text).unwrap_err(),
        CatalogError::Recipes(_)
    ));
}

#[test]
fn retired_item_stays_valid_but_cannot_be_crafted() {
    let catalog = Catalog::parse(
        &items(&[
            ("mud", "raw = true"),
            ("old", "retired = true"),
            ("new", ""),
        ]),
        &(recipe("old", 1, "mud = 1") + &recipe("new", 1, "mud = 1")),
    )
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
