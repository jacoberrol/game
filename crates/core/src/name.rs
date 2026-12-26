//! What players can be called.

/// Longest name in characters.
const MAX_LENGTH: usize = 24;

/// Letters without any strokes, which look like a space or like nothing.
const BLANK_LETTERS: [char; 4] = ['\u{115f}', '\u{1160}', '\u{3164}', '\u{ffa0}'];

/// Checks a name, which has no spaces around it, or says what is wrong.
pub fn check(name: &str) -> Result<(), String> {
    if !(1..=MAX_LENGTH).contains(&name.chars().count()) {
        return Err(format!("the name must have 1 to {MAX_LENGTH} characters"));
    }
    if name.contains(char::is_control) {
        return Err("the name must not have control characters".to_owned());
    }
    Ok(())
}

/// Whether a new account can have a name that [`check`] accepts. Everything in it can be seen.
/// Accounts for names from before can have others.
pub fn is_clear(name: &str) -> bool {
    name.chars().all(|c| {
        c.is_alphanumeric() && !BLANK_LETTERS.contains(&c)
            || matches!(c, ' ' | '-' | '_' | '\'' | '.')
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_names_have_only_what_can_be_seen() {
        for name in [
            "Ann",
            "Zo\u{eb} O'Neil-2",
            "a_b.c",
            "\u{410}\u{43d}\u{43d}\u{430}",
        ] {
            assert!(is_clear(name), "{name}");
        }
        for unseen in [
            '\u{200b}',
            '\u{200d}',
            '\u{202e}',
            '\u{ad}',
            '\u{a0}',
            '\u{feff}',
            '\u{2800}',
            '\u{3164}',
            '\u{e0041}',
            '\u{fe0f}',
            '\t',
            '!',
        ] {
            assert!(!is_clear(&format!("An{unseen}n")), "{unseen:?}");
        }
    }
}
