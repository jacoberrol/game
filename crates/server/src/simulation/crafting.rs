//! Making items from others.

use std::num::NonZeroU32;

use game_proto::Craft;

use super::Simulation;

impl Simulation {
    pub(super) fn craft(&mut self, index: usize, Craft { recipe, times }: Craft) {
        let recipe = usize::try_from(recipe)
            .ok()
            .and_then(|recipe| self.catalog.recipes().get(recipe));
        let (Some(recipe), Some(times)) = (recipe, NonZeroU32::new(times)) else {
            return;
        };
        let player = &mut self.players[index];
        if (player.inventory.craft(&self.catalog, recipe, times)).is_ok() {
            player.inventory_changed();
        }
    }
}

#[cfg(test)]
mod tests {
    use game_proto::Input;
    use game_proto::input::Action;
    use tempfile::TempDir;

    use super::*;
    use crate::simulation::STEPS_PER_SAVE;
    use crate::simulation::tests::game::*;
    use crate::{CatalogText, Config};

    #[test]
    fn crafting_takes_the_inputs_and_gives_the_output_and_is_told_and_saved() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("world.db");
        let mut game = Game::open(&path);
        let (mut ann, ben) = (game.join("Ann"), game.join("Ben"));
        for client in [&ann, &ben] {
            game.give(client, &[("ore", 9), ("coal", 5), ("wood", 1)]);
        }
        // What was given is told now, and not together with what is made.
        game.simulation.step();
        let made = [("coal", 1), ("metal_block", 8), ("ore", 1), ("wood", 1)];
        let made = made.map(|(id, count)| (id.to_owned(), count));

        // Also where nothing is in reach.
        let action = game.craft("metal_block", 2);
        ann.send(Input {
            action,
            ..NORTH_EAST
        });
        game.simulation.step();

        assert_eq!(game.carried(&ann), made);
        ann.read();
        let number = u32::from(game.number("metal_block"));
        assert_eq!(ann.inventory[&number], 8);
        assert_eq!(game.carried(&ben).len(), 3);
        assert_eq!(game.carried(&ben)[1], ("ore".to_owned(), 9));
        // A save starts at most this much later.
        (0..=STEPS_PER_SAVE).for_each(|_| game.simulation.step());
        game.wait_until_saved();
        game.kill();
        let mut game = Game::open(&path);
        let ann = game.join("Ann");
        assert_eq!(game.carried(&ann), made);
    }

    #[test]
    fn crafts_that_are_not_allowed_change_nothing() {
        let mut catalog = CatalogText::default();
        catalog.items += "[[item]]\nid = \"old\"\nname = \"\"\ncategory = \"\"\ntexture = \"\"\n\
                          retired = true\n";
        catalog.recipes += "[[recipe]]\noutput = { item = \"old\", count = 1 }\n\
                            inputs = { wood = 1 }\n";
        let mut game = Game::with(Config {
            catalog,
            ..Config::default()
        });
        let mut client = game.join("Ann");
        let recipes = game.simulation.catalog.recipes().len() as u32;
        let craft = |recipe, times| Some(Action::Craft(Craft { recipe, times }));
        let plain = [("wood", 5), ("stone", 7)];
        // Planks need room for three more items each time.
        let full = [("wood", 5), ("dirt", 993)];
        let tries = [
            (&plain[..], game.craft("planks", 0)),
            (&plain, game.craft("planks", 6)),
            (&plain, game.craft("stone_brick", 2)),
            (&plain, game.craft("glass", 1)),
            (&plain, game.craft("old", 1)),
            // In 32 bits, these would cost nothing or make few.
            (&plain, game.craft("stone_brick", 1 << 30)),
            (&plain, game.craft("planks", 1 << 30)),
            (&plain, game.craft("planks", u32::MAX)),
            (&plain, craft(recipes, 1)),
            (&plain, craft(1 << 16, 1)),
            (&plain, craft(u32::MAX, 1)),
            (&full, game.craft("planks", 1)),
            (&full, game.craft("planks", 5)),
        ];
        for (index, (items, action)) in tries.into_iter().enumerate() {
            game.give(&client, items);
            let before = game.carried(&client);
            for _ in 0..3 {
                client.send(Input { action, ..DOWN });
                game.simulation.step();
            }
            assert_eq!(game.carried(&client), before, "{index}");
            client.read();
        }
        // The player is still connected, and what is allowed works.
        game.give(&client, &full[..1]);
        let action = game.craft("planks", 5);
        client.send(Input { action, ..DOWN });
        game.simulation.step();
        assert_eq!(game.carried(&client), [("planks".to_owned(), 20)]);
    }
}
