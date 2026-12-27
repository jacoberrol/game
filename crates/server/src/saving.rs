//! Keeps a world in one SQLite file. `docs/architecture.md` describes the format.
//!
//! Only public so that `tests/kill.rs` can save without a whole game.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fmt;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::hash::Hash;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

use game_core::catalog::{Catalog, ItemNumbers, built_in_items};
use game_core::chunk::Chunk;
use game_core::inventory::Inventory;
use game_core::plots::{Estate, Plots};
use game_core::position::{BlockPos, ChunkPos, PlotPos};
use rusqlite::config::DbConfig;
use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, params};

use crate::world::GENERATOR_THREADS;
use crate::{ItemFiles, log, simulation};

pub type Error = Box<dyn std::error::Error + Send + Sync>;

/// The step at position `n` turns version `n` of the format into version `n + 1`, and version 0
/// is an empty file. Never change a step that was released; add a new one.
const MIGRATIONS: &[&str] = &[
    "
    CREATE TABLE world (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        seed INTEGER NOT NULL
    ) STRICT;
    CREATE TABLE items (
        number INTEGER PRIMARY KEY,
        id TEXT NOT NULL UNIQUE
    ) STRICT;
    CREATE TABLE chunks (
        x INTEGER NOT NULL,
        z INTEGER NOT NULL,
        y INTEGER NOT NULL,
        blocks BLOB NOT NULL,
        PRIMARY KEY (x, z, y)
    ) STRICT;
    CREATE TABLE players (
        name TEXT NOT NULL PRIMARY KEY,
        x REAL NOT NULL,
        y REAL NOT NULL,
        z REAL NOT NULL,
        yaw REAL NOT NULL,
        pitch REAL NOT NULL
    ) STRICT;
",
    "
    CREATE TABLE inventories (
        player TEXT NOT NULL,
        item INTEGER NOT NULL,
        count INTEGER NOT NULL CHECK (count > 0),
        PRIMARY KEY (player, item)
    ) STRICT, WITHOUT ROWID;
",
    "
    CREATE TABLE storages (
        x INTEGER NOT NULL,
        y INTEGER NOT NULL,
        z INTEGER NOT NULL,
        item INTEGER NOT NULL,
        count INTEGER NOT NULL CHECK (count > 0),
        PRIMARY KEY (x, y, z, item)
    ) STRICT, WITHOUT ROWID;
",
    // The tables stay. Blocks can now say how they were placed, which older games would take for
    // unknown blocks, so they must refuse the file.
    "",
    // Codes and tokens are SHA-256 hashes. `made` counts seconds since 1970. `name` is the player
    // that the code is for, or nothing if it is for a new one.
    "
    CREATE TABLE accounts (
        number INTEGER PRIMARY KEY,
        name TEXT NOT NULL UNIQUE,
        token BLOB NOT NULL UNIQUE
    ) STRICT;
    CREATE TABLE invites (
        number INTEGER PRIMARY KEY,
        code BLOB NOT NULL UNIQUE,
        name TEXT,
        made INTEGER NOT NULL,
        state TEXT NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'used', 'taken back'))
    ) STRICT;
",
    // Positions count plots. `home` is 1 for the home plot of the owner. `owner` and `player` are
    // names of players, and `player` may change all land of `owner`.
    "
    CREATE TABLE plots (
        x INTEGER NOT NULL,
        z INTEGER NOT NULL,
        owner TEXT NOT NULL,
        home INTEGER NOT NULL CHECK (home IN (0, 1)),
        PRIMARY KEY (x, z)
    ) STRICT, WITHOUT ROWID;
    CREATE TABLE allowed (
        owner TEXT NOT NULL,
        player TEXT NOT NULL,
        PRIMARY KEY (owner, player)
    ) STRICT, WITHOUT ROWID;
",
    // `steps` counts the steps of the simulation since the world was made. A tree is one that was
    // cut, by the lowest block of its trunk, and grows back at step `due`.
    "
    ALTER TABLE world ADD COLUMN steps INTEGER NOT NULL DEFAULT 0;
    CREATE TABLE cut_trees (
        x INTEGER NOT NULL,
        y INTEGER NOT NULL,
        z INTEGER NOT NULL,
        due INTEGER NOT NULL,
        PRIMARY KEY (x, y, z)
    ) STRICT, WITHOUT ROWID;
",
    // `identity` tells worlds apart. An animal is one that was shorn, by the plot of its herd and its
    // number there, and has its wool back at step `due`.
    "
    ALTER TABLE world ADD COLUMN identity INTEGER NOT NULL DEFAULT 0;
    UPDATE world SET identity = random();
    CREATE TABLE shorn_animals (
        x INTEGER NOT NULL,
        z INTEGER NOT NULL,
        number INTEGER NOT NULL,
        due INTEGER NOT NULL,
        PRIMARY KEY (x, z, number)
    ) STRICT, WITHOUT ROWID;
",
];

/// Marks the file as a world of this game. Spells "game".
const APPLICATION_ID: i32 = 0x6761_6d65;

/// The seed of a new world, unless another is given.
pub(crate) const DEFAULT_SEED: u64 = 1;

/// A failed write is tried again every second, but only every so many failures are logged.
const FAILURES_PER_LOG: u32 = 60;

/// What is saved about a player, apart from the name.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerState {
    /// The middle of the feet.
    pub position: [f64; 3],
    pub yaw: f64,
    pub pitch: f64,
    pub inventory: Inventory,
}

/// An animal, by the plot of its herd and its number there.
pub type AnimalKey = (PlotPos, u32);

/// Everything that changed since the last write, as it was at the end of one simulation step.
/// It is written in one transaction, so anything that has to stay consistent with the blocks
/// and players belongs in here too.
#[derive(Debug, Default, PartialEq)]
pub struct Changes {
    pub chunks: Vec<(ChunkPos, Chunk)>,
    pub players: Vec<(String, PlayerState)>,
    /// Everything in these storage blocks, which can be nothing.
    pub storages: Vec<(BlockPos, Inventory)>,
    /// Everything that belongs to these players, which can be nothing.
    pub estates: Vec<(String, Estate)>,
    /// When these cut trees grow back, or `None` if they do not wait any more.
    pub cut_trees: Vec<(BlockPos, Option<u64>)>,
    /// When these animals have their wool back, or `None` if they have it.
    pub shorn_animals: Vec<(AnimalKey, Option<u64>)>,
    /// How many steps the world has run. Always there if anything else is.
    pub steps: Option<u64>,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Which things still have to be written.
#[derive(Debug)]
pub(crate) struct Unsaved<K> {
    /// Changed since the last write started.
    changed: HashSet<K>,
    /// Part of the write in progress.
    writing: HashSet<K>,
}

impl<K> Default for Unsaved<K> {
    fn default() -> Self {
        Self {
            changed: HashSet::new(),
            writing: HashSet::new(),
        }
    }
}

impl<K: Eq + Hash> Unsaved<K> {
    pub fn add(&mut self, key: K) {
        self.changed.insert(key);
    }

    pub fn iter(&self) -> impl Iterator<Item = &K> {
        self.changed.iter().chain(&self.writing)
    }

    /// Returns what to write. Call [`finish_writing`](Self::finish_writing) before the next.
    pub fn start_writing(&mut self) -> impl Iterator<Item = &K> {
        debug_assert!(self.writing.is_empty());
        self.writing = std::mem::take(&mut self.changed);
        self.writing.iter()
    }

    pub fn finish_writing(&mut self, written: bool) {
        let writing = std::mem::take(&mut self.writing);
        if !written {
            self.changed.extend(writing);
        }
    }
}

/// An open world file. No other server can use it until this and everything made from it is
/// dropped.
pub struct WorldFile {
    pub(crate) items: ItemFiles,
    pub(crate) seed: u64,
    pub(crate) numbers: ItemNumbers,
    pub(crate) players: HashMap<String, PlayerState>,
    /// What is in storage blocks, without the empty ones. The limit is not known here.
    pub(crate) storages: HashMap<BlockPos, Inventory>,
    pub(crate) plots: Plots,
    /// When each cut tree grows back.
    pub(crate) cut_trees: HashMap<BlockPos, u64>,
    /// When each shorn animal has its wool back.
    pub(crate) shorn_animals: HashMap<AnimalKey, u64>,
    /// A random number that no other world has.
    pub(crate) identity: u64,
    /// How many steps the world has run.
    pub(crate) steps: u64,
    /// One for each generator thread.
    pub(crate) readers: Vec<Connection>,
    pub writer: Writer,
}

/// The only connection that changes the file, apart from the tables of [`crate::logins`].
pub struct Writer {
    path: PathBuf,
    connection: Connection,
    /// Last, so that it is held until the connection is closed.
    _lock: File,
}

impl Writer {
    /// Writes everything or nothing.
    fn write(&mut self, changes: &Changes) -> rusqlite::Result<()> {
        // Rolls back if anything fails before the commit.
        let transaction = self.connection.transaction()?;
        for (pos, chunk) in &changes.chunks {
            transaction
                .prepare_cached("REPLACE INTO chunks (x, y, z, blocks) VALUES (?, ?, ?, ?)")?
                .execute(params![pos.x(), pos.y(), pos.z(), chunk.encode()])?;
        }
        for (name, player) in &changes.players {
            let [x, y, z] = player.position;
            transaction
                .prepare_cached(
                    "REPLACE INTO players (name, x, y, z, yaw, pitch) VALUES (?, ?, ?, ?, ?, ?)",
                )?
                .execute(params![name, x, y, z, player.yaw, player.pitch])?;
            transaction
                .prepare_cached("DELETE FROM inventories WHERE player = ?")?
                .execute([name])?;
            for (item, count) in player.inventory.counts() {
                let added = transaction
                    .prepare_cached(
                        "INSERT INTO inventories (player, item, count)
                         SELECT ?, number, ? FROM items WHERE id = ?",
                    )?
                    .execute(params![name, count, item])?;
                check_added(added)?;
            }
        }
        for (pos, contents) in &changes.storages {
            let (x, y, z) = (pos.x(), pos.y(), pos.z());
            transaction
                .prepare_cached("DELETE FROM storages WHERE x = ? AND y = ? AND z = ?")?
                .execute([x, y, z])?;
            for (item, count) in contents.counts() {
                let added = transaction
                    .prepare_cached(
                        "INSERT INTO storages (x, y, z, item, count)
                         SELECT ?, ?, ?, number, ? FROM items WHERE id = ?",
                    )?
                    .execute(params![x, y, z, count, item])?;
                check_added(added)?;
            }
        }
        // First, because a plot can go from one of them to another.
        for (owner, _) in &changes.estates {
            for sql in [
                "DELETE FROM plots WHERE owner = ?",
                "DELETE FROM allowed WHERE owner = ?",
            ] {
                transaction.prepare_cached(sql)?.execute([owner])?;
            }
        }
        for (owner, estate) in &changes.estates {
            for (index, plot) in estate.plots.iter().enumerate() {
                transaction
                    .prepare_cached("INSERT INTO plots (x, z, owner, home) VALUES (?, ?, ?, ?)")?
                    .execute(params![plot.x(), plot.z(), owner, index == 0])?;
            }
            for player in &estate.allowed {
                transaction
                    .prepare_cached("INSERT INTO allowed (owner, player) VALUES (?, ?)")?
                    .execute([owner, player])?;
            }
        }
        for (tree, due) in &changes.cut_trees {
            let (x, y, z) = (tree.x(), tree.y(), tree.z());
            if let Some(due) = due {
                transaction
                    .prepare_cached("REPLACE INTO cut_trees (x, y, z, due) VALUES (?, ?, ?, ?)")?
                    .execute(params![x, y, z, due.cast_signed()])?;
            } else {
                transaction
                    .prepare_cached("DELETE FROM cut_trees WHERE x = ? AND y = ? AND z = ?")?
                    .execute([x, y, z])?;
            }
        }
        for ((plot, number), due) in &changes.shorn_animals {
            let (x, z) = (plot.x(), plot.z());
            if let Some(due) = due {
                let sql = "REPLACE INTO shorn_animals (x, z, number, due) VALUES (?, ?, ?, ?)";
                let mut statement = transaction.prepare_cached(sql)?;
                statement.execute(params![x, z, number, due.cast_signed()])?;
            } else {
                transaction
                    .prepare_cached(
                        "DELETE FROM shorn_animals WHERE x = ? AND z = ? AND number = ?",
                    )?
                    .execute([x, z, *number])?;
            }
        }
        if let Some(steps) = changes.steps {
            transaction
                .prepare_cached("UPDATE world SET steps = ?")?
                .execute([steps.cast_signed()])?;
        }
        transaction.commit()
    }
}

/// The source is only the reason, without the path.
#[derive(Debug)]
struct OpenError {
    path: PathBuf,
    reason: Error,
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let path = self.path.display();
        write!(f, "cannot open the world {path}: {}", self.reason)
    }
}

impl std::error::Error for OpenError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&*self.reason)
    }
}

/// Without a number, an item would be lost.
fn check_added(rows: usize) -> rusqlite::Result<()> {
    if rows == 1 {
        Ok(())
    } else {
        Err(rusqlite::Error::StatementChangedRows(rows))
    }
}

impl WorldFile {
    /// Opens the world at `path`, or creates it with `seed`. It is an error if an existing world
    /// has another seed. The source of an error is the reason without the path.
    pub fn open(path: &Path, seed: Option<u64>) -> Result<Self, Error> {
        Self::open_with_items(path, seed, built_in_items()?)
    }

    /// Like [`open`](Self::open), but with other items and recipes. Items that the world does not
    /// know yet are added to it.
    pub fn open_with_items(
        path: &Path,
        seed: Option<u64>,
        items: ItemFiles,
    ) -> Result<Self, Error> {
        Self::open_with(path, seed, items, MIGRATIONS).map_err(|reason| {
            let path = path.to_owned();
            OpenError { path, reason }.into()
        })
    }

    fn open_with(
        path: &Path,
        seed: Option<u64>,
        items: ItemFiles,
        migrations: &[&str],
    ) -> Result<Self, Error> {
        let catalog = Catalog::parse(&items)?;
        if !path.try_exists()? {
            // SQLite takes an empty file for a new database.
            OpenOptions::new().append(true).create(true).open(path)?;
        }
        // Everyone has to find the same lock, whatever path they use.
        let path = path.canonicalize()?;
        let lock = lock(&path)?;

        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let mut connection = Connection::open_with_flags(&path, flags)?;
        let version = version(&connection, migrations.len())?;

        let mode: String =
            connection.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))?;
        if mode != "wal" {
            return Err("SQLite cannot use its write-ahead log here".into());
        }
        make_durable(&connection)?;

        if (1..migrations.len()).contains(&version) {
            back_up(&connection, &path, version)?;
        }
        // All or nothing, so that a new world is never left without its seed.
        let transaction = connection.transaction()?;
        for step in &migrations[version..] {
            transaction.execute_batch(step)?;
        }
        transaction.pragma_update(None, "application_id", APPLICATION_ID)?;
        transaction.pragma_update(None, "user_version", migrations.len() as i64)?;
        let seed = load_seed(&transaction, version == 0, seed)?;
        let numbers = load_numbers(&transaction, &catalog)?;
        let players = load_players(&transaction, &numbers)?;
        let storages = load_storages(&transaction, &numbers)?;
        let plots = load_plots(&transaction)?;
        let cut_trees = load_cut_trees(&transaction)?;
        let shorn_animals = load_shorn_animals(&transaction)?;
        let (steps, identity) =
            transaction.query_row("SELECT steps, identity FROM world", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?;
        transaction.commit()?;

        let readers = (0..GENERATOR_THREADS)
            .map(|_| open_reader(&path))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            items,
            seed,
            numbers,
            players,
            storages,
            plots,
            cut_trees,
            shorn_animals,
            identity: i64::cast_unsigned(identity),
            steps: i64::cast_unsigned(steps),
            readers,
            writer: Writer {
                path,
                connection,
                _lock: lock,
            },
        })
    }
}

/// Opens the world at `path` for another connection that writes, also while a server uses it. Never
/// makes or migrates one.
pub(crate) fn open_beside(path: &Path) -> Result<Connection, Error> {
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let connection = Connection::open_with_flags(path, flags)?;
    if version(&connection, MIGRATIONS.len())? < MIGRATIONS.len() {
        return Err("it has an older format. Start the server with it once".into());
    }
    make_durable(&connection)?;
    Ok(connection)
}

/// A commit is on the disk when it returns, even if the power fails. On a Mac, that takes the second
/// and third setting.
fn make_durable(connection: &Connection) -> rusqlite::Result<()> {
    connection.pragma_update(None, "synchronous", "FULL")?;
    connection.pragma_update(None, "fullfsync", true)?;
    connection.pragma_update(None, "checkpoint_fullfsync", true)
}

/// `path` with more at the end of the file name.
fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path);
    name.push(suffix);
    name.into()
}

/// Makes sure that this is the only server using the file. The system releases the lock when the
/// program ends for any reason.
///
/// This is a file of its own, because SQLite has its own locks on the others, and other programs
/// may read the world while the server runs.
fn lock(path: &Path) -> Result<File, Error> {
    // Windows cannot lock a file that is open for appending only.
    let mut options = OpenOptions::new();
    let file = (options.read(true).append(true).create(true)).open(with_suffix(path, ".lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => {
            Err("it is open already, in another game or server. Close that first".into())
        }
        Err(TryLockError::Error(error)) => Err(error.into()),
    }
}

/// The version of the format, which is 0 for an empty file. Fails if this program cannot use the
/// file.
fn version(connection: &Connection, newest: usize) -> Result<usize, Error> {
    // Closing must not change a file that turns out to be no world or a newer one.
    connection.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
    let number = |name| connection.pragma_query_value(None, name, |row| row.get::<_, i32>(0));
    let (application, version) = (number("application_id")?, number("user_version")?);
    let sql = "SELECT NOT EXISTS (SELECT 1 FROM sqlite_schema)";
    let empty: bool = connection.query_row(sql, [], |row| row.get(0))?;
    if empty && application == 0 && version == 0 {
        connection.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, false)?;
        return Ok(0);
    }
    if application != APPLICATION_ID || version < 1 {
        return Err("it is not a world of this game".into());
    }
    let version = version as usize;
    if version > newest {
        return Err(format!(
            "a newer version of the game saved it, in format {version}, and this one knows \
             formats up to {newest}. Nothing was changed. Update the game to use it"
        )
        .into());
    }
    connection.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, false)?;
    Ok(version)
}

/// Copies the whole database to a new file next to it.
fn back_up(connection: &Connection, path: &Path, version: usize) -> Result<(), Error> {
    // The lock keeps other servers from taking the name in between.
    let mut backup = with_suffix(path, &format!(".v{version}-backup"));
    let mut count = 1;
    while backup.try_exists()? {
        count += 1;
        backup = with_suffix(path, &format!(".v{version}-backup-{count}"));
    }
    // A file with the final name is always complete.
    let partial = with_suffix(path, &format!(".v{version}-backup.partial"));
    if partial.try_exists()? {
        fs::remove_file(&partial)?;
    }
    let name = partial.to_str().ok_or("its path is not valid Unicode")?;
    connection.execute("VACUUM INTO ?", [name])?;
    OpenOptions::new().append(true).open(&partial)?.sync_all()?;
    fs::rename(&partial, &backup)?;
    #[cfg(unix)]
    if let Some(folder) = backup.parent() {
        File::open(folder)?.sync_all()?;
    }
    Ok(())
}

fn load_seed(transaction: &Transaction, new: bool, wanted: Option<u64>) -> Result<u64, Error> {
    if new {
        let seed = wanted.unwrap_or(DEFAULT_SEED);
        // SQLite has only signed numbers. The bits stay the same.
        let sql = "INSERT INTO world (id, seed, identity) VALUES (1, ?, random())";
        transaction.execute(sql, [seed.cast_signed()])?;
        return Ok(seed);
    }
    let saved =
        (transaction.query_row("SELECT seed FROM world", [], |row| row.get(0))).optional()?;
    let seed = i64::cast_unsigned(saved.ok_or("it is damaged: it has no seed")?);
    match wanted {
        Some(wanted) if wanted != seed => Err(format!(
            "it was made with seed {seed}, not {wanted}. Leave out the seed or choose another file"
        )
        .into()),
        _ => Ok(seed),
    }
}

/// Reads the item numbers and adds new ones for items that have none.
fn load_numbers(transaction: &Transaction, catalog: &Catalog) -> Result<ItemNumbers, Error> {
    let entries = (transaction.prepare("SELECT number, id FROM items")?)
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    let saved = entries.len();
    let mut numbers = ItemNumbers::from_entries(entries)?;
    numbers.extend(catalog)?;
    for (number, id) in numbers.entries().skip(saved) {
        let sql = "INSERT INTO items (number, id) VALUES (?, ?)";
        transaction.execute(sql, params![number, id])?;
    }
    Ok(numbers)
}

fn load_players(
    transaction: &Transaction,
    numbers: &ItemNumbers,
) -> Result<HashMap<String, PlayerState>, Error> {
    let mut carried: HashMap<String, Vec<(String, u32)>> = HashMap::new();
    let mut statement = transaction.prepare("SELECT player, item, count FROM inventories")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let item = numbers.id(row.get(1)?);
        let item = item.ok_or("it is damaged: a player has an unknown item")?;
        let items = carried.entry(row.get(0)?).or_default();
        items.push((item.to_owned(), row.get(2)?));
    }
    let limit = simulation::building().carry_limit();
    let players = (transaction.prepare("SELECT name, x, y, z, yaw, pitch FROM players")?)
        .query_map([], |row| {
            let position = [row.get(1)?, row.get(2)?, row.get(3)?];
            Ok((row.get(0)?, position, row.get(4)?, row.get(5)?))
        })?
        .collect::<Result<Vec<(String, _, _, _)>, _>>()?;
    (players.into_iter())
        .map(|(name, position, yaw, pitch)| {
            let items = carried.remove(&name).unwrap_or_default();
            let inventory = Inventory::with_items(limit, items);
            let player = PlayerState {
                position,
                yaw,
                pitch,
                inventory: inventory.ok_or("it is damaged: a player has too many items")?,
            };
            Ok((name, player))
        })
        .collect()
}

fn load_storages(
    transaction: &Transaction,
    numbers: &ItemNumbers,
) -> Result<HashMap<BlockPos, Inventory>, Error> {
    let mut stored: HashMap<BlockPos, Vec<(String, u32)>> = HashMap::new();
    let mut statement = transaction.prepare("SELECT x, y, z, item, count FROM storages")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let pos = BlockPos::new(row.get(0)?, row.get(1)?, row.get(2)?);
        let pos = pos.ok_or("it is damaged: a storage is outside the world")?;
        let item = numbers.id(row.get(3)?);
        let item = item.ok_or("it is damaged: a storage has an unknown item")?;
        let items = stored.entry(pos).or_default();
        items.push((item.to_owned(), row.get(4)?));
    }
    (stored.into_iter())
        .map(|(pos, items)| {
            let contents = Inventory::with_items(0, items);
            let contents = contents.ok_or("it is damaged: a storage has too many items")?;
            Ok((pos, contents))
        })
        .collect()
}

fn load_plots(transaction: &Transaction) -> Result<Plots, Error> {
    let mut estates: HashMap<String, Estate> = HashMap::new();
    let mut statement = transaction.prepare("SELECT owner, x, z FROM plots ORDER BY home DESC")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let plot = PlotPos::new(row.get(1)?, row.get(2)?);
        let plot = plot.ok_or("it is damaged: a plot is outside the world")?;
        estates.entry(row.get(0)?).or_default().plots.push(plot);
    }
    let mut statement = transaction.prepare("SELECT owner, player FROM allowed")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let estate = estates.entry(row.get(0)?).or_default();
        estate.allowed.insert(row.get(1)?);
    }
    let mut plots = Plots::default();
    for (owner, estate) in estates {
        plots.set(owner, estate);
    }
    Ok(plots)
}

fn load_cut_trees(transaction: &Transaction) -> Result<HashMap<BlockPos, u64>, Error> {
    let mut trees = HashMap::new();
    let mut statement = transaction.prepare("SELECT x, y, z, due FROM cut_trees")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let tree = BlockPos::new(row.get(0)?, row.get(1)?, row.get(2)?);
        let tree = tree.ok_or("it is damaged: a tree is outside the world")?;
        trees.insert(tree, i64::cast_unsigned(row.get(3)?));
    }
    Ok(trees)
}

fn load_shorn_animals(transaction: &Transaction) -> Result<HashMap<AnimalKey, u64>, Error> {
    let mut animals = HashMap::new();
    let mut statement = transaction.prepare("SELECT x, z, number, due FROM shorn_animals")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let plot = PlotPos::new(row.get(0)?, row.get(1)?);
        let plot = plot.ok_or("it is damaged: an animal is outside the world")?;
        animals.insert((plot, row.get(2)?), i64::cast_unsigned(row.get(3)?));
    }
    Ok(animals)
}

fn open_reader(path: &Path) -> rusqlite::Result<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let reader = Connection::open_with_flags(path, flags)?;
    // Opens all files now, because later the server may have too many open.
    reader.query_row("SELECT seed FROM world", [], |_| Ok(()))?;
    Ok(reader)
}

/// The saved chunks of the column at `x`, `z`, counted in chunks.
pub(crate) fn read_column(
    reader: &Connection,
    x: i32,
    z: i32,
) -> Result<HashMap<ChunkPos, Chunk>, Error> {
    let mut statement =
        reader.prepare_cached("SELECT y, blocks FROM chunks WHERE x = ? AND z = ?")?;
    let mut rows = statement.query([x, z])?;
    let mut chunks = HashMap::new();
    while let Some(row) = rows.next()? {
        let pos = ChunkPos::new(x, row.get(0)?, z).ok_or("a chunk is outside the world")?;
        chunks.insert(pos, Chunk::decode(row.get_ref(1)?.as_blob()?)?);
    }
    Ok(chunks)
}

/// Writes changes on a thread of its own, one set at a time.
pub struct Saver {
    path: PathBuf,
    changes: Sender<Changes>,
    results: Receiver<rusqlite::Result<()>>,
    thread: JoinHandle<()>,
    writing: bool,
    /// Failed writes since the last one that worked.
    failures: u32,
}

impl Saver {
    pub fn start(mut writer: Writer) -> Self {
        let path = writer.path.clone();
        let (changes, queue) = mpsc::channel::<Changes>();
        let (finished, results) = mpsc::channel();
        let thread = thread::spawn(move || {
            for changes in queue {
                // This must use the whole writer. A closure takes only the fields it names, and the
                // lock would be released here.
                if finished.send(writer.write(&changes)).is_err() {
                    break;
                }
            }
        });
        Self {
            path,
            changes,
            results,
            thread,
            writing: false,
            failures: 0,
        }
    }

    pub fn is_writing(&self) -> bool {
        self.writing
    }

    /// How many writes failed since the last one that worked.
    #[cfg(test)]
    pub fn failures(&self) -> u32 {
        self.failures
    }

    /// Starts to write. Only once the last write has finished.
    pub fn write(&mut self, changes: Changes) {
        debug_assert!(!self.writing);
        self.writing = true;
        (self.changes.send(changes)).expect("the thread that saves is running");
    }

    /// Whether a write that finished since the last call worked, or `None` if none finished.
    pub fn finished(&mut self) -> Option<bool> {
        let result = match self.results.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => panic!("the thread that saves stopped"),
        };
        self.writing = false;
        match &result {
            Ok(()) => {
                if self.failures > 0 {
                    log("the world is saved again");
                }
                self.failures = 0;
            }
            Err(error) => {
                if self.failures.is_multiple_of(FAILURES_PER_LOG) {
                    log(format!(
                        "NOT SAVED: cannot write to {}: {error}. What changed since the last \
                         save is lost if the server stops now. Trying again every second",
                        self.path.display()
                    ));
                }
                self.failures += 1;
            }
        }
        Some(result.is_ok())
    }

    /// Waits for the write in progress, if there is one.
    pub fn wait(&mut self) -> Result<(), Error> {
        if !self.writing {
            return Ok(());
        }
        self.writing = false;
        let result = self
            .results
            .recv()
            .expect("the thread that saves is running");
        result.map_err(|error| {
            let path = self.path.display().to_string();
            // Windows puts this before a path that was made canonical.
            let path = path.trim_start_matches(r"\\?\");
            format!("the last changes to the world {path} are NOT SAVED: {error}").into()
        })
    }

    /// Closes the file. Its readers have to be closed before, so that SQLite can tidy up.
    pub fn close(self) {
        drop(self.changes);
        self.thread
            .join()
            .expect("the thread that saves ended well");
    }
}

#[cfg(test)]
mod tests {
    use game_core::block::{BlockState, Facing};
    use game_core::position::LocalPos;
    use tempfile::TempDir;

    use super::*;

    /// A world as version 1 of the format saved it. Never change it, so that later versions are
    /// tested with it.
    const VERSION_1: &str = include_str!("../tests/worlds/version-1.sql");
    /// The same for later versions.
    const VERSION_2: &str = include_str!("../tests/worlds/version-2.sql");
    const VERSION_3: &str = include_str!("../tests/worlds/version-3.sql");
    const VERSION_4: &str = include_str!("../tests/worlds/version-4.sql");
    const VERSION_5: &str = include_str!("../tests/worlds/version-5.sql");
    const VERSION_6: &str = include_str!("../tests/worlds/version-6.sql");
    const VERSION_7: &str = include_str!("../tests/worlds/version-7.sql");
    const VERSION_8: &str = include_str!("../tests/worlds/version-8.sql");

    fn items(ids: &[&str]) -> ItemFiles {
        let text = "name = \"\"\ncategory = \"\"";
        ids.iter()
            .map(|id| (id.to_string(), text.to_owned()))
            .collect()
    }

    /// A folder with a file made from SQL.
    fn world_from(sql: &str) -> (TempDir, PathBuf) {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("world.db");
        (Connection::open(&path).unwrap())
            .execute_batch(sql)
            .unwrap();
        (folder, path)
    }

    fn error(result: Result<WorldFile, Error>) -> String {
        match result {
            Ok(_) => panic!("the world was opened"),
            Err(error) => error.to_string(),
        }
    }

    fn files(folder: &TempDir) -> Vec<String> {
        let names = fs::read_dir(folder.path()).unwrap();
        let mut names: Vec<_> = names
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn items_keep_their_numbers_when_the_catalog_changes() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("world.db");
        let open = |ids| WorldFile::open_with(&path, None, items(ids), MIGRATIONS).unwrap();
        let entries = |world: &WorldFile| -> Vec<_> {
            let entries = world.numbers.entries();
            entries
                .map(|(number, id)| (number, id.to_owned()))
                .collect()
        };
        let own = |entries: &[(u16, &str)]| -> Vec<_> {
            entries
                .iter()
                .map(|&(number, id)| (number, id.to_owned()))
                .collect()
        };

        assert_eq!(
            entries(&open(&["wood", "stone"])),
            own(&[(1, "wood"), (2, "stone")])
        );
        let changed = own(&[(1, "wood"), (2, "stone"), (3, "lamp"), (4, "door")]);
        assert_eq!(entries(&open(&["lamp", "stone", "door", "wood"])), changed);
        assert_eq!(entries(&open(&["door", "wood", "lamp", "stone"])), changed);
    }

    #[test]
    fn a_world_keeps_its_seed() {
        for (wanted, seed) in [(None, DEFAULT_SEED), (Some(u64::MAX), u64::MAX)] {
            let folder = TempDir::new().unwrap();
            let path = folder.path().join("world.db");
            assert_eq!(WorldFile::open(&path, wanted).unwrap().seed, seed);
            assert_eq!(WorldFile::open(&path, None).unwrap().seed, seed);
            assert_eq!(WorldFile::open(&path, Some(seed)).unwrap().seed, seed);
            let error = error(WorldFile::open(&path, Some(5)));
            assert!(
                error.contains(&format!("made with seed {seed}, not 5")),
                "{error}"
            );
        }
    }

    #[test]
    fn a_world_of_version_1_opens() {
        let (_folder, path) = world_from(VERSION_1);

        let world = WorldFile::open(&path, None).unwrap();

        assert_eq!(world.seed, 42);
        assert_eq!(world.numbers.id(1), Some("stone"));
        assert_eq!(world.numbers.id(2), Some("wood"));
        let ann = PlayerState {
            position: [1000.5, 40.0, 1010.25],
            yaw: 1.5,
            pitch: -0.25,
            inventory: Inventory::new(simulation::building().carry_limit()),
        };
        assert_eq!(world.players, HashMap::from([("Ann".to_owned(), ann)]));
        let chunks = read_column(&world.readers[0], 31, 32).unwrap();
        let mut chunk = Chunk::default();
        chunk.set(LocalPos::new(1, 0, 0).unwrap(), 2);
        assert_eq!(
            chunks,
            HashMap::from([(ChunkPos::new(31, 1, 32).unwrap(), chunk)])
        );
    }

    #[test]
    fn a_world_of_version_2_opens_with_everything_that_players_carry() {
        let (folder, path) = world_from(VERSION_2);

        let world = WorldFile::open(&path, None).unwrap();

        assert_eq!(
            files(&folder),
            [
                "world.db",
                "world.db-shm",
                "world.db-wal",
                "world.db.lock",
                "world.db.v2-backup"
            ]
        );
        // Storage blocks from before are empty.
        assert_eq!(world.storages, HashMap::new());
        let carried = |name| world.players[name].inventory.counts().collect::<Vec<_>>();
        // More than anyone can carry now, and an item that has left the catalog.
        assert_eq!(carried("Ann"), [("gone", 7), ("wood", 5000)]);
        assert_eq!(carried("Ben"), []);
    }

    #[test]
    fn a_world_of_version_3_opens_with_everything_that_is_stored() {
        let (folder, path) = world_from(VERSION_3);

        let world = WorldFile::open(&path, None).unwrap();

        assert_eq!(
            files(&folder),
            [
                "world.db",
                "world.db-shm",
                "world.db-wal",
                "world.db.lock",
                "world.db.v3-backup"
            ]
        );
        let carried = &world.players["Ann"].inventory;
        assert_eq!(
            carried.counts().collect::<Vec<_>>(),
            [("gone", 7), ("wood", 5000)]
        );
        let stored = |x, y, z| {
            let contents = &world.storages[&BlockPos::new(x, y, z).unwrap()];
            contents.counts().collect::<Vec<_>>()
        };
        assert_eq!(world.storages.len(), 2);
        assert_eq!(stored(993, 32, 1024), [("gone", 9000), ("stone", 12)]);
        assert_eq!(stored(0, 127, 2047), [("wood", 1)]);
    }

    /// All that is left in a chunk without air, by position.
    fn blocks_in(world: &WorldFile, chunk: ChunkPos) -> Vec<([i32; 3], u16)> {
        let (x, z) = (chunk.x() as i32, chunk.z() as i32);
        let chunks = read_column(&world.readers[0], x, z).unwrap();
        let places = (0..32).flat_map(|y| (0..32).map(move |z| (y, z)));
        let places = places.flat_map(|(y, z)| (0..32).map(move |x| [x, y, z]));
        let block = |[x, y, z]: [i32; 3]| chunks[&chunk].get(LocalPos::new(x, y, z).unwrap());
        places
            .map(|place| (place, block(place)))
            .filter(|(_, block)| *block != 0)
            .collect()
    }

    #[test]
    fn every_block_from_before_doors_is_closed_and_faces_south() {
        for sql in [VERSION_1, VERSION_2, VERSION_3] {
            let (_folder, path) = world_from(sql);
            let world = WorldFile::open(&path, None).unwrap();
            let chunk = ChunkPos::new(31, 1, 32).unwrap();
            assert_eq!(blocks_in(&world, chunk), [([1, 0, 0], 2)]);
            let state = BlockState::of(2);
            assert_eq!((state.number, state.facing), (2, Facing::South));
            assert!(!state.open);
        }
    }

    #[test]
    fn a_world_of_version_4_opens_with_its_doors() {
        let (folder, path) = world_from(VERSION_4);

        let world = WorldFile::open(&path, None).unwrap();

        assert_eq!(
            files(&folder),
            [
                "world.db",
                "world.db-shm",
                "world.db-wal",
                "world.db.lock",
                "world.db.v4-backup"
            ]
        );
        assert_eq!(world.players.len(), 2);
        assert_eq!(world.players["Ann"].inventory.count("wood"), 5000);
        assert_eq!(world.numbers.id(4), Some("door"));
        let open_door = BlockState {
            number: 4,
            facing: Facing::East,
            open: true,
        };
        let chunk = ChunkPos::new(31, 1, 32).unwrap();
        let expected = [([1, 0, 0], 2), ([2, 0, 0], open_door.value())];
        assert_eq!(blocks_in(&world, chunk), expected);
        assert_eq!(world.storages.len(), 2);
    }

    #[test]
    fn a_world_of_version_5_opens_with_its_logins() {
        let (folder, path) = world_from(VERSION_5);

        let world = WorldFile::open(&path, None).unwrap();

        assert_eq!(
            files(&folder),
            [
                "world.db",
                "world.db-shm",
                "world.db-wal",
                "world.db.lock",
                "world.db.v5-backup"
            ]
        );
        assert_eq!((world.players.len(), world.storages.len()), (2, 2));
        // Nobody has any land yet.
        assert_eq!(world.plots, Plots::default());
        let read = |path: &Path, sql: &str| -> Vec<String> {
            let file = Connection::open(path).unwrap();
            let mut rows = file.prepare(sql).unwrap();
            let rows = rows.query_map([], |row| row.get::<_, String>(0)).unwrap();
            rows.map(|row| row.unwrap().split_whitespace().collect())
                .collect()
        };
        let logins = "SELECT number || name FROM accounts UNION ALL SELECT state FROM invites";
        assert_eq!(read(&path, logins), ["7Ben", "used", "open", "takenback"]);
        // It has the same tables as a newer world after its migration.
        let (_folder, newer) = world_from(VERSION_8);
        let tables = "SELECT sql FROM sqlite_schema WHERE sql NOT NULL ORDER BY name";
        assert_eq!(read(&path, tables), read(&newer, tables));
    }

    fn plot(x: i32, z: i32) -> PlotPos {
        PlotPos::new(x, z).unwrap()
    }

    fn estate(plots: &[(i32, i32)], allowed: &[&str]) -> Estate {
        Estate {
            plots: plots.iter().map(|&(x, z)| plot(x, z)).collect(),
            allowed: allowed.iter().map(|&name| name.to_owned()).collect(),
        }
    }

    #[test]
    fn a_world_of_version_6_opens_with_its_plots() {
        let (folder, path) = world_from(VERSION_6);

        let world = WorldFile::open(&path, None).unwrap();

        assert_eq!(
            files(&folder),
            [
                "world.db",
                "world.db-shm",
                "world.db-wal",
                "world.db.lock",
                "world.db.v6-backup"
            ]
        );
        // Its time starts now, and no tree waits.
        assert_eq!((world.steps, world.cut_trees.len()), (0, 0));
        assert_eq!((world.players.len(), world.storages.len()), (2, 2));
        let ann = world.plots.estate("Ann").unwrap();
        assert_eq!(ann.plots[0], plot(0, 63));
        assert_eq!(ann.plots.len(), 3);
        assert_eq!(ann.allowed, estate(&[], &["Ben"]).allowed);
        let ben = Some(&estate(&[], &["Ann"]));
        assert_eq!(world.plots.estate("Ben"), ben);
        assert_eq!(world.plots.owners().count(), 2);

        let sql = format!("{VERSION_6}; INSERT INTO plots VALUES (64, 1, 'Ben', 1)");
        let (_folder, path) = world_from(&sql);
        let error = error(WorldFile::open(&path, None));
        assert!(error.contains("a plot is outside the world"), "{error}");
    }

    #[test]
    fn a_world_of_version_7_opens_with_its_time_and_cut_trees() {
        let (folder, path) = world_from(VERSION_7);

        let world = WorldFile::open(&path, None).unwrap();

        assert_eq!(
            files(&folder),
            [
                "world.db",
                "world.db-shm",
                "world.db-wal",
                "world.db.lock",
                "world.db.v7-backup"
            ]
        );
        assert_eq!((world.players.len(), world.plots.owners().count()), (2, 2));
        assert_eq!(world.steps, 5_000_000_000);
        let tree = |x, y, z| BlockPos::new(x, y, z).unwrap();
        let cut_trees = [
            (tree(1300, 41, 200), 5_000_000_001),
            (tree(7, 60, 2044), 5_000_024_000),
        ];
        assert_eq!(world.cut_trees, HashMap::from(cut_trees));

        // Its animals have their wool, and it gets an identity that it keeps.
        assert_eq!(world.shorn_animals.len(), 0);
        let identity = world.identity;
        assert_ne!(identity, 0);
        drop(world);
        assert_eq!(WorldFile::open(&path, None).unwrap().identity, identity);

        let sql = format!("{VERSION_7}; INSERT INTO cut_trees VALUES (1, 128, 1, 1)");
        let (_folder, path) = world_from(&sql);
        let error = error(WorldFile::open(&path, None));
        assert!(error.contains("a tree is outside the world"), "{error}");
    }

    #[test]
    fn a_world_of_version_8_opens_with_its_identity_and_shorn_animals() {
        let (folder, path) = world_from(VERSION_8);

        let mut world = WorldFile::open(&path, None).unwrap();

        assert_eq!(
            files(&folder),
            ["world.db", "world.db-shm", "world.db-wal", "world.db.lock"]
        );
        assert_eq!(
            world.identity,
            i64::cast_unsigned(-7_000_000_000_000_000_001)
        );
        assert_eq!((world.steps, world.cut_trees.len()), (5_000_000_000, 2));
        let animals = [
            ((plot(5, 60), 0), 5_000_000_001),
            ((plot(5, 60), 5), 5_000_024_000),
        ];
        assert_eq!(world.shorn_animals, HashMap::from(animals));

        // One has its wool back, and another one is shorn.
        let changes = Changes {
            shorn_animals: vec![((plot(5, 60), 0), None), ((plot(63, 0), 3), Some(7))],
            ..Changes::default()
        };
        world.writer.write(&changes).unwrap();
        drop(world);
        let world = WorldFile::open(&path, None).unwrap();
        let animals = [animals[1], ((plot(63, 0), 3), 7)];
        assert_eq!(world.shorn_animals, HashMap::from(animals));
        drop(world);

        let sql = format!("{VERSION_8}; INSERT INTO shorn_animals VALUES (64, 1, 1, 1)");
        let (_folder, path) = world_from(&sql);
        let error = error(WorldFile::open(&path, None));
        assert!(error.contains("an animal is outside the world"), "{error}");
    }

    #[test]
    fn every_new_world_has_another_identity() {
        let folder = TempDir::new().unwrap();
        let open = |name: &str| WorldFile::open(&folder.path().join(name), None).unwrap();
        assert_ne!(open("one.db").identity, open("other.db").identity);
    }

    #[test]
    fn a_plot_can_go_from_one_player_to_another_in_one_write() {
        let (_folder, path) = world_from(VERSION_6);
        // In this and in the other order.
        for (from, to) in [("Ann", "Ben"), ("Ben", "Ann")] {
            let mut world = WorldFile::open(&path, None).unwrap();
            // The plot of the first change is still that of the other player in the file.
            let before = [
                (from, estate(&[(5, 5), (5, 6)], &["Cid"])),
                (to, estate(&[], &[])),
            ];
            let after = [
                (to, estate(&[(5, 6), (5, 5)], &[])),
                (from, estate(&[], &["Dan"])),
            ];
            for estates in [before, after] {
                let estates = estates.map(|(name, estate)| (name.to_owned(), estate));
                let changes = Changes {
                    estates: estates.into(),
                    ..Changes::default()
                };
                world.writer.write(&changes).unwrap();
            }
            drop(world);
            let world = WorldFile::open(&path, None).unwrap();
            let expected = estate(&[(5, 6), (5, 5)], &[]);
            assert_eq!(world.plots.estate(to), Some(&expected));
            assert_eq!(world.plots.estate(from), Some(&estate(&[], &["Dan"])));
        }
    }

    #[test]
    fn stored_items_without_a_number_or_a_place_are_an_error() {
        for (row, reason) in [
            ("1, 1, 1, 99, 1", "unknown item"),
            ("1, 1, -1, 1, 1", "outside the world"),
            ("993, 32, 1024, 2, 4294967295", "too many items"),
        ] {
            let sql = format!("{VERSION_3}; INSERT INTO storages VALUES ({row})");
            let (_folder, path) = world_from(&sql);
            let error = error(WorldFile::open(&path, None));
            assert!(error.contains(reason), "{error}");
        }

        let (_folder, path) = world_from(VERSION_3);
        let mut world = WorldFile::open(&path, None).unwrap();
        let before = world.storages.clone();
        let items = [("wood".to_owned(), 1), ("nobody knows".to_owned(), 1)];
        let contents = Inventory::with_items(10, items).unwrap();
        let storages = (before.keys())
            .map(|&pos| (pos, contents.clone()))
            .collect();
        let changes = Changes {
            storages,
            ..Changes::default()
        };
        assert!(!changes.is_empty());
        world.writer.write(&changes).unwrap_err();
        drop(world);
        assert_eq!(WorldFile::open(&path, None).unwrap().storages, before);
    }

    #[test]
    fn carried_items_without_a_number_are_an_error() {
        let sql = format!("{VERSION_2}; INSERT INTO inventories VALUES ('Ben', 99, 1)");
        let (_folder, path) = world_from(&sql);
        let error = error(WorldFile::open(&path, None));
        assert!(error.contains("unknown item"), "{error}");

        let (_folder, path) = world_from(VERSION_2);
        let mut world = WorldFile::open(&path, None).unwrap();
        let mut player = world.players.remove("Ann").unwrap();
        let items = [("wood".to_owned(), 1), ("nobody knows".to_owned(), 1)];
        player.inventory = Inventory::with_items(10, items).unwrap();
        let players = vec![("Ann".to_owned(), player)];
        let changes = Changes {
            players,
            ..Changes::default()
        };
        world.writer.write(&changes).unwrap_err();
        drop(world);
        let world = WorldFile::open(&path, None).unwrap();
        assert_eq!(world.players["Ann"].inventory.count("wood"), 5000);
    }

    #[test]
    fn an_older_world_is_backed_up_and_migrated() {
        let (folder, path) = world_from(VERSION_1);
        let taken = folder.path().join("world.db.v1-backup");
        fs::write(&taken, "an older backup").unwrap();
        let newer = [
            MIGRATIONS[0],
            MIGRATIONS[1],
            MIGRATIONS[2],
            MIGRATIONS[3],
            MIGRATIONS[4],
            MIGRATIONS[5],
            MIGRATIONS[6],
            MIGRATIONS[7],
            "ALTER TABLE players ADD COLUMN coins INTEGER NOT NULL DEFAULT 5",
        ];
        let open = |seed| WorldFile::open_with(&path, seed, items(&["stone"]), &newer);

        assert_eq!(open(None).unwrap().players.len(), 1);

        assert_eq!(fs::read_to_string(taken).unwrap(), "an older backup");
        let coins = |path: &Path| {
            let sql = "SELECT coins FROM players";
            (Connection::open(path).unwrap()).query_row(sql, [], |row| row.get::<_, i64>(0))
        };
        assert_eq!(coins(&path).unwrap(), 5);
        let backup = folder.path().join("world.db.v1-backup-2");
        assert!(coins(&backup).is_err());
        assert_eq!(WorldFile::open(&backup, None).unwrap().players.len(), 1);

        // Only once.
        open(None).unwrap();
        assert!(!files(&folder).contains(&"world.db.v1-backup-3".to_owned()));
    }

    #[test]
    fn a_failed_migration_changes_nothing() {
        let (_folder, path) = world_from(VERSION_1);
        let broken = [
            MIGRATIONS[0],
            MIGRATIONS[1],
            MIGRATIONS[2],
            MIGRATIONS[3],
            MIGRATIONS[4],
            MIGRATIONS[5],
            MIGRATIONS[6],
            MIGRATIONS[7],
            "DROP TABLE players; DROP TABLE missing",
        ];

        error(WorldFile::open_with(
            &path,
            None,
            items(&["stone"]),
            &broken,
        ));

        assert_eq!(WorldFile::open(&path, None).unwrap().players.len(), 1);
    }

    #[test]
    fn files_that_this_version_does_not_know_are_refused_and_not_changed() {
        let newer = format!("{VERSION_1}; PRAGMA journal_mode = WAL; PRAGMA user_version = 99;");
        let foreign = "CREATE TABLE notes (text)";
        for (sql, reason) in [(&*newer, "format 99"), (foreign, "not a world")] {
            let (_folder, path) = world_from(sql);
            let before = fs::read(&path).unwrap();
            let error = error(WorldFile::open(&path, None));
            assert!(error.contains(reason), "{error}");
            assert!(fs::read(&path).unwrap() == before, "{reason}");
        }

        let folder = TempDir::new().unwrap();
        let path = folder.path().join("notes.txt");
        fs::write(&path, "These are my notes and not a world.".repeat(100)).unwrap();
        let before = fs::read(&path).unwrap();
        error(WorldFile::open(&path, None));
        assert!(fs::read(&path).unwrap() == before);
    }

    #[test]
    fn only_one_server_can_use_a_world() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("world.db");
        let world = WorldFile::open(&path, None).unwrap();
        let other_path = folder
            .path()
            .join("..")
            .join(folder.path().file_name().unwrap());

        let error = error(WorldFile::open(&other_path.join("world.db"), None));
        assert!(error.contains("it is open already"), "{error}");

        drop(world);
        WorldFile::open(&path, None).unwrap();
    }
}
