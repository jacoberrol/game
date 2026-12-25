//! How each player looks. It is put together from the parts and colors in `data/people.toml`
//! and follows from the player's name, so that everyone sees the same person each time.

use std::collections::HashMap;
use std::sync::LazyLock;

use game_core::catalog::Color;
use game_core::random::Random;
use serde::Deserialize;

/// Everything that people can look like.
pub static PEOPLE: LazyLock<People> = LazyLock::new(|| {
    People::parse(include_str!("../../../data/people.toml")).expect("data/people.toml is valid")
});

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct People {
    skin: Vec<Color>,
    hair: Hair,
    #[serde(rename = "top")]
    tops: Vec<Garment<TopKind>>,
    #[serde(rename = "extra")]
    extras: Vec<Garment<ExtraKind>>,
    extra_chance: f32,
    trousers: Vec<Color>,
    boots: Vec<Color>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Hair {
    styles: Vec<HairStyle>,
    colors: Vec<Color>,
}

/// How one person looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Look {
    pub(crate) skin: Color,
    pub hair: HairStyle,
    pub hair_color: Color,
    pub top: Garment<TopKind>,
    pub(crate) extra: Option<Garment<ExtraKind>>,
    pub(crate) trousers: Color,
    pub(crate) boots: Color,
    /// Any numbers, for small differences in how people stand.
    pub(crate) bearing: [u8; 4],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Garment<Kind> {
    pub(crate) kind: Kind,
    pub color: Color,
    pub(crate) accent: Color,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HairStyle {
    /// Very short all over.
    Crop,
    SidePart,
    Tousled,
    Bob,
    Long,
    Ponytail,
    Bun,
    Braid,
    Curls,
    /// A ball of tight curls.
    Round,
    Locs,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TopKind {
    Sweater,
    StripedSweater,
    RollNeck,
    Shirt,
    RainJacket,
    Coat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtraKind {
    Scarf,
    KnitHat,
    FlatCap,
}

impl People {
    fn parse(text: &str) -> Result<Self, String> {
        let people: Self = toml::from_str(text).map_err(|error| error.to_string())?;
        let counts = [
            people.skin.len(),
            people.hair.styles.len(),
            people.hair.colors.len(),
            people.tops.len(),
            people.extras.len(),
            people.trousers.len(),
            people.boots.len(),
        ];
        if counts.contains(&0) {
            return Err("every list needs at least one entry".to_owned());
        }
        if !(0.0..=1.0).contains(&people.extra_chance) {
            return Err("extra_chance must be from 0 to 1".to_owned());
        }
        Ok(people)
    }

    /// The look of a player, given the names of all players in the world by ID. `None` if the
    /// name is not known yet.
    pub fn look(&self, id: u32, names: &HashMap<u32, String>) -> Option<Look> {
        let name = names.get(&id)?;
        let is_first = !names.iter().any(|(other, n)| *other < id && n == name);
        Some(if is_first {
            self.look_of(name)
        } else {
            // Names have no control characters, so this is never the name of someone else.
            self.look_of(&format!("{name}\n{id}"))
        })
    }

    /// The look that follows from a name alone.
    pub fn look_of(&self, name: &str) -> Look {
        let mut random = Random::from_text(name);
        Look {
            skin: random.pick(&self.skin),
            hair: random.pick(&self.hair.styles),
            hair_color: random.pick(&self.hair.colors),
            top: random.pick(&self.tops),
            extra: {
                let extra = random.pick(&self.extras);
                (random.fraction() < self.extra_chance).then_some(extra)
            },
            trousers: random.pick(&self.trousers),
            boots: random.pick(&self.boots),
            bearing: std::array::from_fn(|_| (random.fraction() * 256.0) as u8),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn looks(count: u32) -> impl Iterator<Item = Look> {
        (0..count).map(|number| PEOPLE.look_of(&format!("Name {number}")))
    }

    #[test]
    fn twenty_people_are_easy_to_tell_apart() {
        const GROUPS: usize = 500;
        let looks: Vec<_> = looks(20 * GROUPS as u32).collect();
        let distinct = looks.chunks(20).filter(|group| {
            let seen: HashSet<_> = (group.iter())
                .map(|look| (look.top.color.0, look.hair, look.hair_color, look.extra))
                .collect();
            seen.len() == group.len()
        });
        let distinct = distinct.count();
        assert!(distinct * 100 >= GROUPS * 95, "{distinct} of {GROUPS}");
    }

    #[test]
    fn skin_is_equally_likely_whatever_else_someone_has() {
        const COUNT: u32 = 200_000;
        let looks: Vec<_> = looks(COUNT).collect();
        let check = |what: &str, has: &dyn Fn(&Look) -> bool| {
            let with: Vec<_> = looks.iter().filter(|look| has(look)).collect();
            for skin in &PEOPLE.skin {
                let count = with.iter().filter(|look| look.skin == *skin).count();
                let part = count as f32 / with.len() as f32 * PEOPLE.skin.len() as f32;
                assert!((part - 1.0).abs() < 0.12, "{what}: {skin:?} {part}");
            }
        };
        check("anyone", &|_| true);
        for style in &PEOPLE.hair.styles {
            check("hair", &|look| look.hair == *style);
        }
        for color in &PEOPLE.hair.colors {
            check("hair color", &|look| look.hair_color == *color);
        }
        for top in &PEOPLE.tops {
            check("top", &|look| look.top == *top);
        }
        for extra in &PEOPLE.extras {
            check("extra", &|look| look.extra == Some(*extra));
        }
        for color in &PEOPLE.trousers {
            check("trousers", &|look| look.trousers == *color);
        }
        // Hair and tops do not belong together either.
        for style in &PEOPLE.hair.styles {
            let with = looks.iter().filter(|look| look.hair == *style);
            let coats = with.clone().filter(|look| look.top.kind == TopKind::Coat);
            let part = coats.count() as f32 / with.count() as f32;
            let kinds = PEOPLE.tops.iter().filter(|top| top.kind == TopKind::Coat);
            let expected = kinds.count() as f32 / PEOPLE.tops.len() as f32;
            assert!((part / expected - 1.0).abs() < 0.12, "{style:?} {part}");
        }
    }

    #[test]
    fn a_look_follows_from_the_name_and_not_from_the_id() {
        let named = |names: &[(u32, &str)]| -> HashMap<u32, String> {
            (names.iter())
                .map(|(id, name)| (*id, (*name).to_owned()))
                .collect()
        };
        let before = named(&[(3, "Fern"), (4, "Rowan")]);
        let after = named(&[(9, "Fern"), (12, "Fern"), (15, "Fern")]);

        let look = PEOPLE.look(3, &before);
        assert!(look.is_some());
        assert_eq!(PEOPLE.look(9, &after), look);
        // Others with the same name can be told apart.
        let [second, third] = [12, 15].map(|id| PEOPLE.look(id, &after));
        assert!(second != look && third != look && second != third);
        assert_eq!(PEOPLE.look(5, &before), None);
    }

    #[test]
    fn mistakes_in_the_data_are_found() {
        let text = include_str!("../../../data/people.toml");
        assert!(People::parse(text).is_ok());
        for (from, to) in [
            ("extra_chance = 0.6", "extra_chance = 1.6"),
            ("\"crop\"", "\"wig\""),
            ("[hair]", "[hair]\nlength = 1"),
        ] {
            assert!(text.contains(from), "{from}");
            assert!(People::parse(&text.replacen(from, to, 1)).is_err(), "{to}");
        }
    }
}
