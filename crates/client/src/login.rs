//! How the player joins a server with logins. The token for each server is in a file of its own that
//! only this user can read.

use std::error::Error;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

use game_core::random;
use tokio_tungstenite::tungstenite::http::Uri;

use crate::game::bar;

/// What to join with. It has no `Debug`, because all of it is secret.
pub enum Login {
    /// The server lets everyone in, or says why not.
    None,
    Token(String),
    Code {
        code: String,
        store: Store,
    },
}

/// The file for the token of one server.
pub struct Store {
    path: PathBuf,
    /// Written into the file, in case two servers get the same path.
    server: String,
}

impl Store {
    pub fn new(folder: &Path, url: &str) -> Self {
        let uri: Uri = url.parse().unwrap_or_default();
        // With the scheme, so that a token from an encrypted connection never goes over another.
        let server = format!(
            "{}://{}{}",
            uri.scheme_str().unwrap_or_default(),
            uri.authority().map_or("", |host| host.as_str()),
            uri.path()
        )
        .to_lowercase();
        let path = folder.join(format!("{:016x}.txt", random::hash(&server)));
        Self { path, server }
    }

    /// The name and token of the player, if there are any.
    pub fn read(&self) -> io::Result<Option<(String, String)>> {
        let text = match fs::read_to_string(&self.path) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            text => text?,
        };
        let mut lines = text.lines();
        if lines.next() != Some(self.server.as_str()) {
            return Ok(None);
        }
        let (name, token) = (lines.next(), lines.next());
        Ok(name
            .zip(token)
            .map(|(name, token)| (name.into(), token.into())))
    }

    /// Replaces the file at once, so that it is never half written, and only once it is on the disk.
    pub fn write(&self, name: &str, token: &str) -> io::Result<()> {
        let (mut file, new) = self.create()?;
        write!(file, "{}\n{name}\n{token}\n", self.server)?;
        file.sync_all()?;
        fs::rename(new, &self.path)
    }

    /// Checks that a login can be kept. A code works only once, so this comes first.
    pub fn check(&self) -> io::Result<()> {
        let (_, new) = self.create()?;
        fs::remove_file(new)
    }

    /// Makes an empty file beside the real one, which nobody else can read from the start.
    fn create(&self) -> io::Result<(File, PathBuf)> {
        if let Some(folder) = self.path.parent() {
            fs::create_dir_all(folder)?;
        }
        let new = self.path.with_extension("new");
        // One that is left over could be readable for others.
        match fs::remove_file(&new) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        Ok((options.open(&new)?, new))
    }
}

/// Finds out how to join `url`, and the name to join with. With `invite`, asks for a code in the
/// terminal.
pub fn choose(
    url: &str,
    name: Option<String>,
    invite: bool,
) -> Result<(String, Login), Box<dyn Error>> {
    let folder = bar::folder().ok_or("The system does not say where to keep a login")?;
    choose_from(
        Store::new(&folder.join("logins"), url),
        name,
        invite,
        || {
            print!("Invite code for {url}: ");
            io::stdout().flush()?;
            let mut code = String::new();
            io::stdin().read_line(&mut code)?;
            Ok(code)
        },
    )
}

fn choose_from(
    store: Store,
    name: Option<String>,
    invite: bool,
    ask: impl FnOnce() -> io::Result<String>,
) -> Result<(String, Login), Box<dyn Error>> {
    let path = store.path.display();
    let known =
        (store.read()).map_err(|error| format!("cannot read your login in {path}: {error}"))?;
    // As the server does.
    let name = name.map(|name| name.trim().to_owned());
    if invite {
        let name = name.ok_or("Choose a name for the invite code with --name")?;
        if let Some((known, _)) = known
            && known != name
        {
            return Err(format!(
                "You are {known} on this server, and would lose that. To join as {name} from now \
                 on, first move this file away: {path}"
            )
            .into());
        }
        (store.check()).map_err(|error| format!("cannot keep a login beside {path}: {error}"))?;
        let code = ask()?.trim().to_owned();
        if code.is_empty() {
            return Err("No invite code was given".into());
        }
        return Ok((name, Login::Code { code, store }));
    }
    match (known, name) {
        (Some((known, token)), name) if name.as_ref().is_none_or(|name| *name == known) => {
            Ok((known, Login::Token(token)))
        }
        (Some((known, _)), Some(name)) => {
            eprintln!("You have a login as {known} on this server. {name} joins without it");
            Ok((name, Login::None))
        }
        (_, name) => Ok((name.unwrap_or(crate::DEFAULT_NAME.to_owned()), Login::None)),
    }
}

#[cfg(test)]
pub mod tests {
    use tempfile::TempDir;

    use super::*;

    const URL: &str = "wss://example.com/play";

    /// What the player joins with, as text.
    fn choose(folder: &Path, url: &str, name: Option<&str>, code: Option<&str>) -> String {
        let store = Store::new(folder, url);
        let name = name.map(str::to_owned);
        let ask = || Ok(format!("{}\n", code.unwrap()));
        match choose_from(store, name, code.is_some(), ask) {
            Ok((name, Login::None)) => name,
            Ok((name, Login::Token(token))) => format!("{name} token {token}"),
            Ok((name, Login::Code { code, .. })) => format!("{name} code {code}"),
            Err(error) => error.to_string(),
        }
    }

    #[test]
    fn a_login_is_used_only_for_its_server_and_name() {
        let folder = TempDir::new().unwrap();
        let folder = &folder.path().join("new folder");
        assert_eq!(choose(folder, URL, None, None), "Player");
        assert_eq!(
            choose(folder, URL, Some(" Ann "), Some("A-B")),
            "Ann code A-B"
        );
        assert!(choose(folder, URL, None, Some("A-B")).contains("--name"));
        assert!(choose(folder, URL, Some("Ann"), Some(" ")).contains("No invite code"));

        let store = Store::new(folder, URL);
        store.write("Ann", "SECRET").unwrap();
        for (url, name) in [
            (URL, None),
            (URL, Some("Ann")),
            ("WSS://Example.com/play", None),
        ] {
            assert_eq!(choose(folder, url, name, None), "Ann token SECRET");
        }
        assert_eq!(choose(folder, URL, Some("Ben"), None), "Ben");
        for other in [
            "ws://example.com/play",
            "wss://example.com:444/play",
            "wss://example.org/play",
        ] {
            assert_eq!(choose(folder, other, None, None), "Player");
        }

        // A new code can replace a lost login, but not one of somebody else.
        assert_eq!(choose(folder, URL, Some("Ann"), Some("C")), "Ann code C");
        let refused = choose(folder, URL, Some("Ben"), Some("C"));
        assert!(refused.contains("You are Ann"), "{refused}");
        assert!(!refused.contains("SECRET"));

        // Another server that got the same file by chance.
        let other = Store {
            path: store.path.clone(),
            server: "wss://example.org/play".to_owned(),
        };
        assert_eq!(other.read().unwrap(), None);
    }

    #[cfg(unix)]
    #[test]
    fn nobody_else_can_read_the_file() {
        use std::os::unix::fs::PermissionsExt;

        let folder = TempDir::new().unwrap();
        let store = Store::new(folder.path(), URL);
        // Left over, and readable for everyone.
        fs::write(store.path.with_extension("new"), "old").unwrap();
        for token in ["ONE", "TWO"] {
            store.write("Ann", token).unwrap();
            let mode = fs::metadata(&store.path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
            let login = store.read().unwrap().unwrap();
            assert_eq!(login, ("Ann".to_owned(), token.to_owned()));
        }
        let (_file, new) = store.create().unwrap();
        let mode = fs::metadata(new).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
