//! Tells the player why the game stops: in the terminal, or in a window if there is none. On Windows,
//! nobody who opens the game with a double click has a terminal.

use std::any::Any;

/// Shows an error that stops the game.
pub fn error(text: &str) {
    #[cfg(not(windows))]
    eprintln!("{text}");
    #[cfg(windows)]
    if windows::print(&std::io::stderr(), text).is_err() {
        windows::show(
            &crate::screens::start_page::sentence(text),
            rfd::MessageLevel::Error,
        );
    }
}

/// The error for a mistake in the game, from what `catch_unwind` returns.
pub fn mistake(panic: &(dyn Any + Send)) -> String {
    let text = panic.downcast_ref::<&str>().copied();
    let text = text.or_else(|| panic.downcast_ref().map(String::as_str));
    let text = text.unwrap_or("nothing more is known");
    format!("The game stopped because of a mistake in it. ({text})")
}

/// Ends the program with what is wrong with the options, or with the answer to `--help` or
/// `--version`.
pub fn exit(answer: &clap::Error) -> ! {
    #[cfg(windows)]
    {
        let text = answer.to_string();
        let (printed, level) = if answer.use_stderr() {
            let printed = windows::print(&std::io::stderr(), &text);
            (printed, rfd::MessageLevel::Error)
        } else {
            let printed = windows::print(&std::io::stdout(), &text);
            (printed, rfd::MessageLevel::Info)
        };
        if printed.is_err() {
            windows::show(&text, level);
        }
        std::process::exit(answer.exit_code())
    }
    #[cfg(not(windows))]
    answer.exit()
}

#[cfg(windows)]
mod windows {
    use std::fs::File;
    use std::io::{self, Write};
    use std::os::windows::io::AsHandle;

    /// Unlike `println` and `eprintln`, this fails if nobody can read it.
    pub fn print(stream: &impl AsHandle, text: &str) -> io::Result<()> {
        let stream = stream.as_handle().try_clone_to_owned()?;
        File::from(stream).write_all(format!("{}\n", text.trim_end()).as_bytes())
    }

    /// Waits until the player closes the window.
    pub fn show(text: &str, level: rfd::MessageLevel) {
        let window = rfd::MessageDialog::new().set_title("Game");
        window.set_level(level).set_description(text).show();
    }
}
