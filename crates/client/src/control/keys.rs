//! What each key does.

use winit::keyboard::KeyCode;

use crate::screens::page::PageKeys;

/// What to do when a key is pressed or let go.
#[derive(Debug, PartialEq)]
pub enum KeyUse {
    Nothing,
    Open(PageKeys),
    ClosePage,
    FreeMouse,
    /// Hides or shows the small map.
    Map,
    Sound,
    Fly,
    SkipTime,
    /// A place in the bar.
    Choose(usize),
    /// For [`Controls::key`](super::Controls::key).
    Move,
}

/// `open` is `None` if there is no page.
pub fn use_of(key: KeyCode, pressed: bool, open: Option<PageKeys>, captured: bool) -> KeyUse {
    if let Some(open) = open {
        // Everything else is for the page itself.
        return match (key, open) {
            _ if !pressed => KeyUse::Nothing,
            (KeyCode::Escape, _) => KeyUse::ClosePage,
            _ if page_of(key) == Some(open) => KeyUse::ClosePage,
            (KeyCode::KeyM, PageKeys::Land) => KeyUse::ClosePage,
            (_, PageKeys::Inventory) => place_of(key).map_or(KeyUse::Nothing, KeyUse::Choose),
            _ => KeyUse::Nothing,
        };
    }
    match key {
        // Letting go of the key that closed the page must not free the mouse again.
        _ if !pressed => KeyUse::Move,
        KeyCode::Escape => KeyUse::FreeMouse,
        KeyCode::KeyM => KeyUse::Map,
        KeyCode::KeyN => KeyUse::Sound,
        KeyCode::KeyF => KeyUse::Fly,
        KeyCode::KeyT => KeyUse::SkipTime,
        _ => (page_of(key).map(KeyUse::Open))
            .or(place_of(key).filter(|_| captured).map(KeyUse::Choose))
            .unwrap_or(KeyUse::Move),
    }
}

/// The page that a key opens and closes.
fn page_of(key: KeyCode) -> Option<PageKeys> {
    match key {
        KeyCode::KeyE => Some(PageKeys::Other),
        KeyCode::KeyI => Some(PageKeys::Inventory),
        KeyCode::KeyL => Some(PageKeys::Land),
        _ => None,
    }
}

/// The place in the bar that a number key chooses.
fn place_of(key: KeyCode) -> Option<usize> {
    use KeyCode::*;
    let keys = [
        Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9, Digit0,
    ];
    keys.iter().position(|number| *number == key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_do_nothing_else_while_a_page_is_open() {
        use KeyCode::*;
        let all = [
            Escape, KeyE, KeyF, KeyM, KeyW, Space, Digit1, Digit0, KeyT, KeyI, KeyL, KeyN,
        ];
        let uses = |open: Option<PageKeys>, pressed| {
            let use_of = |key| use_of(key, pressed, open, open.is_none());
            (all.map(use_of).into_iter())
                .zip(all)
                .filter(|(what, _)| *what != KeyUse::Nothing)
                .collect::<Vec<_>>()
        };
        let closes = |key| (KeyUse::ClosePage, key);
        // Such as the i and the numbers of a name.
        assert_eq!(uses(Some(PageKeys::Typing), true), [closes(Escape)]);
        let other = uses(Some(PageKeys::Other), true);
        assert_eq!(other, [closes(Escape), closes(KeyE)]);
        let choose = |place, key| (KeyUse::Choose(place), key);
        assert_eq!(
            uses(Some(PageKeys::Inventory), true),
            [
                closes(Escape),
                choose(0, Digit1),
                choose(9, Digit0),
                closes(KeyI)
            ]
        );
        let land = uses(Some(PageKeys::Land), true);
        assert_eq!(land, [closes(Escape), closes(KeyM), closes(KeyL)]);
        for open in [
            PageKeys::Typing,
            PageKeys::Inventory,
            PageKeys::Land,
            PageKeys::Other,
        ] {
            assert_eq!(uses(Some(open), false), []);
        }

        let closed = uses(None, true);
        assert_eq!(closed[1], (KeyUse::Open(PageKeys::Other), KeyE));
        assert_eq!(closed[3], (KeyUse::Map, KeyM));
        assert_eq!(closed[11], (KeyUse::Sound, KeyN));
        assert_eq!(closed[7], (KeyUse::Choose(9), Digit0));
        assert_eq!(closed[8], (KeyUse::SkipTime, KeyT));
        assert_eq!(closed[9], (KeyUse::Open(PageKeys::Inventory), KeyI));
        assert_eq!(closed[10], (KeyUse::Open(PageKeys::Land), KeyL));
        // Otherwise, letting go of Escape after closing the menu would free the mouse.
        assert!((uses(None, false).iter()).all(|(what, _)| *what == KeyUse::Move));
    }
}
