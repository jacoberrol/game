# Architecture

One Rust server process, one SQLite file, one native Rust client. No game engine.

## Stack

| Part | Choice | Why |
|---|---|---|
| Language | Rust for client and server | Game rules are written once and shared |
| Graphics | `wgpu` + `winit` | Uses Metal on macOS; also runs on Windows and Linux |
| Sound | `kira`, with only its `cpal` output | Mixes, pans and starts sounds on the thread of the sound device; runs on macOS, Windows and Linux |
| UI | `egui` | Menus and market screens in plain code |
| Network | Protobuf (`prost`) over a WebSocket (`tokio-tungstenite`) | Typed, efficient, and passes through exe.dev's HTTP/1.1 proxy |
| Storage | SQLite (`rusqlite`), WAL mode | No database server to run |
| Config | TOML files in `data/` | Balance changes need no code |

Versions checked on 2026-12-24. The current `egui` release (0.38.1) resolves with `wgpu`
30.0.2 and `winit` 0.30.13, so use those and not newest `wgpu` (31). It needs Rust 1.95 or
later; this Mac has 1.88. Pin the version in `rust-toolchain.toml`.

## Layout

```
proto/game.proto     network protocol
data/                items with their recipes, world generation, herds, clock, people, economy numbers
crates/core/         chunks, world generation, movement, clock, recipes, economy; no I/O
crates/proto/        generated protocol code
crates/server/       simulation loop, network, SQLite
crates/draw/         blocks, light, sky, plants, people and pictures of items, with their shaders
crates/client/       window, input, session, UI, sound
crates/bot/          headless client for tests and load
docs/                these documents, and a guide to make an item for people who do not program
```

- Rules that more than one crate needs go in `core`.
- What makes the world look as it does goes in `draw`. It depends only on `core` of our crates, and
  knows nothing of sessions, inventories, pages or messages. The client tells it what to show: the
  blocks, the camera, the time and the people. The start of its `lib.rs` lists all that it offers.
- Everything else that a player sees or does goes in `client`: it talks to the server, decides
  what is shown, and draws the pages, the bar and the names over the picture with `egui`.

The files in `crates/client/src` are sorted by what they are for:

- `game` is what the client knows about the game: the session, prediction, players, the bar, explored
  land and what there is to hear. It uses no screens, keys, `egui`, `winit` or `wgpu`. `Terrain` is
  in `draw`, so that the land is stored only once.
- `screens` is everything drawn over the world: the pages, the map, the bar and texts. It knows no
  network and no window. The page to choose a server joins through `Session`.
- `control` is the keys and the mouse. `control/keys.rs` says what each key does, and `Controls` remembers
  what is held, pressed and chosen until the next tick.
- Next to them is what connects these or fits none: `window.rs` runs the game and passes everything
  on, `network.rs` talks to the server, `sound.rs` and `audio.rs` make and play sounds, and
  `screenshot.rs` and `preview.rs` draw without a game.

Only tests cross these lines. Those of the session also use pages, to play as a player does.

A choice travels from a screen to the server like this: a page keeps what was clicked.
After each frame, the window calls `Controls::choose`, and `Page::choose` puts it into `Hands`. The next
tick gives these `Hands` to `Session::tick`, which makes them an action of the input with the next number.
`network.rs` sends it. Only the answer of the server changes the game, and the page shows it when it
follows the game.

## Items and recipes

New items and recipes must be easy to add. The code never names a specific item; it reads
a catalog from the folders in `data/items/`. A file is one item, and its name is the ID.

```toml
# data/items/lighting/lantern.toml
name = "Lantern"
material = "metal"
light = 12
block.dig = { seconds = 0.5 }

[block.look]
pattern = "lamp"
colors = ["soot", "gold_light", "apricot"]
rounding = 0.1

[[recipe]]
count = 1
inputs = { ore = 1, coal = 1 }
```

- **The folder is the category,** which is only a heading in the menus and decides nothing else.
  There are no folders in folders.
- **A file can also be a family,** as `data/items/terrain/deposits.toml` is: lines that its items
  share, and then each item in `[item.<id>]`. The lines of an item win, one by one also inside of
  groups such as `block.look`. `gives` is replaced as a whole, and so is a layer that the item writes
  with its `kind`. `false` leaves out a layer. Names and recipes cannot be shared.
- **Colors have names,** which are in `data/colors.toml`. A code such as `"#a5aeb0"` works too.
- **Only `crates/core/src/catalog/source.rs` knows folders, families and names of colors.**
  `whole_items` turns the files into one text for each item, with its category, with codes for its
  colors and with what the file left out. The catalog,
  the server and the protocol see only these. Mistakes are looked for before that, while each value
  still knows its place in the file.
- **Behaviors are building blocks.** An item combines behaviors that exist in code, such as
  `block`, `light`, `door`, `ladder`, `tool`, `storage`, `extractor` and `workshop`. A new item using
  existing behaviors needs only data. A new kind of behavior needs code once, and then any
  item can use it.
- **How a block is dug is part of `block`:** `dig = { seconds = 3.0, gives = { ore = 2 } }`. A
  block without `dig` cannot be dug. One without `gives` gives itself, and `gives = {}` nothing.
- **`block.solid`** is true unless the file says `false`.
- **`raw = true`** is for what is only gathered and carried. It cannot be a block or have a recipe.
- **`light = 12`** makes a block shine that many blocks far, from 1 to 15. There the light has
  faded to nothing. All light has the same warm color.
- **`tool = { speed = 3.0 }`** makes digging faster for whoever carries the item.
- **`storage = { limit = 5000 }`** makes a block hold up to that many items, all kinds together.
  The limit can be from 1 to 1,000,000.
- **`door = true`** makes a block that players open and close. Closed, it fills its whole block, and
  open, nothing. It cannot be a storage or a ladder too.
- **`ladder = true`** makes a block that players climb. It must not be solid.
- **`slopes = { thickness = 0.7, inside = { colors = ["honey"] } }`**, a part of `block`, makes blocks
  that become smooth slopes where they are laid as steps. `thickness` goes from the top straight
  down to the underside, from 0.1 to 1 block, and `inside` is the look of the underside, with the
  same parts as `look`. Both looks must be of a cube that cannot be seen through, and the block
  must be solid.
- **How a block is drawn is part of `block`.** Every part of `look` is optional:
  - `layers`: what is painted on the first color, in the order of the file, such as
    `layers.dark = { kind = "patches", color = 3 }`. There can be at most 8. The kinds are `patches`,
    `cracks`, `pebbles`, `boards`, `bricks`, `tiles`, `stripes`, `stitches` and `plates`, and
    [the guide](new-item.md#layers) lists their settings. On top, `tiles` point to an open edge,
    where the roof goes down.
  - `pattern`, instead of layers: `plain`, `grass`, `log`, `leaves`, `plant`, `glass`, `lamp`,
    `chest`, `door` or `ladder`. `leaves` also makes one soft surface around leaves that touch,
    `plant` a small plant, and `glass` a frame with holes. The panes of a `lamp` stay bright in the
    dark, but only `light` lights what is around it. A `chest` has its lock at the front. A `door`
    is at the front of its block, and a `ladder` at the back.
  - `colors`: up to 3, by name. `Pattern` in `crates/core/src/catalog.rs` says what each is for.
    Layers take them by number.
  - `rounding`: radius of the outer edges, from 0 to 0.4 blocks.
  - `lumps`: how many stick out of each side, and their color, as for coal and ore. From 6 on, every
    other one is large, as in rich ore.
  - `tufts` and `flowers`: the part of the blocks that have one on top.
  - `autumn`: the part of the trees whose leaves have turned, and to which colors. Leaves
    without a trunk, such as hedges, keep their own.
- **A block without `look`** is plain, in colors worked out from its ID.
- **`material`** is what the item sounds like: `earth`, `stone`, `wood`, `metal`, `glass`, `cloth`
  or `leaves`. An item without one sounds like `earth`. How a material sounds is in code, in
  `crates/client/src/sound.rs`.
- **The server sends the catalog when a player joins.** New items therefore appear without a
  client update, also in an existing world. A test in `crates/client/src/game/session.rs` does this.
  The crafting menu, market and workshops are all built from the catalog.
- **IDs are permanent.** Items have text IDs. Each world saves its own mapping from text ID
  to the compact number stored in chunks, so adding or reordering items never corrupts a
  save. The protocol uses these numbers, never a fixed list of items.
- **`data/published_ids.txt` lists every ID, in the order of the game:** of the menu, of the recipes
  and of the numbers in a new world. A new item goes at the end. A test fails for an item without a
  line and for a line without an item.
- **The files are built into the server and the tests** by `crates/core/build.rs`, as
  `game_core::catalog::ITEMS`, so no list of files is in the code. It holds the whole items.
- **A mistake in a file is explained in plain words,** with the file, the line and what is allowed.
  `CatalogError` in `crates/core/src/catalog.rs` does this also for what the TOML reader finds.
- **Items are retired, not deleted.** A retired item can't be crafted, but existing ones
  still work. The bottom of the world (`bottom` in `data/worldgen.toml`) is retired from the
  start, which keeps it out of the endless inventory of solo players too. The deposits of wood,
  stone and fiber are retired, because only worlds from before forests and herds have them.
- **Recipes can take any item as input,** and an item can have several recipes. The current
  "raw resources only" rule is a design check that can be relaxed without code changes to
  crafting.
- **CI checks the catalog:** every reference exists, no published ID has disappeared, and no
  recipe creates free coin through NPC trades.

Catalog changes take effect when the server restarts. To see an item while changing its file, use
`cargo preview lantern`, as [Make your own block](new-item.md) shows:

- The window (`crates/client/src/preview.rs`) reads `data/` of the checkout four times a second and
  makes the item again if a file has changed. `game-draw` draws it with the code for the pictures in
  the menu, so an item that is not a block looks like it does there.
- After a mistake, the last good picture stays. A mistake in another file matters only if the item
  needs that file.
- It shows neither slopes nor the light that falls on other things.
- `cargo preview --new building/glow_stone` first makes a file with a simple block. It never replaces one.
- `cargo preview lantern --screenshot lantern.png` draws the window to a file.
- A test in the same file follows the guide from the new file to the end. Change both together.

## Building and inventories

- `crates/core/src/building.rs` finds the block a player looks at and decides whether a block
  can be placed. Reach and the carry limit are in `data/building.toml`.
- `crates/core/src/inventory.rs` counts what a player carries, by item ID, and crafts. A change
  happens completely or not at all. An inventory that is loaded above the carry limit keeps
  everything and takes nothing new until there is room.
- **An endless inventory** (`Inventory::endless`) has every item that is not retired, and nothing
  changes it. In a solo game with every item, the server lets each player dig, build and craft
  with one and sets the real inventory aside, which is all that it saves. The server decides this:
  it needs `Config::solo` and `Config::everything`, so a shared server never does it. Nothing in
  the protocol says so, because the client starts such a server itself and knows it.
- `Inventory` also counts what is in a storage block, with the limit of that item. Moving items
  from one to the other happens completely or not at all.
- A storage block that holds something cannot be dug. If its item loses the `storage` behavior or
  leaves the catalog, the contents are kept, but nobody can open it.
- **The client keeps the bar**, in a small text file for each server or solo world, player name, and
  solo game with or without every item. The files are in `game-client/bars` in the folder where the
  system keeps the data of programs, such as `~/Library/Application Support`. Without a file, or
  with a broken one, the bar is new. The server knows nothing about it. A solo game with
  `--normal` and no world file remembers nothing.
- **A block value** is 16 bits: the item number in the lowest 13, the way the front faces in 2
  (0 south, 1 east, 2 north, 3 west), and whether a door is open in the highest. A plain item
  number is that block facing south and closed, so nothing changed for older worlds. Item numbers
  end at 8190, so that 65535 never is an item.
- **Split a block value with `BlockState::of` before looking up what it is.** A lookup with the
  whole value works for most blocks and fails silently for turned ones.
- The server works out how a block faces from the look of the player and the side that was
  clicked. The client only names the item.
- Door blocks of the same item above each other that face the same way are one door. The rules
  and the client both find that out from the blocks, and nothing about it is saved.
- Digging counts inputs. A block is gone after enough inputs in a row that dig it. The row starts
  again when the block or the place looked at changes, or when an input does something else.
  `Inventory::dig_steps` says how many it takes with the tools carried at the end.

## Land

- `crates/core/src/plots.rs` has the rules: who owns which plot, who may claim one, and whom an owner
  allows. `Plots::may_change` is the only place that decides whether a player may change a block,
  and nothing else may decide it. The server asks it for digging, placing, doors and storages. The
  client asks it in advance, so that it shows no progress where the server refuses.
- Players are known by name, as everywhere in a world. So solo games and `--no-login` work the same.
- Everything that belongs to one player is an `Estate`: the plots, home first, and the people. It is
  saved and sent as a whole after each change.
- **Every client knows all estates,** also far away. They come after joining and before the first
  positions, and later those that change. A client that shows the land of others needs nothing more.
  When a player does not explore land, it still learns who owns it. The map hides that, but a changed
  client could show it until the server decides what is explored.
- A storage that is open closes as soon as its player may no longer use it, because someone claimed
  the land or removed them.
- The shape of a slope follows from blocks up to 2 away, so building at a border can still change the
  edge of a roof beside it. No block of the neighbor changes.
- In the client, `Game::owners` has the same by plot, as its player sees it: own land or that of someone
  else. Someone who allows the player still counts as someone else. The client cannot allow people yet.
- The client does not know which plots the server refuses. It sends every claim, and the page shows
  the reason when it is refused.

## Clock

- `crates/core/src/clock.rs` works out the date, the time and the direction to the sun from the
  time it is given. Latitude and the length of a day are in `data/clock.toml`.
- North is towards negative z, east towards positive x, and up is positive y.
- **The server owns the time and takes it from its system clock.** Nothing is saved, so a
  restart changes nothing, and the sun moves on while the server is down. Midnight is at each
  multiple of the length of a day since 1970, in UTC.
- The season is the part of the year since the start of spring. It grows evenly, with an average
  year of 365.2425 days, so it does not jump at midnight, at New Year or in leap years.
- `Welcome` holds the season, the time of day, how long a year and a day last, and the latitude.
  The client goes on from there with its own timer and never reads its system clock.
- The server sends the same numbers again with a position update every 2 seconds, because the
  timer of a computer can stop while it sleeps and is never quite exact. The client takes over a
  clock that is ahead of its own, and one that is more than 5 seconds behind. Smaller delays are
  most likely the network, and following them would make the sun twitch. In 5 seconds the sun
  turns by a quarter of a degree.
- **For testing,** `cargo serve` and `cargo solo` take `--day-length`, `--year-length` and
  `--start-date`, together or alone. Lengths look like `20s`, `10m`, `2h` or `365d`. The clock
  then starts at noon on that date, or on today's date, each time the server starts. What is not
  given keeps its real length. A year without a day length keeps days of 2 hours, so give both to
  watch a year.
- Test clocks have years of exactly 365 days unless a length is given. This differs from a real
  year, which is how the client knows to show the date, time and hours of daylight.
- Upkeep, auctions, machines and other economic rules must not use this clock. They count real
  days, and upkeep and machines only while the server runs.

## Server

- One simulation thread owns all world state in memory and runs 20 ticks a second.
  Network tasks talk to it through queues, so game logic needs no locks.
- The simulation never waits for the network, the disk or new land. A few other threads read
  or generate chunks and encode them, and all players share one copy.
- **The loop is in `crates/server/src/simulation.rs`,** which holds the state of the game, the order of
  everything in a step, and what goes out to players. What players do is in modules beside it by
  topic: `blocks`, `claims`, `crafting` and `storages`. `forests` lets cut trees grow back, and `herds` moves the
  animals. `joining` lets players in, `player` is what the server
  knows about one of them, and `saves` collects what is written together. Each has its tests, and
  they share the helpers in `simulation/tests/game.rs`.
- A new action of a player gets a line in `Simulation::act` and a method in the module of its topic,
  such as `claims` for land. The method makes all checks. What has to be saved joins `Changes`,
  which `saves` fills.
- **Animals of herds** walk from place to place by the rules in `crates/core/src/herds.rs`, and never
  leave the plot of their herd. World generation chooses the plots. The server picks the next way of an
  animal only while the land of the herd is loaded, and sends the places on it once, with how long ago it
  started. From that, everyone works out where the animal is, so standing and walking need no
  messages. When a block changes near its way and it no longer fits, it goes to the nearest free place
  of the plot. Where animals stand is not saved, only which are shorn.
- If a step runs long, the lost time is skipped, not caught up with a burst of steps.
- Position updates go out 10 times a second and the client smooths between them.
- Players receive only nearby chunks and changes. Chunks are sent as columns, closest first,
  up to 9 columns away: one more than the client draws, because it needs the neighbors.
  They are dropped beyond 11. Players see each other within the same 9 columns.
- The client sends one numbered input per step. The server runs only as many as real time
  allows, saving up to 10 steps for a network hiccup. Inputs beyond a short queue are skipped,
  oldest first.
- A player in the air without inputs waits for them for up to 5 steps, and then falls. This is the
  same in a jump, over an edge, and after joining in the air. If the late inputs come by then, the
  client needs no correction. After longer gaps it does. `behind` counts the steps waited, and only
  steps that the player makes take it down again, so sending nothing again and again gives no new
  time. On the ground, on a ladder and in flight, a player goes on without inputs as soon as all 10
  steps are saved.
- Each player has a short queue of outgoing messages. While it is full, position updates are
  skipped, and chunks, drops, changed blocks, inventories and player lists wait until there is
  room.
- Changes go out only when the queue also has room for the positions after them. Otherwise
  constant building nearby would take every place, and a slow player would get no positions.
- **Land waits for the connection,** because positions wait behind all land that is on its way, and
  the network can hold many seconds of it. After land, the server sends a WebSocket ping. The pong
  tells when the land has arrived, and only as much follows as arrives in 0.2 s more than the
  fastest pong took. One column may always follow. A player who answers no pings gets no more
  land, and after 10 seconds counts as gone. `crates/server/src/pace.rs` decides this.
- **Digging and placing are part of an input,** so they run in order with walking and looking, and
  no faster than real time. They act before the input moves the player.
- **A door does not close while a player is in any part of it.** The client does not open or close
  doors ahead of the server, so it never lets a player into a door that stays closed.
- The input names the block. The server finds the one that the player looks at on its own, from its
  own position of the player, and acts only if it is the same. A wrong or late action changes
  nothing, and the player stays connected.
- The block and the inventory change in the same step. If the items do not fit, the block stays.
- A changed block goes to every player who has its column. Whoever gets the column later gets it
  with the change. Changes that wait for a player hold only the newest state of each block.
- **In a solo game, players can fly.** An input says so, and the server moves the player with it like
  with any other, so building, land and saving work as on foot. Only `Config::solo` allows this, and
  only the client sets it, for the server it runs itself. On a shared server, such an input walks.
- The server checks every action: reach, speed, inventory, and whose land it is.
- Machines and upkeep run on a slow timer, not every tick.
- **A cut tree of a forest is remembered when a player digs the last of its trunk,** with the
  step when it is due, which depends on its size. So trees that never stood in land saved by an older version do not appear
  there by themselves. One can still grow if a player places wood exactly where its trunk would
  stand and digs it again, and if there is room. The simulation counts its steps from when the world
  was made, which is the time that the server ran.
- A due tree waits until all of its land is loaded, and grows before new land goes out to players. What
  it needs, and whether something was built there, follows from comparing the land with what
  the generator makes there (`WorldGenerator::regrow`). At most 5 trees try in one step, because each
  takes about 0.3 ms.

## Saving

A world is one SQLite file. `cargo serve` uses `world.db` in the current folder, which git
ignores, and `--world <file>` chooses another. `cargo solo` saves nothing unless it gets
`--world <file>`. The code is in `crates/server/src/saving.rs`.

- The world comes from a seed. Only chunks that players changed are stored. A new world gets the
  seed 1 or the one given with `--seed`. An existing world keeps its own, and another `--seed` is
  an error.
- How long the world has run is written with every change, and once a minute while only cut trees
  wait. So a crash can make them wait up to a minute longer.
- Once a second, everything that changed is written in **one transaction**, as it was at the end
  of one simulation step: blocks, players and what they carry, land, and later coin and orders. A crash
  loses about a second at most, and can never duplicate items or coin. Control-C, SIGTERM
  and closing a solo game write the rest first.
- One thread writes, one set of changes at a time. If the disk is slow, the next set waits and
  has everything that changed until then.
- If a write fails, for example because the disk is full, the log says `NOT SAVED`. The game goes
  on, everything unsaved stays in memory, and the server tries again every second. If the last
  write at a stop fails, the program says so and ends with an error.
- A column of chunks stays loaded until its changes are written, so what is read from the file is
  never out of date. Without a file, changed columns stay loaded until the end.
- Land that cannot be read from the file is not generated again, because that would replace what
  was built there. The log says why, and until the next start the whole column is one solid block
  that nobody can change. Whoever joins inside it starts on top of it, and all other land works.
- A player is known by name, exactly as written. With [logins](#login), a name belongs to one account.
  Players continue where
  they were, or above it if that place is solid by then. That is decided once the land there is
  loaded. If someone joins as a player who is playing, the new connection takes over and the old one
  is closed.
- Later: coin and item counts are integers, and every coin movement is also written to a ledger.
  Litestream copies the database continuously to a private, versioned S3 bucket.

### Format

| Table | Holds |
|---|---|
| `world` | One row with the seed and the identity, both as signed numbers with the same 64 bits, and how many steps the world has run. The identity is a random number that tells worlds apart |
| `items` | The number of each item ID. Numbers never change, and new items get the next ones |
| `chunks` | Changed chunks by position, counted in chunks, in the compact form of `Chunk::encode` |
| `players` | Name, position of the feet, and look direction in radians |
| `inventories` | How many of each item a player carries, by player name and item number. Items that have left the catalog are kept |
| `storages` | How many of each item is in a storage block, by position and item number. An empty storage has no rows |
| `plots` | The owner of each claimed plot, by player name, and whether it is their home plot. Positions count plots |
| `allowed` | Who may change the land of an owner, both by player name |
| `cut_trees` | The trees of forests that were cut, by the lowest block of the trunk, and at which step of the world each grows back |
| `shorn_animals` | The animals without wool, by the plot of their herd and their number in it, and at which step of the world each has it back |
| `accounts` | The permanent number, the name, and the hash of the token of everyone who used an invite code |
| `invites` | Every invite code: its number, its hash, the existing name it is for, if any, when it was made in seconds since 1970, and whether it is open, used or taken back |

`PRAGMA application_id` marks the file as a world of this game, and `PRAGMA user_version` is the
version of the format, now 8. To change the format, add a step to `MIGRATIONS` and never edit an
old one. A step can be empty if only older games must not open the file, as when blocks began to
face a way. The simulation never reads `accounts` and `invites`. The code is in
`crates/server/src/logins.rs`, on a connection of its own. Also add a small world of the new version to `crates/server/tests/worlds`.

An older file is copied to `world.db.v1-backup` before it is migrated, with its old version in the
name. A backup is never overwritten; the next one ends in `-2`. A file from a newer version is
refused and not changed.

### Copy or delete a world

Stop the server first. While it runs, or after a crash, `world.db-wal` holds the newest changes and
`world.db-shm` belongs to it. `world.db.lock` keeps a second server from using the same world. It
always stays there, holds nothing, and does not block anything once the server has ended.

```
sqlite3 world.db "VACUUM INTO 'copy.db'"                      # copy, also while the server runs
rm -f world.db world.db-wal world.db-shm world.db.lock        # delete, only after a stop
```

Without `sqlite3`, copy `world.db` and, if it exists, `world.db-wal` together after a stop. Never
delete or move only one of them.

## Network

One WebSocket per player, at `/play`, carries all gameplay. Each binary frame holds exactly
one protobuf message: `ClientMessage` to the server, `ServerMessage` to the client.

- The first client message must be `Hello` with the server's protocol version, a name of
  1 to 24 characters and, for a server with [logins](#login), an invite code or a token. The server answers with `Welcome`: the player's ID, where the player
  enters, where new players start, the identity of the world,
  the files of all items, the movement, building and herds files, the world's block numbers, the
  [clock](#clock), what the player carries and where the player looked when leaving.
- Position updates name the last input they include and hold the player's own exact state,
  so that the client can predict its movement. Everything that this input changed was sent before,
  so a client knows by then whether an action worked.
- When someone changes a block right where a player walks, the client hears of it later than the
  server applies it, and has moved on without it. This cannot be avoided, so the server's next
  positions move the player once: in the test by up to 1.4 blocks with a round trip of 100 ms and
  2.1 with 300 ms, and further over a deep hole. The view does not jump but gets there within
  0.1 s. Only a correction of more than 4 blocks jumps. The test is in
  `crates/client/src/game/prediction/tests/busy_builder.rs`.
- An inventory is always sent as a whole, after each change.
- `Animals` holds each animal that started to walk, was shorn or has its wool back. Those of a herd also
  come after the column of its plot, and the client drops them with that column.
- An input can dig, shear an animal, place, craft, turn a door, or open, use or close a storage. `TurnDoor` says
  whether the door should be open afterwards, so that two players who press at the same time
  want the same. `Craft` names a recipe by its place in the catalog that the server sent, and how many times to make it. The server makes all of them or, if the recipe does
  not exist, something is missing or they do not fit, nothing.
- An input also claims a plot (`claim_plot`) or gives one up (`give_up_plot`). A plot can only be
  claimed if the server has sent its column. `AllowPlayer`, which allows and removes people, is a
  message of its own, because it has nothing to do with where the player is.
- `Estates` holds everything that belongs to some players, and replaces what the client knew about
  them. `Refused` for land does not name the owner, because the client can look it up.
- The server remembers one open storage for each player. To open one, the player must look at it,
  and for each move of items it must still be there and in reach. Otherwise the server closes it
  and says so with `StorageClosed`.
- `StorageContents` always holds everything in a storage. Whoever has it open gets it after
  opening and after each change by anyone. If an input to open one is handled and nothing came, it
  was not opened.
- An input with `Flight` flies, which only the server of a solo game allows. A flying player whose
  inputs stop stays in the air.
- **`Refused` says why the server did not do what an input asked for,** with a reason from the list
  `Refusal`. It comes before the positions with that input. An action refuses with `Player::refuse`,
  and only the newest refusal waits for a player, so nobody can fill their own queue. To add a
  reason, add it to the list and its text to `hud.rs`, and raise `PROTOCOL_VERSION`, because a client
  drops the connection at a reason that it does not know.
- An action that is late or makes no sense, such as a block that the player does not look at, gets no
  answer, because the player can do nothing about it. The client finds the block with the same rules,
  so that is rare. Placing a block where the player's own body is gets none either, because jumping
  and placing below is ordinary play.
- A client message can be at most 64 KiB and a server message at most 4 MiB. Larger ones are
  rejected before they are buffered.
- The server closes a connection that breaks the protocol and gives a short reason. Other
  players are not affected.

| Close code | Meaning |
|---|---|
| 1003 | Text instead of binary |
| 1007 | Message cannot be decoded |
| 1008 | Broken protocol rule, such as a missing hello, a bad name, a login that does not work or a version mismatch. Also when someone else joins as the same player |
| 1009 | Message too large |
| 1011 | The server cannot check logins, for example because its disk is full |
| 1013 | Too many wrong invite codes. Trying again later can work |

- A player whose connection takes more than 10 seconds to accept one message, or to deliver land, is
  disconnected.
- Neither side sends keepalives. Inputs and position updates keep a joined player's
  connection busy. The server's pings only measure when land has arrived.
- With 20 bots walking near each other, each received about 1 MB when joining and then
  14 kB/s.
- With 100 ms of delay, jitter and 5 Mbit/s, a player among 19 others who walk and build got
  positions at least every 0.13 s, and no prediction was wrong. At 256 kbit/s, land took 45 s to
  arrive, and until then positions came at least every 0.6 s and were 0.7 s old. The tests are in
  `crates/client/src/game/session/tests/slow_line.rs`.

**Why not gRPC:** VMs on exe.dev have no public IP, and traffic arrives through an HTTPS
proxy. That proxy forwards HTTP/1.1 only, and gRPC needs HTTP/2. A WebSocket through the
proxy worked, with a median round trip of 73 ms, and survived 45 seconds idle.

**Decision: the shared server runs on exe.dev.** Measured on 2026-12-24 from New York to a VM
in California (2 vCPU AMD EPYC 9554P, 2 GB), through its HTTPS proxy:

- Four walking bots stayed connected for 2 hours without a disconnect. One of them sent no
  pings of its own for an hour at a time. The round trip was 74 ms at the median and 124 ms
  at p99.
- Each joined with 1 MB in 2.2 s, then received about 4 kB/s.
- 20 walking bots for a minute: 13 kB/s each, 3% of one core, 119 MB of memory.
- In 2 hours the server used 53 s of processor time. It was late once, by 108 ms, while its
  own step took 0.1 ms, so the delay came from outside the program.
- Not tested: a connection that carries nothing at all. Players always receive positions, so
  this does not happen in play.

If exe.dev stops working for us, the server moves to an AWS EC2 instance in Jake's account.
EC2 has a public address, so clients connect directly and the game code stays the same. The
client must reconnect and resume cleanly on either host.

## Login

The game port has to be public for friends to connect, so the game does its own login. A
player redeems a single-use invite code and gets a random token, which the server stores
only as a hash.

```
cargo serve                                        # a server that needs logins
cargo serve invite new                             # make a code for a new player
cargo serve invite new --name Ann                  # or for one who is in the world already
cargo serve invite list                            # all codes, without their letters
cargo serve invite revoke 3                        # take back code 3
cargo play --server <url> --name Ann --invite      # join with a code, which the game asks for
cargo play --server <url>                          # join from then on
```

- The commands for codes use `world.db`, or another file with `--world`. They work while the server
  runs, and never migrate a world. The server looks up a code or token in the file each time.
- **A code** has 100 random bits, works once and for 7 days. Using it up, making the account and storing
  the hash of the token are one transaction, which is on the disk before the player is welcomed. If
  the connection breaks right then, the player has no token and needs a code for their name.
- **A name belongs to one account.** A code for a new player gives no name that has an account or
  anything in the world, whether in upper or lower case. A code for an existing name replaces its
  token, and whoever plays with the old one is disconnected.
- A new name has only letters, digits, spaces, `-`, `_`, `'` and `.`, so that nothing in it is invisible.
  Names from before stay as they are.
- **Failures** are all answered after a second, with one text for all bad codes and one for all bad
  tokens. After 20 wrong codes in a minute, from everyone together, no code is tried until the minute
  is over. Tokens still work then.
- **At most 128 connections can be joining.** One more closes the oldest of them, but only
  after 0.25 s, which is enough for the client to say hello. So neither idle connections nor ones that
  are opened again and again keep players out. A login that is being
  checked is never cut off. Wrong codes count as soon as they are tried, also if the connection is
  closed before the answer.
- Everything about a login is decided before the simulation hears of the player, so a failed one never
  disturbs anyone who is playing.
- **The client keeps the token** in `game-client/logins` in the folder where the system keeps the data of
  programs, in a file for each server that only the user can read. With another `--name`, it does not
  use it.
- **Codes and tokens are secret.** They are not in logs, on the screen or in the world file, and the
  protocol messages that hold them leave them out of their `Debug` text. The client sends them only over
  `wss://`, or to its own computer.
- `cargo serve --no-login` lets everyone join under any name. It starts only on an address of this
  computer, or with `--home-network` on one of a private network. **Never use it behind a proxy**, which
  can make even 127.0.0.1 public. Solo games need no logins, because only the client itself joins.

## Client

- Chunks are 32 x 32 x 32 blocks. Meshes are built on background threads. A chunk needs the
  blocks of all neighbors that touch it first, so the world is loaded in whole columns,
  nearest first, up to 8 chunks away.
- Blocks are cubes of 1 m for building and collision, except for slopes, and only look rounded.
  The mesh rounds the edges where no other block follows. Leaves can stick out of their block by
  half a metre.
  Random details depend on the place in the world, never on the chunk or the loading order.
- The shape of a slope follows only from the blocks up to 2 away, so it is neither saved nor sent.
  It also has a part in the empty place below, which is still air for everything but movement and
  looks.
  A block there that could form slopes itself gets the shape of just that part. The mesh and the
  light treat its place as empty then, so a roof is the same with and without such blocks.
  Over a wall, only the mesh is split along the underside: `slopes.rs` cuts the sides of the block
  below there, and adds the part of the wall that is in the place of the slope.
  `slope.rs` in `crates/core` works it out, for movement and for what players point at on both
  sides, and `slopes.rs` in `crates/draw` draws the same shape with sharp edges. Players are boxes that
  stand on the highest place under them. On a slope, people are drawn a little lower, so that
  their feet touch it.
- **Generated trees say more about their blocks than those that players place** (`BlockState::of_tree`).
  A log of a branch has the way that it grows, and is drawn as round wood by `branches.rs` in
  `crates/draw`. Each block draws its part from the blocks around it, and the branch gets thinner
  towards its end. For all but its looks, it is a whole log. Leaves have the color of their tree,
  because a large tree reaches farther than the mesh of a chunk looks. Other leaves, such as those in
  land from before this, take their color from the nearest trunk.
- Two trees never share wood. A branch ends where the trunk of another tree that is as high is nearer.
- Leaves that touch are drawn as one mass. The outer sides of their blocks bend towards a smooth
  shape, which depends only on the blocks up to 3 away and the place in the world. A few single
  leaves stick out, and the outline is pushed back so that it mostly shows around the whole.
  Within about 6 m, a slight tint and faint lines show the blocks.
- There are no textures or model files. The shader paints each pattern from the position in
  the world and the item's colors. `pattern = "lamp"` in an item file is painted by the function
  `lamp` in `crates/draw/src/patterns/lamp.wgsl`. What patterns share is in `shared.wgsl` beside it,
  and `scene.wgsl` adds the lines between blocks and the light. `shaders.rs` joins all files to one
  shader. A new pattern needs its file, its name in `Pattern` in `crates/core/src/catalog.rs`, and a
  line in the list in `shaders.rs`. If a shader has a mistake, the message names the file and line.
- Layers work the same way. `kind = "pebbles"` is painted by the function `pebbles_layer` in
  `crates/draw/src/layers/pebbles.wgsl`, which gets the paint below and returns the new
  one. Where it paints nothing, it leaves what is below, so that all kinds can be mixed. Uneven
  paint, the lines between blocks, light and fading in the distance come by themselves. A new kind
  needs its file, its name in `LayerKind` in `crates/core/src/catalog/layers.rs`, and a line in the
  second list in `shaders.rs`.
- Doors and ladders are put together from boards in `crates/draw/src/joinery.rs`. Of two doors
  of the same kind side by side, the right one is mirrored.
- Columns have three levels of detail, by distance from the player: nearer than 24 m, nearer
  than 80 m, and beyond. They change 8 m later than that in either direction, so that a column
  does not switch back and forth. The old mesh is drawn until the new one is ready.
- The mesh of a chunk is at most 16 MB, whatever players build. A chunk that would need more
  gets less detail, then loses lumps, tufts and flowers, and at last has sharp cubes and flat
  doors and ladders. New
  meshes are only started while those being built or waiting stay below 512 MB.
- Meshes come in pieces of limited size, and each frame uploads only about 512 KB of them, so
  new land does not make a frame late.
- A frame starts with shadow maps, which show the scene as the sun sees it. Then one pass with
  antialiasing draws all that is solid, the sky, the outlines, and glass from far to near.
- Light has flat steps, with pen strokes in the shade. The direction of the sun and the colors
  of light, shade and sky are one value, `Daylight`, given to every frame. The
  colors depend on the height of the sun, and are mixed from a few sets in
  `crates/draw/src/light.rs`.
- The light of the sun and its shadows fade out as it reaches the horizon. While it is down,
  there are no shadow maps, and soft light from above still shows the shape of things. Dusk lasts
  until the sun is 16 degrees below the horizon, which it never is at midsummer.
- Light of blocks takes the shortest way through what is not solid, also around corners, and
  loses 1 for each block. Leaves count as 3; glass, plants, ladders and open doors as nothing. The strongest light
  counts. It is worked out on the threads that build meshes, in `crates/draw/src/glow.rs`, and
  only lifts what is darker, so by day it hardly shows. There are no shadow maps for it.
- For the graphics card, this light is kept in cubes of 16 blocks, and only for cubes that some
  light reaches. Pages with room for 1024 cubes, 12 MB each, are added when needed and never
  copied. After 8 pages, further cubes stay dark.
- Shade by day has one flat color. So that lumps of ore stay round where no sun arrives, such as in
  caves, their paint has a dark, a middle and a light tone there (`lump` in `scene.wgsl`).
- Outlines are the back of the same triangles, moved outwards a little. They get thinner and
  more see-through further away. The shader fades every pattern before it is finer than a
  pixel, or it would flicker.
- There is a sharp shadow map up to 26 m away and a wide one up to 130 m. They only move by
  whole pixels, and only turn in small steps that fade into each other, so that shadows do not
  crawl. So while the sun moves there are four. They stay near the land when the camera is high
  above it.
- Pieces of land are only drawn if the box around their triangles is at least partly in view,
  and into a shadow map only if their shadow can fall on something in view.
- People are built in code from parts and colors in `data/people.toml`, which is built into the
  client. A look follows from the name alone, so the server knows nothing about it. If several
  people have the same name, the lowest ID keeps that look and the others also mix in their ID.
- Each look has one mesh with bones, made once: a fine one up to 12 m away and a simple one
  beyond and for shadows. The graphics card bends it. The shader paints knits, seams and buttons.
- Legs move with the distance covered, so that feet do not slide. The walk is worked out from
  the positions drawn, and the server sends nothing for it. Someone is in the air when no solid
  block is close under their feet.
- Animals (`animal.rs` in `draw`) are made and drawn like people. Their legs follow the distance walked.
  All have one look. Without wool, the line under the mark in the middle of the screen says when it is back.
  `game/animals.rs` works out where each one is, and lets it glide there after a correction.
- Your own body is only drawn while the camera flies.
- The network has its own thread, which checks everything the server sends. The window takes
  the results from a queue and never waits for them.
- A changed block replaces the old one at once, and all chunks that show it are built again:
  those within 1 block, or 2 below it, and within 4 for leaves and doors. The same goes for a
  slope up to 2 blocks away, whose shape can change too. Threads of their own build them ahead of
  new land. They appear in the same frame, so there is no hole or seam between them. The light of
  all chunks that the change can reach is part of this.
- The client finds the block looked at with the same code as the server. It shows how far digging
  is, but only the server changes blocks and items. If the server refuses, digging starts again.
- The pictures of items in the bar are the blocks themselves, drawn once for each game into one
  texture. An item without a block looks like pieces of a block that gives it.
- The crafting menu (`menu.rs`) is built with `egui` only from the catalog and the inventory that
  the server sent. It offers what `crates/core` says is possible. While it is open, the mouse is
  free, and keys do nothing in the game.
- The page of a storage (`storage.rs`) opens when the contents arrive, and closes when the server
  says so or the connection is lost.
- The map (`map.rs`) has a picture with a pixel for each block, from the land that the client has. At
  most 2 plots are drawn in each frame, and again when their blocks, owners or explored parts change.
  The picture goes around: a plot that comes near replaces one that is far away, so that walking on moves
  nothing. The graphics card turns it, together with the player. Deposits are the blocks that cannot be
  dug and are not retired.
- When a plot is drawn, also while the map is hidden, `explored.rs` gets the average color of each 4 x 4
  blocks in it, without its owner, and its deposits. The map of the world is made from that. It is one
  texture of 512 x 512 pixels, made when the player first zooms out. Later, only plots that changed are drawn
  into it, or all of it if there are more than 256.
- The server says where new players start, so the map always knows it. A herd is remembered when its animals
  first come from the server and the middle of its plot is explored. The server never tells of herds that the
  player has not come near.
- `explored.rs` also keeps one bit for each 4 x 4 blocks of the world. The file has these bits, 3 bytes for the
  color of each explored cell, and lines of text for the identity of the world, the start, the deposits and the herds. Files from before have
  only the bits, and are still read. It is saved every 30 seconds and at the end,
  as `game-client/maps/<hash>.txt` in the folder where the system keeps the data of programs. A broken file
  counts as nothing explored. If the server runs another world than the file is about, by its
  identity, the map starts empty. A file from before worlds had one is kept unless its start differs. A solo game without
  a file for its world remembers nothing.
- The page for land (`land.rs`) draws the same map larger, and finds the plot of a click on it.
- `Sign` in `land.rs` tells whose land the player walked onto, but only when the owner changes.
- `page.rs` holds whichever page is open, and has what all pages share: the frame, the header with
  the search, categories, scrolling, buttons and text. To add a page, write a file with a struct for
  what it shows and a `draw` function made of these parts, and add it to `Page`. The compiler then
  lists the places in `page.rs` where the page has to follow the game or hand over a choice. If a
  key opens the page, add a `PageKeys`, use it in `Page::new`, and give it its key in `page_of` in
  `control/keys.rs`. A choice for the server is a field of `Hands`.
- `notices.rs` compares each inventory with the one before to tell what was picked up. The same
  item adds up in one message until 2 seconds after the last. What the player crafts or takes out of a
  storage is not told. What the server refuses is told in the same place, by `reason` in `hud.rs`, and
  stays while the player goes on digging a block that was refused.
- Your own movement is immediate, using the same movement code as the server. Each position
  update starts again from the server's state and repeats the inputs it has not handled yet.
  If the result differs, the view moves there within 100 ms, or at once beyond 4 blocks.
- Other players are shown 150 ms in the past, moving between the last positions received.
  The name is above them within 32 blocks, unless solid blocks or leaves hide the head.
- Without a position update for 5 seconds, the connection counts as lost. The client then
  shows why and joins again after 1, 2, and then every 5 seconds. A player who comes back
  continues in the same place. If the server refuses the client (close code 1008), it does not try again.
- Sounds are made in code (`sound.rs`) from filtered noise. `noise.rs` finds out what there is to
  hear from what the client knows already: changed blocks, the inventory and movement. The server
  sends nothing for it. So a block breaks or is placed when the server says so, while hits,
  steps and landings of your own are heard at once. Only a landing in a hole that the server knew of
  before the client is heard when its next position arrives.
- `audio.rs` plays them on a thread of its own, which opens the sound device and makes six
  variants of each sound at the start. The window only puts what is heard into a queue. At most 24
  sounds play at once, and the nearest go first. When the sum gets too high for the sound device,
  `limiter.rs` turns everything down for a moment. No single sound is that loud.
- Only the window opens the sound device. Without one, the client says so once and stays silent.
  Tests record the sound instead.
- `--sounds <folder>` saves all sounds as WAV files and exits, with a folder for each material
  that has walking, digging and placing.
- `--screenshot` renders a fixed scene to a PNG without a window or a server, so agents can
  look at graphics changes. With `--close`, it shows a small house from close up, which is
  placed by `crates/client/src/close_scene.toml`. With `--eye`, it shows what a standing player
  sees. With `--figures`, it shows people: `line-up` and `walking` from the front, the side and
  the back, and `landscape` a few of them outside. `animals` shows two animals, one with flakes of wool,
  and `herd` a whole herd. With `--building 0`, `animals` also shows when wool is back. `--date 12-21 --time 15:15` chooses the date
  and the time of day, and `--look 225` turns the camera to the southwest.
- `--doors` shows doors, ladders and chests that face all ways, from
  `crates/client/src/doors_scene.toml`. `--roofs` shows roofs of all shapes, from
  `crates/client/src/roofs_scene.toml`.
- `--building 0.6` adds the outline of the block looked at, digging that is 60 percent done, and
  a full bar. `--from x,y,z` and `--pitch` move the camera. `--scale 2` draws the overlay as on
  a screen with small pixels, or in a window of half the size.
- With `--building`, `--menu` shows the crafting menu, and `--menu coal` searches in it.
  `--recipes 200` adds made-up items with recipes, `--scroll 900` scrolls down and `--pointer 1005,220` puts
  the pointer there, and `--drag 860,660` drags from there. `--inventory` shows the inventory and
  takes the same options. `--full` fills the inventory, and `--everything` gives every item without
  limit. Without a page, `--pickups 3` and `--full` show the messages over the bar.
- With `--building`, `--storage storage` shows the page of the item with that ID, and
  `--stored 4988` says how much is in it.
- `--map` shows the small map with made-up owners and players, and `--land 3,1` the large one. The chosen
  plot is that many plots from the one of the camera. `--zoom 3` zooms it out to the whole world, where a few
  made-up walks are explored. With `--building`, `--full` adds a refusal, and `--entered` shows
  the sign for the land where the camera is.
- To look for flicker, add `--motion forward`, `sideways`, `turn` or `sun`. This draws 60
  pictures, such as `name-00.png`. Step through them, or compare each with the next.

- `--start first`, `later` and `refused` show the page to choose a server.

### Choosing a server

`cargo play` starts the client with `--server`, by default the one on this computer. Without `--server`
or `--solo`, as when a friend opens the app, the window first shows a page for the address, the name and
the invite code. It also has a button to [play alone](#playing-alone).

- `start_page.rs` has the page and joins. `start_window.rs` shows it over land that `backdrop.rs` makes
  without a server. Once a server lets the player in, its window and session go on as the game.
- Play alone opens one world with every item, `game-client/world.db` in the folder where the system keeps
  the data of programs, and joins it like a server. If it does not open, the page says why and where it is.
- An address needs no scheme: `play.example.com` becomes `wss://play.example.com/play`, and `192.168.1.5`
  becomes `ws://192.168.1.5:7000/play`. The rules for encryption are the same as for `--server`.
- Whatever goes wrong before the first welcome comes back to the page, and the client stops trying. The
  code is shown as dots, and forgotten as soon as it is sent.
- After joining, `game-client/last_server.txt` in the folder where the system keeps the data of programs
  has the address and the name. The code is only asked for without a login for the address, or
  after the server refused the login. Then the name can be changed too, and the old login stays in its
  file until there is a new one.
- A code goes only to the server that it was typed for.
- If the versions do not fit, the server says which side needs an update, because it knows both.
- Texts name options only if the player started the client with some.

### The app for Macs

`tools/mac-app.sh` makes `target/mac-app/Game.zip`, with the app for Apple and Intel processors and the
first part of [the guide for players](play.md). It needs macOS 12 or later. The script checks the zip file
and publishes nothing. It builds in a folder of its own, so the game can be played meanwhile.

- The client draws the icon: `--preview lantern --icon --screenshot icon.png`.
- The app has no signature from Apple, which needs a paid account. So macOS asks before it opens the app for the
  first time.
- The program contains no paths of the computer that built it. The script checks that too.

### On Windows

`.github/workflows/windows.yml` builds the client there and runs the tests of the client and all that is
in it, also the part of the server that a solo game needs. The server as a program of its own is not tested
on Windows. [How the agents work](workflow.md#windows) says when it runs.

- `tools/windows-app.sh` makes `target/windows-app/Game.zip` in the workflow, with one program and the first
  part of [the guide for players](play.md). The C library is inside the program, so players install nothing.
  The script checks that, and that there are no paths of the computer that built it. The workflow then tests
  the unpacked program, and keeps the zip file for each run.
- The client draws the icon, like on a Mac. The script gives it to the linker.
- A double click opens no terminal. `tell.rs` prints errors if somebody can read them, and otherwise shows
  them in a window. The same goes for the answers to `--help` and `--version`. In a terminal, a program without
  one of its own may not be able to print, but it can always print to a pipe or a file.
- The client draws with DirectX 12 if a graphics card supports it, and otherwise with what `wgpu` finds.
  `WGPU_BACKEND`, such as `vulkan`, chooses something else.
- The shaders are compiled at each start, with DXC. It is part of the program, so the program also works
  outside its folder: the feature `static-dxc` of `wgpu` downloads it, already built, for the build and
  checks its hash. It is from the end of 2023, newer ones only come as a separate file. `Licenses.txt` in the
  zip file is `docs/licenses/dxc.txt`, which must fit a new version.
- If DXC cannot start or the driver does not support shader model 6, the game uses FXC, the compiler of
  Windows. On the runner, that takes two minutes in a release build instead of 3 to 4 seconds, nearly all of
  it for the two fragment shaders of blocks. Debug builds do not optimize the shaders, which is faster.
  `WGPU_DX12_COMPILER=fxc` chooses FXC, and one test does without DXC.
- The runner has no graphics card. Windows then draws with DirectX 12 on the processor, which shows
  that the shaders compile and what the picture looks like, but nothing about speed or drivers.
- `crates/client/tests/windows.rs` plays in a real window with the sound switched on, although there is
  no sound device, and closes it.
- On every system, a test in `crates/draw/src/render.rs` translates the shaders for DirectX 12. Only
  Windows can compile the result.
- `.gitattributes` keeps the ends of lines the same everywhere, because text files are built into the programs.

### Playing alone

`cargo solo` starts the client with `--solo`. The client then runs the game server on a thread
of its own and joins it like any other server, so the rules and the land are the same. The
server listens on 127.0.0.1 only, on a free port that the system chooses, so it does not get in
the way of another server or another solo game. `--seed` chooses the world. Closing the window
ends the world, and nothing is saved unless `--world <file>` names a [file](#saving) for it. If the world cannot start, no window opens and the
terminal shows why.

`--people 12` lets that many people stroll around near the player, from 1 to 20. It is only for
testing the graphics, such as `cargo solo --people 12`. They join over the network like any
other player, all on one thread of the client. The client tells them where its player is, because
the server does not show players who are far apart to each other. So people left behind come
back once the player stops. They see no land: someone who gets nowhere jumps, and then walks
another way. Someone who loses the connection joins again in the same place. Someone who is
trapped for a minute joins again at spawn with a new name, such as "Fern 2".

F starts and stops flying, only in a solo game. `movement::step` in `crates/core` moves a flying
player too, with the same box as on foot, and the client predicts it in the same way. So hands,
pages and sounds need nothing of their own. Flying itself is silent. An open page stops the player
in the air, and the flight goes on after it. Where the land has not arrived, the player waits, also
above the world. When the flight ends, the player falls from there. Who leaves while flying starts
to fall at the same place when they come back.

T goes on to the next sunrise, midday, sunset or midnight of the date in the world, only in a solo
game. The client adds the part of a day that was skipped to each clock from its server, which does
not know about it, so the date stays the same and nothing is saved. A moment less than a minute of
the world away counts as reached. The status in the corner says which one it is for 2 seconds.

### Playing on one Mac

Run each of these in its own terminal, and stop the server with Control-C:

```
cargo serve --no-login
cargo play --name Ann
cargo play --name Ben
```

The names must differ, because a second player with the same name takes over from the first.
Both players start at the same place, so walk away and look back to see the other one. More
players can walk around on their own: `cargo run -p game-bot -- --bots 5 --duration 60`.
With `--build`, the bots stay at the start and dig and place blocks instead.

With `--claim`, a bot claims the plots that it walks over, as far as the rules allow, and prints the
answers. Then its land can be tried out in the game. `--allow Ann` lets Ann change it, if she has
played in that world before: `cargo run -p game-bot -- --claim --allow Ann --duration 60`.

The server uses port 7000. AirPlay on a Mac uses the same port, so without a server, the
client may say that something answered with status 403. To use another port:

```
cargo serve --no-login --listen 127.0.0.1:7100
cargo play --server ws://127.0.0.1:7100/play
```

### Playing at home

Two computers in a home network can play together without codes and certificates. Start the server
with the address of its computer in that network, such as:

```
cargo serve --no-login --home-network --listen 192.168.1.5:7000
cargo play --server ws://192.168.1.5:7000/play --name Ann
```

Everyone in that network can then join under any name. The client connects without encryption only to
such private addresses and to its own computer, and never sends a code or token there.

## Assets

The game has no image files: the client draws everything by code. An earlier set of 16 px pixel
art textures and the tool that made them were removed, and their last version is in commit
`8f95741`.

## Hosting

- Development: everything runs on the Mac.
- Shared server, first choice: one exe.dev VM. The listed personal plan is $15 a month for 2 vCPU, 4 GB
  memory, 100 GB disk and 200 GB outbound traffic.
- Fallback: one small EC2 instance. The server then handles its own TLS certificate, only
  the game port and SSH are open, and cost is checked before creating it.
- The server is one program and one file, so moving hosts means copying both.
- Scripts in `tools/server` deploy, back up and restore, and only Jake runs them for the real
  server. [Run the shared server](deploy.md) says how, and what happens if something fails.
- `./check.sh` tests them with stand-ins. `tools/server/test-in-container.sh` runs them against
  Ubuntu with systemd in a local container, and so does CI.
- AWS resources are Terraform in the separate `jacoberrol/infrastructure` repo, as a new
  `aws/management/game` stack: an image bucket (milestone 1) and a backup bucket
  (milestone 3), each with its own narrow credentials.
- Client downloads will use S3 and CloudFront. Open question: share the existing downloads
  site or give the game its own.
- Build the server for x86-64 Linux. exe.dev does not document the CPU type; the test VM was
  x86-64.
