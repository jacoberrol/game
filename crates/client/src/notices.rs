//! What to tell the player for a short time: what was picked up, and why a block was not dug.

use std::time::{Duration, Instant};

use game_core::inventory::Inventory;

/// How long something is shown after it last changed, and how long it then takes to fade.
const SHOWN: Duration = Duration::from_secs(2);
const FADING: Duration = Duration::from_millis(400);

#[derive(Default)]
pub struct Notices {
    /// In the order they were first picked up.
    gained: Vec<Gained>,
    /// Why a block was last not dug, and when.
    refusal: Option<(Refusal, Instant)>,
}

struct Gained {
    /// The item ID.
    item: String,
    count: u32,
    at: Instant,
}

/// Why the server did not let the player have a block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The player cannot carry what it gives.
    Full,
    /// This item stores something.
    NotEmpty { item: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice<'a> {
    Gained { item: &'a str, count: u32 },
    Refused(&'a Refusal),
}

impl Notices {
    /// The player carries something else now. Only what there is more of is told, and not what
    /// `is_expected`. The same item adds up while it is still shown.
    pub fn carries(
        &mut self,
        before: &Inventory,
        after: &Inventory,
        is_expected: impl Fn(&str) -> bool,
        now: Instant,
    ) {
        self.gained.retain(|gained| strength(gained.at, now) > 0.0);
        for (item, count) in after.counts() {
            let more = count.saturating_sub(before.count(item));
            if more == 0 || is_expected(item) {
                continue;
            }
            match self.gained.iter_mut().find(|gained| gained.item == item) {
                Some(gained) => {
                    gained.count = gained.count.saturating_add(more);
                    gained.at = now;
                }
                None => self.gained.push(Gained {
                    item: item.to_owned(),
                    count: more,
                    at: now,
                }),
            }
        }
    }

    /// A block was not dug.
    pub fn refused(&mut self, why: Refusal, now: Instant) {
        self.refusal = Some((why, now));
    }

    pub fn shows_full(&self, now: Instant) -> bool {
        (self.refusal.as_ref())
            .is_some_and(|(why, at)| *why == Refusal::Full && strength(*at, now) > 0.0)
    }

    /// What to show, and how strongly, from 0 to 1.
    pub fn shown(&self, now: Instant) -> impl Iterator<Item = (Notice<'_>, f32)> {
        let gained = self.gained.iter().map(|Gained { item, count, at }| {
            let count = *count;
            (Notice::Gained { item, count }, *at)
        });
        let refusal = self.refusal.as_ref();
        let refusal = refusal.map(|(why, at)| (Notice::Refused(why), *at));
        (gained.chain(refusal))
            .map(move |(notice, at)| (notice, strength(at, now)))
            .filter(|(_, strength)| *strength > 0.0)
    }
}

fn strength(at: Instant, now: Instant) -> f32 {
    let fading = now.saturating_duration_since(at).saturating_sub(SHOWN);
    1.0 - (fading.as_secs_f32() / FADING.as_secs_f32()).min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bag(items: &[(&str, u32)]) -> Inventory {
        let items = items.iter().map(|&(id, count)| (id.to_owned(), count));
        Inventory::with_items(u32::MAX, items).unwrap()
    }

    fn gained(item: &str, count: u32) -> Notice<'_> {
        Notice::Gained { item, count }
    }

    #[test]
    fn the_same_item_adds_up_until_two_seconds_after_the_last() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs_f32(seconds);
        let mut notices = Notices::default();
        let mut carry = |before: &[_], after: &[_], seconds| {
            notices.carries(&bag(before), &bag(after), |_| false, at(seconds));
        };
        carry(&[("coal", 5)], &[("coal", 7)], 0.0);
        carry(&[("coal", 7)], &[("coal", 9), ("ore", 1)], 1.5);
        // Less of something is nothing to tell.
        carry(&[("coal", 9), ("ore", 1)], &[("coal", 1), ("ore", 1)], 1.6);

        let shown = |notices: &Notices, seconds| {
            let shown = notices.shown(at(seconds));
            shown
                .map(|(notice, strength)| (format!("{notice:?}"), strength))
                .collect::<Vec<_>>()
        };
        let both = [gained("coal", 4), gained("ore", 1)].map(|notice| format!("{notice:?}"));
        for seconds in [1.6, 3.4] {
            let all = both.clone().map(|notice| (notice, 1.0));
            assert_eq!(shown(&notices, seconds), all, "{seconds}");
        }
        let fading = shown(&notices, 3.7);
        assert_eq!(fading.len(), 2);
        assert!(fading.iter().all(|(_, part)| (0.4..0.6).contains(part)));
        assert_eq!(shown(&notices, 4.0), []);

        // Later, it starts again.
        notices.carries(&bag(&[]), &bag(&[("coal", 1)]), |_| false, at(5.0));
        let again = vec![(format!("{:?}", gained("coal", 1)), 1.0)];
        assert_eq!(shown(&notices, 5.0), again);
    }

    #[test]
    fn what_is_crafted_is_not_told() {
        let now = Instant::now();
        let mut notices = Notices::default();
        let after = bag(&[("planks", 4), ("dirt", 1)]);
        notices.carries(&bag(&[]), &after, |item| item == "planks", now);
        assert_eq!(
            notices.shown(now).collect::<Vec<_>>(),
            [(gained("dirt", 1), 1.0)]
        );
    }
}
