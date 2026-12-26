//! Who may join, by invite codes and tokens. The world file holds only their hashes.

use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use game_core::name;
use ring::digest::{SHA256, digest};
use ring::rand::{SecureRandom, SystemRandom};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

use crate::saving::{Error, open_beside};
use crate::{broken_rule, log, refusal};

/// What codes and tokens are made of: 32 characters, without I, O, 0 and 1.
const LETTERS: &[u8; 32] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
/// Each letter holds 5 random bits, so a code has 100 and a token 260.
const CODE_LETTERS: usize = 20;
const TOKEN_LETTERS: usize = 52;
/// Letters between two dashes of a code.
const GROUP: usize = 5;

const CODE_LIFE_DAYS: i64 = 7;

/// Wrong codes from everyone together in a minute, before no code is tried any more. Also how many
/// failures are logged in a minute.
const FAILURES_PER_MINUTE: u32 = 20;

/// The accounts and invite codes of a world, over a connection of its own. Works also while a
/// server uses the world.
pub struct Logins {
    connection: Connection,
    wrong_codes: Failures,
    logged: Failures,
}

/// A line in the list of all codes.
pub struct Invite {
    pub number: i64,
    /// The date and time in UTC.
    pub made: String,
    /// The player that the code is for, unless it is for a new one.
    pub name: Option<String>,
    /// `open`, `used`, `expired` or `taken back`.
    pub state: String,
}

/// A player who may join.
pub(crate) struct Login {
    /// Never changes, and belongs to nobody else.
    pub account: i64,
    pub name: String,
    /// Empty, unless the player just got it for a code.
    pub token: String,
}

/// Why someone cannot join.
enum Failure {
    NoLogin,
    WrongToken,
    WrongCode,
    TooManyCodes,
    TakenName,
    OtherName,
    UnclearName,
    Broken(Error),
}

impl<E: Into<Error>> From<E> for Failure {
    fn from(error: E) -> Self {
        Self::Broken(error.into())
    }
}

/// Counts what happens in a minute.
struct Failures {
    since: Instant,
    count: u32,
}

impl Failures {
    fn new() -> Self {
        Self {
            since: Instant::now(),
            count: 0,
        }
    }

    fn are_too_many(&mut self) -> bool {
        if self.since.elapsed() >= Duration::from_secs(60) {
            *self = Self::new();
        }
        self.count >= FAILURES_PER_MINUTE
    }
}

impl Logins {
    /// Opens the world at `path`, which must exist in the newest format.
    pub fn open(path: &Path) -> Result<Self, Error> {
        let connection = open_beside(path)
            .map_err(|error| format!("cannot open the world {}: {error}", path.display()))?;
        Ok(Self {
            connection,
            wrong_codes: Failures::new(),
            logged: Failures::new(),
        })
    }

    /// Makes a code that works once, for a new player or the existing one with this name. It
    /// cannot be shown again.
    pub fn invite(&mut self, name: Option<&str>) -> Result<String, Error> {
        let code = secret(CODE_LETTERS)?;
        let transaction = begin(&mut self.connection)?;
        if let Some(name) = name
            && !names(&transaction)?.iter().any(|known| known == name)
        {
            return Err(format!(
                "nobody named {name:?} has played in this world. Write the name exactly, or leave \
                 it out to invite a new player"
            )
            .into());
        }
        let sql = "INSERT INTO invites (code, name, made) VALUES (?, ?, ?)";
        transaction.execute(sql, params![hash(&code), name, now()])?;
        transaction.commit()?;
        let groups: Vec<_> = (code.as_bytes().chunks(GROUP))
            .map(String::from_utf8_lossy)
            .collect();
        Ok(groups.join("-"))
    }

    /// All codes that were ever made, oldest first.
    pub fn invites(&self) -> Result<Vec<Invite>, Error> {
        let sql = "SELECT number, strftime('%Y-%m-%d %H:%M', made, 'unixepoch'), name,
                iif(state = 'open' AND made <= ?, 'expired', state)
             FROM invites ORDER BY number";
        let invites = (self.connection.prepare(sql)?)
            .query_map([newest_expired()], |row| {
                Ok(Invite {
                    number: row.get(0)?,
                    made: row.get(1)?,
                    name: row.get(2)?,
                    state: row.get(3)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(invites)
    }

    /// Makes an open code useless.
    pub fn take_back(&mut self, number: i64) -> Result<(), Error> {
        let sql = "UPDATE invites SET state = 'taken back' WHERE number = ? AND state = 'open'";
        match self.connection.execute(sql, [number])? {
            0 => Err(format!("there is no open code with number {number}").into()),
            _ => Ok(()),
        }
    }

    /// Finds out who wants to join, or why they cannot. `name` counts only with a code.
    pub(crate) fn check(
        &mut self,
        name: String,
        code: &str,
        token: &str,
    ) -> Result<Login, CloseFrame> {
        let result = match (token, code) {
            ("", "") => Err(Failure::NoLogin),
            ("", code) => self.redeem(name, code),
            (token, _) => self.find(token),
        };
        result.map_err(|failure| {
            // A close frame has room for 123 bytes.
            let (happened, answer) = match failure {
                Failure::NoLogin => {
                    return broken_rule(
                        "this server needs an invite code. Ask its owner for one, and join with --invite",
                    );
                }
                Failure::TakenName => {
                    return broken_rule(
                        "this name is taken. Choose another one with --name. The invite code still works",
                    );
                }
                Failure::OtherName => {
                    return broken_rule(
                        "this invite code is only for the name that its owner chose. Join with that --name",
                    );
                }
                Failure::UnclearName => {
                    return broken_rule(
                        "a new name has only letters, digits, spaces and - _ ' . The invite code still works",
                    );
                }
                Failure::WrongToken => (
                    "wrong token".to_owned(),
                    broken_rule(
                        "your login does not work any more. Ask the owner for an invite code for your name",
                    ),
                ),
                Failure::WrongCode => {
                    self.wrong_codes.count += 1;
                    let answer = "this invite code does not work: it is wrong, used or too old. Ask for a new one";
                    ("wrong invite code".to_owned(), broken_rule(answer))
                }
                Failure::TooManyCodes => (
                    "too many wrong invite codes, so none is tried".to_owned(),
                    refusal(CloseCode::Again, "too many wrong invite codes, wait a minute"),
                ),
                Failure::Broken(error) => (
                    format!("cannot use the world file: {error}"),
                    refusal(CloseCode::Error, "the server cannot check logins now"),
                ),
            };
            if !self.logged.are_too_many() {
                self.logged.count += 1;
                log(format!("a player could not join: {happened}"));
            }
            answer
        })
    }

    fn find(&self, token: &str) -> Result<Login, Failure> {
        let sql = "SELECT number, name FROM accounts WHERE token = ?";
        let account = (self.connection.prepare_cached(sql)?)
            .query_row([hash(token)], |row| {
                Ok(Login {
                    account: row.get(0)?,
                    name: row.get(1)?,
                    token: String::new(),
                })
            })
            .optional()?;
        account.ok_or(Failure::WrongToken)
    }

    /// Uses up a code. The new token is on the disk when this returns.
    fn redeem(&mut self, name: String, code: &str) -> Result<Login, Failure> {
        if self.wrong_codes.are_too_many() {
            return Err(Failure::TooManyCodes);
        }
        let code: String = code.chars().filter(char::is_ascii_alphanumeric).collect();
        let code = hash(&code.to_ascii_uppercase());
        let token = secret(TOKEN_LETTERS)?;

        // Changes nothing unless it gets to the commit.
        let transaction = begin(&mut self.connection)?;
        let sql = "SELECT number, name FROM invites WHERE code = ? AND state = 'open' AND made > ?";
        let invite: Option<(i64, Option<String>)> = transaction
            .query_row(sql, params![code, newest_expired()], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .optional()?;
        let (invite, owner) = invite.ok_or(Failure::WrongCode)?;
        match owner {
            Some(owner) if owner != name => return Err(Failure::OtherName),
            Some(_) => {}
            // Whoever has things in the world is in `players`, also without an account.
            None if !name::is_clear(&name) => return Err(Failure::UnclearName),
            None => {
                let wanted = name.to_lowercase();
                if (names(&transaction)?.iter()).any(|known| known.to_lowercase() == wanted) {
                    return Err(Failure::TakenName);
                }
            }
        }
        transaction.execute(
            "UPDATE invites SET state = 'used' WHERE number = ?",
            [invite],
        )?;
        let account = transaction.query_row(
            "INSERT INTO accounts (name, token) VALUES (?, ?)
             ON CONFLICT (name) DO UPDATE SET token = excluded.token RETURNING number",
            params![name, hash(&token)],
            |row| row.get(0),
        )?;
        transaction.commit()?;
        Ok(Login {
            account,
            name,
            token,
        })
    }
}

/// Starts to write, once the server is not writing.
fn begin(connection: &mut Connection) -> rusqlite::Result<Transaction<'_>> {
    connection.transaction_with_behavior(TransactionBehavior::Immediate)
}

/// Everyone who has an account or anything in the world.
fn names(connection: &Connection) -> rusqlite::Result<Vec<String>> {
    (connection.prepare("SELECT name FROM accounts UNION SELECT name FROM players")?)
        .query_map([], |row| row.get(0))?
        .collect()
}

fn hash(secret: &str) -> Vec<u8> {
    digest(&SHA256, secret.as_bytes()).as_ref().to_vec()
}

/// Random letters that nobody can guess.
fn secret(letters: usize) -> Result<String, Error> {
    let mut bytes = vec![0; letters];
    (SystemRandom::new().fill(&mut bytes)).map_err(|_| "the system gives no random numbers")?;
    let letters = bytes.iter().map(|byte| LETTERS[usize::from(byte % 32)]);
    Ok(letters.map(char::from).collect())
}

/// Seconds since 1970.
fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_secs().cast_signed())
}

/// When the newest codes were made that are too old now.
fn newest_expired() -> i64 {
    now() - CODE_LIFE_DAYS * 24 * 60 * 60
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use tempfile::TempDir;

    use super::*;

    const VERSION_5: &str = include_str!("../tests/worlds/version-5.sql");

    /// Has the players Ann, without an account, and Ben, with the token `TOKENOFBEN`.
    fn world() -> (TempDir, PathBuf) {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("world.db");
        let file = Connection::open(&path).unwrap();
        file.execute_batch(VERSION_5).unwrap();
        (folder, path)
    }

    /// The account and token that a code gives, or the reason why there is none.
    fn redeem(logins: &mut Logins, name: &str, code: &str) -> Result<(i64, String), String> {
        match logins.check(name.to_owned(), code, "") {
            Ok(login) => {
                assert_eq!(login.name, name);
                Ok((login.account, login.token))
            }
            Err(refused) => Err(refused.reason.to_string()),
        }
    }

    fn owner(logins: &mut Logins, token: &str) -> Option<(i64, String)> {
        let login = logins.check("Somebody".to_owned(), "", token).ok()?;
        assert_eq!(login.token, "");
        Some((login.account, login.name))
    }

    #[test]
    fn a_code_gives_one_player_a_token() {
        let (_folder, path) = world();
        let mut logins = Logins::open(&path).unwrap();
        let code = logins.invite(None).unwrap();
        assert_eq!(code.split('-').map(str::len).collect::<Vec<_>>(), [5; 4]);

        let typed = format!(" {} ", code.to_lowercase().replace('-', " "));
        let (account, token) = redeem(&mut logins, "Cid", &typed).unwrap();

        assert_eq!(token.len(), 52);
        assert_eq!(owner(&mut logins, &token), Some((account, "Cid".into())));
        assert_eq!(owner(&mut logins, "TOKENOFBEN"), Some((7, "Ben".into())));
        assert_eq!(owner(&mut logins, &token[1..]), None);
        assert!(redeem(&mut logins, "Dan", &code).is_err());
    }

    #[test]
    fn a_code_redeemed_twice_at_once_works_once() {
        let (_folder, path) = world();
        for _ in 0..10 {
            let code = Logins::open(&path).unwrap().invite(None).unwrap();
            let number = Logins::open(&path).unwrap().invites().unwrap().len();
            let worked = std::thread::scope(|scope| {
                let threads = ["a", "b", "c"].map(|name| {
                    let (path, code) = (&path, &code);
                    scope.spawn(move || {
                        let mut logins = Logins::open(path).unwrap();
                        redeem(&mut logins, &format!("{name}{number}"), code).is_ok()
                    })
                });
                threads.map(|thread| thread.join().unwrap())
            });
            assert_eq!(worked.iter().filter(|worked| **worked).count(), 1);
        }
    }

    #[test]
    fn all_bad_codes_get_the_same_answer_and_then_none_is_tried_for_a_minute() {
        let (_folder, path) = world();
        let mut logins = Logins::open(&path).unwrap();
        let good = logins.invite(None).unwrap();
        let old = logins.invite(None).unwrap();
        let sql = "UPDATE invites SET made = made - 7 * 24 * 60 * 60 WHERE number = 5";
        logins.connection.execute(sql, []).unwrap();
        let states: Vec<_> = logins.invites().unwrap();
        let states: Vec<_> = states.iter().map(|invite| invite.state.as_str()).collect();
        assert_eq!(states, ["used", "open", "taken back", "open", "expired"]);
        logins.take_back(2).unwrap();
        for ended in [1, 2, 9] {
            assert!(logins.take_back(ended).is_err());
        }

        let codes = ["unknown", "USED", "OPEN", "BACK", &old, "-"];
        let answers = codes.map(|code| redeem(&mut logins, "Cid", code).unwrap_err());
        assert!(answers[0].contains("does not work"), "{}", answers[0]);
        assert!(answers.iter().all(|answer| *answer == answers[0]));

        for _ in codes.len()..FAILURES_PER_MINUTE as usize {
            assert_eq!(redeem(&mut logins, "Cid", "wrong"), Err(answers[0].clone()));
        }
        let refused = logins.check("Cid".to_owned(), &good, "").err().unwrap();
        assert_eq!(refused.code, CloseCode::Again);
        assert!(owner(&mut logins, "TOKENOFBEN").is_some());
        logins.wrong_codes.since -= Duration::from_secs(60);
        redeem(&mut logins, "Cid", &good).unwrap();
    }

    #[test]
    fn a_name_that_exists_needs_a_code_of_its_own() {
        let (_folder, path) = world();
        let mut logins = Logins::open(&path).unwrap();
        let code = logins.invite(None).unwrap();
        // Ann has only things in the world, and Ben also an account.
        for name in ["Ann", "ANN", "Ben", "ben"] {
            let refused = redeem(&mut logins, name, &code).unwrap_err();
            assert!(refused.contains("taken"), "{refused}");
        }
        let refused = redeem(&mut logins, "A\u{200b}nn", &code).unwrap_err();
        assert!(refused.contains("only letters"), "{refused}");
        redeem(&mut logins, "\u{c9}mile", &code).unwrap();
        let code = logins.invite(None).unwrap();
        assert!(redeem(&mut logins, "\u{e9}mile", &code).is_err());

        assert!(logins.invite(Some("ann")).is_err());
        // Names from before stay valid.
        let old = "UPDATE players SET name = 'Ann!' WHERE name = 'Ann'";
        logins.connection.execute(old, []).unwrap();
        for (name, account) in [("Ann!", 9), ("Ben", 7)] {
            let code = logins.invite(Some(name)).unwrap();
            let refused = redeem(&mut logins, "Cid", &code).unwrap_err();
            assert!(refused.contains("only for the name"), "{refused}");
            let (number, token) = redeem(&mut logins, name, &code).unwrap();
            assert_eq!(number, account);
            assert_eq!(owner(&mut logins, &token), Some((account, name.into())));
        }
        // The new token replaced it.
        assert_eq!(owner(&mut logins, "TOKENOFBEN"), None);
    }

    #[test]
    fn a_failed_write_gives_no_token_and_keeps_the_code() {
        let (_folder, path) = world();
        let mut logins = Logins::open(&path).unwrap();
        let code = logins.invite(None).unwrap();
        let fill_disk = "CREATE TRIGGER full BEFORE INSERT ON accounts
            BEGIN SELECT RAISE(ABORT, 'the disk is full'); END";
        logins.connection.execute_batch(fill_disk).unwrap();
        let refused = logins.check("Cid".to_owned(), &code, "").err().unwrap();
        assert_eq!(refused.code, CloseCode::Error);

        let sql = "DROP TRIGGER full";
        logins.connection.execute_batch(sql).unwrap();
        redeem(&mut logins, "Cid", &code).unwrap();
    }

    #[test]
    fn another_format_is_refused_and_not_changed() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("world.db");
        assert!(Logins::open(&path).is_err() && !path.exists());
        for version in [4, 6] {
            let sql = format!("{VERSION_5}; PRAGMA user_version = {version};");
            let path = folder.path().join(version.to_string());
            (Connection::open(&path).unwrap())
                .execute_batch(&sql)
                .unwrap();
            let before = std::fs::read(&path).unwrap();
            let error = Logins::open(&path).err().unwrap().to_string();
            assert!(error.contains("format"), "{error}");
            assert!(std::fs::read(&path).unwrap() == before);
        }
    }
}
