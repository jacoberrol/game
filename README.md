# Game

A multiplayer voxel game about building an estate and keeping it: gather, build, automate
and trade. Early development, macOS first.

You need [Rust](https://rustup.rs), and on Linux also the ALSA headers (`libasound2-dev` on Debian
and Ubuntu). From anywhere in this folder:

    cargo solo     # play alone, without a server

You have every item without limit there, to try crafting and building at once. With
`cargo solo --normal`, you gather what you need, like on a server.

`cargo solo --people 12` adds people who walk around near you, up to 20, for testing graphics.

In a solo game, F starts and stops flying. Fly with W, A, S and D, go up with space and down with
Shift, and faster with Control. Blocks and closed doors stop you like on foot, and you can dig, build
and open everything as usual. Press F again to fall from where you are.

T goes on to the next sunrise, midday, sunset or midnight, also only in a solo game. Time then goes
on normally, and the top left says for a moment which one it is.

A day in the world lasts 2 hours, and the season is that of the real date. To see more, let time
run faster. The date, time and hours of daylight are then on screen:

    cargo solo --day-length 20s                       # watch one day
    cargo solo --day-length 10s --year-length 10m     # watch one year

`--start-date 06-21` starts in midsummer. `cargo serve` takes the same options.

A solo game is not saved. To keep the world, name a file for it:

    cargo solo --world my-world.db

To make a block of your own, follow [Make your own block](docs/new-item.md). You write a small text
file, and a window shows the block while you change it:

    cargo preview lantern     # look at an item that exists

Or play with others on a server:

    cargo serve --no-login    # start a server that only this computer can reach
    cargo play                # start the game, in another terminal

To let friends join, leave out `--no-login` and [make an invite code](docs/architecture.md#login) for
each of them. Friends without Rust can [play with an app](docs/play.md) for Macs, which `tools/mac-app.sh`
makes, or for Windows, which the workflow `windows` makes. Two computers at home can also
[play without codes](docs/architecture.md#playing-at-home).

The server keeps the world in `world.db`. Stop it with Control-C. The architecture document says
how to [copy or delete a world](docs/architecture.md#copy-or-delete-a-world).

The first run compiles everything and takes a few minutes. Add options at the end, for
example `cargo play --name Ann` or `cargo play --help`. You can also
[play with two players on one Mac](docs/architecture.md#playing-on-one-mac).

Click the window to play. Look with the mouse, walk with W, A, S and D, and jump with space.
Hold the left button to dig, and click the right one to place the chosen block. The number
keys and the wheel choose it from the 10 places of the bar. I opens and closes the inventory, where
you drag what you want into the bar. E opens the storage you look at, or otherwise the crafting menu,
and closes them again. It also opens and closes doors. The map in the corner shows the land that you
have explored. M hides and shows it, and L makes it larger, to claim a plot or give one up. The wheel then zooms out to the whole world. Hold space to
climb a ladder. Escape gives the mouse back. N switches the sound off and on.

- [Make your own block](docs/new-item.md)
- [Game design](docs/design.md)
- [Play on a Mac without Rust](docs/play.md)
- [Architecture](docs/architecture.md)
- [Run the shared server](docs/deploy.md)
- [Roadmap](docs/roadmap.md)
- [How the agents work](docs/workflow.md)
