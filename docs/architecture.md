# Architecture

One Rust server process, one SQLite file, one native Rust client. No game engine.

## Stack

| Part | Choice | Why |
|---|---|---|
| Language | Rust for client and server | Game rules are written once and shared |
| Graphics | `wgpu` + `winit` | Uses Metal on macOS; also runs on Windows and Linux |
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
data/                blocks, recipes, world generation, economy numbers
assets/              finished textures and their prompts
crates/core/         chunks, world generation, movement, recipes, economy; no I/O
crates/proto/        generated protocol code
crates/server/       simulation loop, network, SQLite
crates/client/       window, rendering, input, UI
crates/bot/          headless client for tests and load
tools/assets/        texture generation pipeline
docs/                these documents
```

## Items and recipes

New items and recipes must be easy to add. The code never names a specific item; it reads
a catalog from `data/`.

```toml
[[item]]
id = "lantern"
name = "Lantern"
category = "lighting"
texture = "lantern"
block = { solid = true }
light = 12

[[recipe]]
output = { item = "lantern", count = 1 }
inputs = { ore = 1, coal = 1 }
```

- **Behaviors are building blocks.** An item combines behaviors that exist in code, such as
  `block`, `light`, `door`, `tool`, `storage`, `extractor` and `workshop`. A new item using
  existing behaviors needs only data and a texture. A new kind of behavior needs code once,
  and then any item can use it.
- **How a block is drawn is part of `block`.** `look` is `opaque` (the default), `cutout` for
  a cube with see-through pixels, or `cross` for plants.
- **The server sends the catalog, including any textures the client lacks, when a player
  joins.** New items therefore appear without a client update. The crafting menu, market
  and workshops are all built from the catalog.
- **IDs are permanent.** Items have text IDs. Each world saves its own mapping from text ID
  to the compact number stored in chunks, so adding or reordering items never corrupts a
  save. The protocol uses these numbers, never a fixed list of items. Every ID is listed in
  `data/published_ids.txt`, and a test fails if one disappears.
- **Items are retired, not deleted.** A retired item can't be crafted, but existing ones
  still work.
- **Recipes can take any item as input,** and an item can have several recipes. The current
  "raw resources only" rule is a design check that can be relaxed without code changes to
  crafting.
- **CI checks the catalog:** every reference and texture exists, no published ID has
  disappeared, and no recipe creates free coin through NPC trades.

Catalog changes take effect when the server restarts.

## Server

- One simulation thread owns all world state in memory and runs 20 ticks a second.
  Network tasks talk to it through queues, so game logic needs no locks.
- The simulation never waits for the network or for new land. A few other threads generate
  and encode chunks, and all players share one copy.
- If a step runs long, the lost time is skipped, not caught up with a burst of steps.
- Position updates go out 10 times a second and the client smooths between them.
- Players receive only nearby chunks and changes. Chunks are sent as columns, closest first,
  up to 9 columns away: one more than the client draws, because it needs the neighbors.
  They are dropped beyond 11. Players see each other within the same 9 columns.
- The client sends one numbered input per step. The server runs only as many as real time
  allows, saving up to 10 steps for a network hiccup. After that a player without inputs
  still falls. Inputs beyond a short queue are skipped, oldest first.
- Each player has a short queue of outgoing messages. While it is full, position updates are
  skipped, and chunks, drops and player lists wait until there is room.
- The server checks every action: reach, speed, inventory, plot permission.
- Machines and upkeep run on a slow timer, not every tick.

## Saving

- The world comes from a seed. Only chunks that changed are stored, compressed.
- Once a second, everything that changed is written in **one transaction**: blocks,
  inventories, coin and orders together. A crash loses about a second at most, and can
  never duplicate items or coin.
- Coin and item counts are integers. Every coin movement is also written to a ledger.
- Schema changes are numbered migrations. The server backs up the file before migrating.
- Litestream copies the database continuously to a private, versioned S3 bucket.

## Network

One WebSocket per player, at `/play`, carries all gameplay. Each binary frame holds exactly
one protobuf message: `ClientMessage` to the server, `ServerMessage` to the client.

- The first client message must be `Hello` with the server's protocol version and a name of
  1 to 24 characters. The server answers with `Welcome`: the player's ID, the spawn point,
  the text of the catalog and movement files, and the world's block numbers.
- Position updates name the last input they include and hold the player's own exact state,
  so that the client can predict its movement.
- A client message can be at most 64 KiB and a server message at most 4 MiB. Larger ones are
  rejected before they are buffered.
- The server closes a connection that breaks the protocol and gives a short reason. Other
  players are not affected.

| Close code | Meaning |
|---|---|
| 1003 | Text instead of binary |
| 1007 | Message cannot be decoded |
| 1008 | Broken protocol rule, such as a missing hello, a bad name or a version mismatch |
| 1009 | Message too large |

- A player whose connection takes more than 10 seconds to accept one message is disconnected.
- Neither side sends keepalives. Inputs and position updates keep a joined player's
  connection busy.
- With 20 bots walking near each other, each received about 1 MB when joining and then
  14 kB/s.

**Why not gRPC:** VMs on exe.dev have no public IP, and traffic arrives through an HTTPS
proxy. That proxy forwards HTTP/1.1 only, and gRPC needs HTTP/2. A WebSocket through the
proxy worked, with a median round trip of 73 ms, and survived 45 seconds idle.

**Main technical risk: long connections on exe.dev.** Connections lasting 2 hours are still
untested; issue #4 will record the result. If they fail, the server moves to an AWS EC2
instance in Jake's account. EC2 has a public address, so clients connect directly and the
game code stays the same.

The client must reconnect and resume cleanly on either host.

## Login

The game port has to be public for friends to connect, so the game does its own login. A
player redeems a single-use invite code and gets a random token, which the server stores
only as a hash.

## Client

- Chunks are 32 x 32 x 32 blocks. Meshes are built on background threads, merging
  matching faces. A chunk needs the blocks of all neighbors that touch it first, so the
  world is loaded in whole columns, nearest first, up to 8 chunks away.
- Textures are one array, read from `assets/textures/`. A missing one gets a generated
  placeholder. There are no model files. Players are simple textured boxes built in code.
- The network has its own thread, which checks everything the server sends. The window takes
  the results from a queue and never waits for them.
- Your own movement is immediate, using the same movement code as the server. Each position
  update starts again from the server's state and repeats the inputs it has not handled yet.
  If the result differs, the view moves there within 100 ms, or at once beyond 4 blocks.
- Other players are shown 150 ms in the past, moving between the last positions received.
  Each is a box in a color that depends on the ID, with the name above it within 32 blocks.
- Without a position update for 5 seconds, the connection counts as lost. The client then
  shows why and joins again after 1, 2, and then every 5 seconds. A player who comes back
  starts at spawn. If the server refuses the client (close code 1008), it does not try again.
- `--screenshot` renders a fixed scene to a PNG without a window or a server, so agents can
  look at graphics changes.

### Playing on one Mac

Run each of these in its own terminal, and stop the server with Control-C:

```
cargo serve
cargo play --name Ann
cargo play --name Ben
```

Both players start at the same place, so walk away and look back to see the other one. More
players can walk around on their own: `cargo run -p game-bot -- --bots 5 --duration 60`.

The server uses port 7000. AirPlay on a Mac uses the same port, so without a server, the
client may say that something answered with status 403. To use another port:

```
cargo serve --listen 127.0.0.1:7100
cargo play --server ws://127.0.0.1:7100/play
```

## Assets

Finished 16 px textures are tiny, so they live in git next to the code that uses them.
Large raw AI images do not. They go to a private S3 bucket.

1. Add an entry with a prompt to `assets/manifest.toml`.
2. The tool calls the image provider and saves the raw result outside git.
3. A script shrinks it to 16 px, maps it to the shared palette and checks that it tiles.
4. The finished PNG is committed.

Steps 2 and 3 are one command. It makes every texture that has no finished file yet, and
never spends more than the maximum given:

```
cargo run -p game-assets                      # show the plan and estimated cost
tools/secret.sh run retro-diffusion cargo run -p game-assets -- --max-cost 0.50
cargo run -p game-assets -- --reuse-raw       # redo every texture that has a raw image, free
```

Providers may return a solid image even when asked for a see-through background. For a texture
marked `transparent`, `clear` in the manifest lists colors of the raw image that become fully
see-through before the palette step. A color the raw image does not contain is an error. A
`transparent` texture that ends up with no see-through pixels is not written; add `clear` and
finish the same image with `--reuse-raw`, which is free.

Each paid request is saved in `assets/raw/` before it is sent, so an interrupted run does not
pay twice. The next run collects an image that was already ordered, for free, or sends a
request that got no answer again with the same ID, which the provider charges only once. It
does that for up to an hour and counts it toward the maximum. If it cannot tell what
happened, it does not pay for that texture, and names the file to delete to allow it. Only one
copy can pay at a time in a checkout.

A run stops when an image it paid for cannot be used. The provider's reply is kept in
`assets/raw/`. An image that only breaks a rule, such as tiling, is skipped, and the next paid
run buys a new one.

It also draws every finished texture on `assets/raw/sheet.png`. Raw images and what each one
cost stay in `assets/raw/`, which git ignores. After a paid run, copy them to the bucket:

```
aws s3 sync assets/raw/retro-diffusion s3://game-images-220580890051-us-east-1/retro-diffusion
```

The provider is swappable. We will compare several on the same 10 blocks before choosing.
Until then, generated placeholder textures are used, so art never blocks code.

## Hosting

- Development: everything runs on the Mac.
- Shared server, first choice: one exe.dev VM. The listed personal plan is $15 a month for 2 vCPU, 4 GB
  memory, 100 GB disk and 200 GB outbound traffic.
- Fallback: one small EC2 instance. The server then handles its own TLS certificate, only
  the game port and SSH are open, and cost is checked before creating it.
- The server is one program and one file, so moving hosts means copying both.
- Deploy with a script: build, copy over SSH, back up, restart, check health.
- AWS resources are Terraform in the separate `jacoberrol/infrastructure` repo, as a new
  `aws/management/game` stack: an image bucket (milestone 1) and a backup bucket
  (milestone 3), each with its own narrow credentials.
- Client downloads will use S3 and CloudFront. Open question: share the existing downloads
  site or give the game its own.
- Not documented by exe.dev: the VM's CPU type. Check it before setting up builds.
