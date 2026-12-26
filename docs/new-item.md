# Make your own block

You write a small text file, and the game has a new block. You do not need to know how to program.
Here we make a glow stone. It is a stone that shines, and you can craft it.

## Before you start

You need the game on your computer, as the [README](../README.md) says, and two things:

- **A terminal**, opened in the folder of the game. You type commands there.
- **An editor for plain text.** On a Mac, TextEdit works after two changes. Choose *Format > Make
  Plain Text*. Then turn off *Edit > Substitutions > Smart Quotes*.

## 1. Look at nothing

Type this in the terminal and press Return:

    cargo preview glow_stone

The first time takes a few minutes. Then a window opens. It says that there is no file
`data/items/glow_stone.toml` yet. Leave the window open. You will see your block grow in it.

`glow_stone` is the ID of the block. Use only small letters, digits and `_` in an ID.

## 2. Give it a name

Make a new file in your editor and write these lines:

```toml
name = "Glow stone"
category = "lighting"
material = "stone"
```

Save it in the folder `data/items` with the name `glow_stone.toml`. The window now shows a small
parcel. The game knows your item, but not how it looks.

- `name` is what players read.
- `category` is where it is in the menu. Use `building`, `lighting`, `machines` or `tools`, or your
  own word.
- `material` is how it sounds: `earth`, `stone`, `wood`, `metal`, `glass`, `cloth` or `leaves`.

## 3. Make it a block

Add these lines at the end and save the file again:

```toml
light = 10
block.solid = true
block.dig = { seconds = 1.0, gives = { glow_stone = 1 } }

[block.look]
pattern = "rock"
colors = ["#ffd37a", "#fff0b8", "#e0913f"]
rounding = 0.15
```

The parcel becomes a yellow stone that turns.

- `light` is how many blocks far it shines, from 1 to 15. The preview does not show this light. You
  see it in the game. Leave the line out if your block should not shine.
- `block.solid = true` means that you cannot walk through it.
- `block.dig` says how many seconds it takes to dig, and what you get.
- `[block.look]` starts the part about the look. All lines about the look go below it, and all other
  lines go above it.
- `pattern` is how it is painted. There is a [list](#patterns).
- `colors` are up to three colors. Search the web for "color picker" to find the text for a color.
- `rounding` is how round the edges are, from 0 to 0.4.

Now play with it. Change a color, save, and look at the window. Try the pattern `"brick"`.

## 4. Make a mistake

Write `rounding = 5` and save. Your block stays in the window, and below it you read:

    glow_stone.toml, line 11: rounding must be from 0 to 0.4
        rounding = 5

It tells you the file, the line and what is allowed. Whenever something is wrong, read this first.
Now change it back to `0.15` and save. The message goes away.

## 5. Say how to craft it

Add this at the end and save:

```toml
[[recipe]]
count = 4
inputs = { stone = 4, coal = 1 }
```

Four stone and one coal make four glow stones. You can use `wood`, `stone`, `ore`, `fiber` and
`coal`.

## 6. Put it on the list

The window says that your item is new. Open `data/published_ids.txt`, go to the end, and add a line
with the ID:

    glow_stone

Save it. The message in the window goes away. Your block is ready.

## 7. Play

Close the window of the preview and start the game:

    cargo solo

- Press E, look for "Glow stone", and craft it.
- Press I, and drag the glow stone into the bar at the bottom.
- Close the page, choose its place in the bar with a number key, and click the right mouse button to
  place it.
- Press T until it is night, and see it shine.

If you want to change it, close the game, change the file, and start the game again.

## The whole file

```toml
name = "Glow stone"
category = "lighting"
material = "stone"
light = 10
block.solid = true
block.dig = { seconds = 1.0, gives = { glow_stone = 1 } }

[block.look]
pattern = "rock"
colors = ["#ffd37a", "#fff0b8", "#e0913f"]
rounding = 0.15

[[recipe]]
count = 4
inputs = { stone = 4, coal = 1 }
```

## Patterns

| Pattern | The three colors |
|---|---|
| `plain` | the block, light patches, dark dots |
| `grass` | light and dark green on top, the soil |
| `dirt` | the block, light patches, dark stones |
| `rock` | the block, light patches, dark patches and cracks |
| `log` | two colors of bark, the wood at the ends |
| `planks` | two colors of boards |
| `brick` | two colors of bricks, a third for a few of them |
| `tiles` | two colors of tiles, a third for a few of them |
| `cloth` | two colors of stripes, the stitches |
| `plates` | the metal, its shine, its dark parts |
| `glass` | the glass, the frame |
| `lamp` | the frame, the light, the light at the edges |
| `chest` | two colors of boards, the lock |
| `leaves` | the leaves, the top, the bottom |
| `plant` | two colors of leaves, the heads |
| `door` | two colors of boards, the handle |
| `ladder` | the rails, the rungs |

## Good to know

- Every other block is a file in `data/items` too. Open one that you like and see how it is made.
  `cargo preview lantern` shows the lantern.
- Never rename or delete a file after others have played with the item, because their worlds need
  it. Write `retired = true` at the top of the file instead. Then nobody can craft it any more.
- There is more that a block can do, such as being a door or holding items. The
  [architecture document](architecture.md#items-and-recipes) lists everything.
