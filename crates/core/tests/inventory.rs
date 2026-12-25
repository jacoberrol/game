use std::collections::BTreeMap;
use std::num::NonZeroU32;

use game_core::building::Settings;
use game_core::catalog::{Catalog, Dig, ItemCounts, Recipe, RecipeOutput};
use game_core::inventory::{Inventory, InventoryError};

const ITEMS: &str = include_str!("../../../data/items.toml");
const RECIPES: &str = include_str!("../../../data/recipes.toml");
const BUILDING: &str = include_str!("../../../data/building.toml");

fn counts(items: &[(&str, u32)]) -> ItemCounts {
    let count = |count| NonZeroU32::new(count).unwrap();
    (items.iter())
        .map(|&(id, n)| (id.to_owned(), count(n)))
        .collect()
}

fn inventory(limit: u32, items: &[(&str, u32)]) -> Inventory {
    let mut inventory = Inventory::new(limit);
    inventory.add(&counts(items)).unwrap();
    inventory
}

const ONCE: NonZeroU32 = NonZeroU32::MIN;

fn times(times: u32) -> NonZeroU32 {
    NonZeroU32::new(times).unwrap()
}

fn missing(item: &str) -> Result<(), InventoryError> {
    Err(InventoryError::Missing { item: item.into() })
}

fn recipe(inputs: &[(&str, u32)], output: &str, count: u32) -> Recipe {
    Recipe {
        output: RecipeOutput {
            item: output.into(),
            count: NonZeroU32::new(count).unwrap(),
        },
        inputs: counts(inputs),
    }
}

/// Items with these IDs and extra fields, without recipes.
fn catalog(items: &[(&str, &str)]) -> Catalog {
    let text: String = (items.iter())
        .map(|(id, extra)| {
            format!(
                "[[item]]\nid = \"{id}\"\nname = \"\"\ncategory = \"\"\ntexture = \"\"\n{extra}\n"
            )
        })
        .collect();
    Catalog::parse(&text, "recipe = []").unwrap()
}

#[test]
fn adds_and_takes_everything_or_nothing() {
    let mut bag = inventory(10, &[("a", 4), ("b", 3)]);
    assert_eq!((bag.count("a"), bag.count("c"), bag.total()), (4, 0, 7));

    let before = bag.clone();
    assert_eq!(
        bag.add(&counts(&[("a", 2), ("c", 2)])),
        Err(InventoryError::Full)
    );
    assert_eq!(bag.take(&counts(&[("a", 1), ("b", 4)])), missing("b"));
    assert_eq!(bag.take(&counts(&[("c", 1)])), missing("c"));
    assert_eq!(bag, before);

    bag.add(&counts(&[("a", 1), ("c", 2)])).unwrap();
    bag.take(&counts(&[("a", 2), ("b", 3)])).unwrap();
    assert_eq!(bag.counts().collect::<Vec<_>>(), [("a", 3), ("c", 2)]);
    assert_eq!(bag.total(), 5);
}

#[test]
fn moves_everything_or_nothing_between_two() {
    let mut bag = inventory(10, &[("a", 6), ("b", 2)]);
    let mut chest = inventory(5, &[("a", 1)]);
    assert_eq!((bag.room(), chest.room()), (2, 4));

    let before = (bag.clone(), chest.clone());
    for (item, count, error) in [
        ("a", 5, Err(InventoryError::Full)),
        ("a", 7, missing("a")),
        ("a", u32::MAX, missing("a")),
        ("b", 3, missing("b")),
        ("c", 1, missing("c")),
    ] {
        assert_eq!(bag.move_to(&mut chest, item, times(count)), error);
        assert_eq!((&bag, &chest), (&before.0, &before.1), "{item} {count}");
    }

    bag.move_to(&mut chest, "a", times(4)).unwrap();
    assert_eq!(bag.counts().collect::<Vec<_>>(), [("a", 2), ("b", 2)]);
    assert_eq!(chest.counts().collect::<Vec<_>>(), [("a", 5)]);
    assert_eq!((bag.total(), chest.total(), chest.room()), (4, 5, 0));
    // The last ones too.
    chest.move_to(&mut bag, "a", times(5)).unwrap();
    assert_eq!(chest, Inventory::new(5));
}

#[test]
fn a_lower_limit_keeps_everything() {
    let mut chest = inventory(10, &[("a", 8)]).with_limit(5);
    assert_eq!((chest.total(), chest.limit(), chest.room()), (8, 5, 0));
    let mut bag = inventory(10, &[("a", 1)]);
    let full = Err(InventoryError::Full);
    assert_eq!(bag.move_to(&mut chest, "a", ONCE), full);
    chest.move_to(&mut bag, "a", times(4)).unwrap();
    bag.move_to(&mut chest, "a", ONCE).unwrap();
    assert_eq!((chest.total(), bag.total()), (5, 4));
}

#[test]
fn counts_never_overflow() {
    let mut bag = inventory(u32::MAX, &[("a", u32::MAX - 1)]);
    let before = bag.clone();
    for item in ["a", "b"] {
        assert_eq!(bag.add(&counts(&[(item, 2)])), Err(InventoryError::Full));
        let all = counts(&[(item, u32::MAX)]);
        assert_eq!(bag.add(&all), Err(InventoryError::Full));
        assert_eq!(bag.take(&all), missing(item));
    }
    assert_eq!(bag, before);
}

#[test]
fn crafts_in_one_step_from_any_items() {
    let catalog = catalog(&[("mud", "raw = true"), ("brick", ""), ("wall", "")]);
    let wall = recipe(&[("brick", 2), ("mud", 1)], "wall", 3);

    // Taking the inputs makes just enough room.
    let mut bag = inventory(10, &[("brick", 2), ("mud", 8)]);
    bag.craft(&catalog, &wall, ONCE).unwrap();
    assert_eq!(bag.counts().collect::<Vec<_>>(), [("mud", 7), ("wall", 3)]);

    let before = bag.clone();
    assert_eq!(bag.craft(&catalog, &wall, ONCE), missing("brick"));
    let big = recipe(&[("mud", 1)], "wall", 2);
    assert_eq!(bag.craft(&catalog, &big, ONCE), Err(InventoryError::Full));
    assert_eq!(bag, before);

    // An item can be both input and output.
    let more = recipe(&[("wall", 2)], "wall", 1);
    bag.craft(&catalog, &more, ONCE).unwrap();
    assert_eq!(bag.count("wall"), 2);
}

#[test]
fn crafts_several_times_at_once_or_not_at_all() {
    let catalog = catalog(&[("mud", "raw = true"), ("clay", "raw = true"), ("wall", "")]);
    let wall = recipe(&[("mud", 2), ("clay", 1)], "wall", 5);
    let mut bag = inventory(20, &[("mud", 7), ("clay", 9)]);
    let before = bag.clone();
    // Enough for three times, but with room for only two.
    assert_eq!(bag.most_crafts(&catalog, &wall), NonZeroU32::new(2));
    assert_eq!(
        bag.craft(&catalog, &wall, times(3)),
        Err(InventoryError::Full)
    );
    assert_eq!(bag.craft(&catalog, &wall, times(4)), missing("mud"));
    assert_eq!(bag, before);

    bag.craft(&catalog, &wall, times(2)).unwrap();
    let left = [("clay", 7), ("mud", 3), ("wall", 10)];
    assert_eq!(bag.counts().collect::<Vec<_>>(), left);
    assert_eq!(bag.total(), 20);
}

#[test]
fn crafting_very_often_never_overflows() {
    let catalog = catalog(&[("mud", "raw = true"), ("wall", "")]);
    // Times 2^30, one side of each is 0 in 32 bits, and times 2^30 + 1, it is 4.
    let costly = recipe(&[("mud", 4)], "wall", 1);
    let plenty = recipe(&[("mud", 1)], "wall", 4);
    let all = recipe(&[("mud", 1)], "wall", 1);
    let mut bag = inventory(u32::MAX, &[("mud", u32::MAX - 1)]);
    let before = bag.clone();
    for many in [1 << 30, (1 << 30) + 1, u32::MAX] {
        let result = bag.craft(&catalog, &costly, times(many));
        assert_eq!(result, missing("mud"), "{many}");
        let result = bag.craft(&catalog, &plenty, times(many));
        assert_eq!(result, Err(InventoryError::Full), "{many}");
    }
    assert_eq!(bag.craft(&catalog, &all, times(u32::MAX)), missing("mud"));
    assert_eq!(bag, before);
    bag.craft(&catalog, &all, times(u32::MAX - 1)).unwrap();
    let made = [("wall", u32::MAX - 1)];
    assert_eq!(bag.counts().collect::<Vec<_>>(), made);
}

#[test]
fn the_most_crafts_are_those_that_work() {
    let catalog = catalog(&[
        ("a", "raw = true"),
        ("b", "raw = true"),
        ("new", ""),
        ("old", "retired = true"),
    ]);
    for (inputs, output, count) in [
        (vec![("a", 1)], "new", 4),
        (vec![("a", 4)], "new", 4),
        (vec![("a", 3), ("b", 2)], "new", 1),
        (vec![("a", 2), ("b", 1)], "new", 5),
        (vec![("a", 2)], "a", 3),
        (vec![("a", 1)], "old", 1),
    ] {
        let recipe = recipe(&inputs, output, count);
        for (a, b, limit) in (0..14)
            .flat_map(|a| (0..6).map(move |b| (a, b)))
            .flat_map(|(a, b)| [3, 10, 19, 40].map(|limit| (a, b, limit)))
        {
            // Some start above the limit.
            let items = [("a", a), ("b", b)].map(|(id, count)| (id.to_owned(), count));
            let bag = Inventory::with_items(limit, items).unwrap();
            let works = |&many: &u32| bag.clone().craft(&catalog, &recipe, times(many)).is_ok();
            let most = (1..100).rev().find(works).and_then(NonZeroU32::new);
            let found = bag.most_crafts(&catalog, &recipe);
            assert_eq!(found, most, "{a} {b} of {limit}: {recipe:?}");
        }
    }
}

#[test]
fn retired_and_unknown_items_cannot_be_crafted() {
    let catalog = catalog(&[("mud", ""), ("old", "retired = true"), ("new", "")]);
    let mut bag = inventory(10, &[("mud", 1), ("old", 1)]);
    let before = bag.clone();
    for output in ["old", "unknown"] {
        let result = bag.craft(&catalog, &recipe(&[("mud", 1)], output, 1), ONCE);
        assert_eq!(result, Err(InventoryError::NotCraftable));
    }
    assert_eq!(bag, before);
    // Those that exist still work.
    bag.craft(&catalog, &recipe(&[("old", 1)], "new", 1), ONCE)
        .unwrap();
    assert_eq!(bag.count("new"), 1);
}

#[test]
fn only_the_fastest_tool_counts() {
    let catalog = catalog(&[
        (
            "mud",
            "block = { solid = true, dig = { seconds = 3.0, gives = { mud = 1 } } }",
        ),
        ("slow", "tool = { speed = 2.0 }"),
        ("fast", "tool = { speed = 4.0 }"),
    ]);
    let block = catalog.item("mud").unwrap().block.as_ref().unwrap();
    let dig = block.dig.as_ref().unwrap();
    for (items, seconds) in [
        (vec![("mud", 5), ("gone", 1)], 3.0),
        (vec![("slow", 3)], 1.5),
        (vec![("slow", 1), ("fast", 2), ("mud", 1)], 0.75),
    ] {
        assert_eq!(inventory(10, &items).dig_seconds(&catalog, dig), seconds);
    }
}

#[test]
fn random_actions_never_create_or_lose_items() {
    let catalog = Catalog::parse(ITEMS, RECIPES).unwrap();
    let limit = Settings::parse(BUILDING).unwrap().carry_limit();
    let digs: Vec<_> = (catalog.items().iter())
        .filter_map(|item| item.block.as_ref()?.dig.as_ref())
        .collect();
    let mut random = 1_u32;
    let mut below = |limit: usize| {
        random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (random >> 16) as usize % limit
    };

    let mut bag = Inventory::new(limit);
    let mut expected: BTreeMap<String, i64> = BTreeMap::new();
    let (mut crafted, mut full, mut short) = (0, 0, 0);
    for _ in 0..100_000 {
        let item = &catalog.items()[below(catalog.items().len())].id;
        let some = counts(&[(item, below(40) as u32 + 1)]);
        let nothing = ItemCounts::new();
        let action = below(8);
        let recipe = &catalog.recipes()[below(catalog.recipes().len())];
        let many = times([1, 1, 2, 5, 60][below(5)]);
        let inputs: Vec<_> = (recipe.inputs.iter())
            .map(|(id, count)| (id.as_str(), count.get() * many.get()))
            .collect();
        let inputs = counts(&inputs);
        let output = &recipe.output;
        let output = counts(&[(&output.item, output.count.get() * many.get())]);
        let (result, taken, added) = match action {
            0 => (bag.take(&some), &some, &nothing),
            1..=2 => (bag.add(&some), &nothing, &some),
            3..=4 => {
                let gives = &digs[below(digs.len())].gives;
                (bag.add(gives), &nothing, gives)
            }
            _ => (bag.craft(&catalog, recipe, many), &inputs, &output),
        };

        let mut after = expected.clone();
        for (items, sign) in [(taken, -1), (added, 1)] {
            for (id, count) in items {
                *after.entry(id.clone()).or_default() += sign * i64::from(count.get());
            }
        }
        after.retain(|_, count| *count != 0);
        let is_short = after.values().any(|&count| count < 0);
        let is_full = after.values().sum::<i64>() > i64::from(limit);
        match result {
            Ok(()) => {
                assert!(!is_short && !is_full);
                expected = after;
                crafted += u32::from(action > 4);
            }
            Err(InventoryError::Missing { .. }) => {
                assert!(is_short);
                short += 1;
            }
            Err(InventoryError::Full) => {
                assert!(is_full && !is_short);
                full += 1;
            }
            Err(InventoryError::NotCraftable) => panic!("no recipe is for a retired item"),
        }
        let actual: BTreeMap<_, _> = (bag.counts())
            .map(|(id, count)| (id.to_owned(), i64::from(count)))
            .collect();
        assert_eq!(actual, expected);
        assert_eq!(i64::from(bag.total()), expected.values().sum::<i64>());
    }
    assert!(
        crafted > 100 && full > 100 && short > 100,
        "{crafted} {full} {short}"
    );
}

#[test]
fn a_loaded_inventory_above_the_limit_keeps_everything_and_takes_nothing_new() {
    let items = [("a", 8), ("gone", 4), ("none", 0)].map(|(id, count)| (id.to_owned(), count));
    let mut bag = Inventory::with_items(10, items).unwrap();
    assert_eq!(bag.counts().collect::<Vec<_>>(), [("a", 8), ("gone", 4)]);
    assert_eq!(bag.total(), 12);

    assert_eq!(bag.add(&counts(&[("a", 1)])), Err(InventoryError::Full));
    // Leaves give nothing, which always fits.
    bag.add(&ItemCounts::new()).unwrap();
    bag.take(&counts(&[("a", 2)])).unwrap();
    assert_eq!(bag.add(&counts(&[("a", 1)])), Err(InventoryError::Full));
    bag.take(&counts(&[("gone", 1)])).unwrap();
    bag.add(&counts(&[("a", 1)])).unwrap();
    assert_eq!((bag.count("a"), bag.count("gone")), (7, 3));

    let too_many = [("a", u32::MAX), ("b", 1)].map(|(id, count)| (id.to_owned(), count));
    assert_eq!(Inventory::with_items(10, too_many), None);
}

#[test]
fn digging_takes_whole_steps() {
    let catalog = catalog(&[("fast", "tool = { speed = 3.0 }")]);
    let steps = |seconds, items: &[(&str, u32)]| {
        let gives = ItemCounts::new();
        inventory(10, items).dig_steps(&catalog, &Dig { seconds, gives })
    };
    for (seconds, by_hand, with_tool) in [(0.5, 10, 4), (0.3, 6, 2), (3.0, 60, 20), (1e-9, 1, 1)] {
        assert_eq!(steps(seconds, &[]), by_hand, "{seconds}");
        assert_eq!(steps(seconds, &[("fast", 1)]), with_tool, "{seconds}");
    }
}

#[test]
fn an_endless_inventory_has_all_but_retired_items_and_never_changes() {
    let items = ITEMS.replace("id = \"planks\"", "retired = true\nid = \"planks\"");
    let catalog = Catalog::parse(&items, RECIPES).unwrap();
    let mut bag = Inventory::endless(&catalog);
    let before = bag.clone();
    let kinds = (catalog.items().iter()).filter(|item| !item.retired);
    assert_eq!(bag.counts().count(), kinds.count());
    assert_eq!(bag.room(), Inventory::ENDLESS);

    bag.take(&counts(&[("wood", 5000), ("storage", 1)]))
        .unwrap();
    bag.add(&counts(&[("wood", u32::MAX), ("planks", 3)]))
        .unwrap();
    assert_eq!(bag.take(&counts(&[("planks", 1)])), missing("planks"));
    for recipe in catalog.recipes() {
        let is_retired = recipe.output.item == "planks";
        let most = (!is_retired).then_some(ONCE);
        assert_eq!(bag.most_crafts(&catalog, recipe), most);
        assert_eq!(bag.craft(&catalog, recipe, times(9)).is_ok(), !is_retired);
    }
    assert_eq!(bag, before);

    // With the best tool.
    let dig = Dig {
        seconds: 3.0,
        gives: ItemCounts::new(),
    };
    assert_eq!(bag.dig_seconds(&catalog, &dig), 1.0);
}
