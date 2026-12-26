# Make your own block

You write a small text file, and the game has a new block. You do not need to know how to program.
Here we make a glow stone. It is a stone that shines, and you can craft it.

You need the game on your computer, as the [README](../README.md) says, and a terminal that is
opened in the folder of the game. You type commands there.

## 1. Make the file

Type this in the terminal and press Return:

    cargo preview --new building/glow_stone

The first time takes a few minutes. Then a window opens, and a gray stone turns in it. Leave the
window open. You will see your changes there. It also says that your item is new, which is for step
6.

`glow_stone` is the ID of the block. An ID has only small letters, digits and `_`. `building` is the
folder of the file, and the heading of the block in the menus. The others are `lighting`, `machines`,
`resource`, `terrain` and `tools`. A new folder is a new heading.

## 2. Open the file

The command made the file `data/items/building/glow_stone.toml`. Open it in an editor for plain text. On a
Mac, open a second terminal in the folder of the game and type this:

    open -e data/items/building/glow_stone.toml

You see this:

```toml
name = "Glow stone"
material = "stone"
block.dig = { seconds = 1.0 }

[block.look]
colors = ["pebble", "pebble_light", "pebble_dark"]
rounding = 0.15
layers.light = { kind = "patches", color = 2 }
layers.cracks = { kind = "cracks" }
```

- `name` is what players read.
- `material` is how it sounds: `earth`, `stone`, `wood`, `metal`, `glass`, `cloth` or `leaves`.
- `block.dig` says how many seconds it takes to dig. Then you get the block back.
- `[block.look]` starts the part about the look. All lines about the look go below it, and all other
  lines go above it.
- `colors` are up to three colors, by their [names](#colors). The first is the block itself.
- `rounding` is how round the edges are, from 0 to 0.4.
- Each line with `layers` is something that is painted on the block, here light patches and cracks.
  There is a [list](#layers).

## 3. Make it glow

Change two things and save the file:

1. Write a new line below `material`: `light = 10`
2. Change the colors to `["gold_light", "eggshell", "amber"]`.

The stone in the window turns yellow. `light` is how many blocks far it shines, from 1 to 15. The
preview does not show this light. You see it in the game.

Quotes must be straight, like `"`. If your editor makes them curly, like `“`, the window shows a
message. Then copy a straight one from another line.

Now play with it. Change a color, save, and look at the window. Take away the cracks, or put pebbles
on it with one more line: `layers.pebbles = { kind = "pebbles", color = 3 }`.

## 4. Make a mistake

Write `rounding = 5` and save. Your block stays in the window, and below it you read:

    building/glow_stone.toml, line 8: rounding must be from 0 to 0.4
        rounding = 5

It tells you the file, the line and what is allowed. Whenever something is wrong, read this first.
Now change it back to `0.15` and save. The mistake goes away.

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
material = "stone"
light = 10
block.dig = { seconds = 1.0 }

[block.look]
colors = ["gold_light", "eggshell", "amber"]
rounding = 0.15
layers.light = { kind = "patches", color = 2 }
layers.cracks = { kind = "cracks" }

[[recipe]]
count = 4
inputs = { stone = 4, coal = 1 }
```

## Many similar blocks

One file can hold a family of items: first what they share, and then each of them with its own
lines. This could be `data/items/building/stone_blocks.toml`:

```
material = "stone"
block.dig = { seconds = 1.0 }

[block.look]
layers.light = { kind = "patches", color = 2 }
layers.dark = { kind = "patches", color = 3, strength = 0.5 }
layers.cracks = { kind = "cracks" }

[item.granite_block]
name = "Granite block"
block.look.colors = ["mushroom", "mushroom_light", "mushroom_dark"]
block.look.layers.dark.amount = 0.2
block.look.layers.cracks = false

[item.slate_block]
name = "Slate block"
block.look.colors = ["slate", "steel", "charcoal"]
block.dig.seconds = 2.0

[[item.slate_block.recipe]]
count = 4
inputs = { stone = 4 }
```

- The name behind `item.` is the ID. `cargo preview slate_block` shows that one.
- The lines of an item win over the shared ones. Slate takes 2 seconds to dig, and granite 1.
- An item can change what its family has, but not take it away. Only a layer can be left out, with
  `false`: granite has no cracks. It also has less of the dark patches.
- If an item writes a layer of its family with a `kind`, the whole layer is replaced.
- Items cannot share a name or a recipe.

Make a file of its own for an item that is one of a kind, and a family for items that differ only in
a few lines.

## Colors

The names of all colors are in `data/colors.toml`. Look there first: an item with colors that others
have too fits in with them.

If none is right, try out your own. A color can also be a code, like `"#ffd37a"`. Search the web for
"color picker" to find the code for a color. When you like it, give it a name:

1. Add a line to `data/colors.toml`, such as `lemon = "#f5e663"`.
2. Write `"lemon"` in your item instead of the code.

- A name says how the color looks, not which item has it. Someone who has never seen it should have
  an idea of it, and it should make sense on any other item.
- A name has only small letters, digits and `_`.
- A lighter or darker shade of a color has its name with `_light` or `_dark` behind it.
- Each color has only one name, and each name is used by an item. `./check.sh` looks for both.

## Layers

A block starts with its first color. Then its layers are painted over each other, in the order of the
file. This is rock:

```
[block.look]
colors = ["pebble", "pebble_light", "pebble_dark"]
layers.light = { kind = "patches", color = 2 }
layers.dark = { kind = "patches", color = 3, strength = 0.5, amount = 0.25 }
layers.cracks = { kind = "cracks" }
```

The name behind `layers.` is up to you, with only small letters, digits and `_`. It is only for finding
the layer again. `kind` is what is
painted:

| Kind | What it is | What you can set |
|---|---|---|
| `patches` | large uneven patches | `color`, `strength`, `amount` |
| `cracks` | a few thin lines | nothing |
| `pebbles` | small round stones | `color`, `strength` |
| `boards` | long boards, each with more or less of the color | `color` |
| `bricks` | bricks with dark joints, each with more or less of the color | `color` |
| `tiles` | rows of round tiles, each with more or less of the color | `color` |
| `stripes` | broad stripes of cloth in the color, with folds | `color` |
| `stitches` | stitches along the outer edges | `color` |
| `plates` | a metal plate with rivets and shine in the color | `color` |

- `color` is 1, 2 or 3: the first, second or third of the `colors` of the block. Without it, it is
  the second. A number above the colors that you gave is a shade that the game makes up: 2 is lighter
  than the first color, and 3 is darker.
- `strength` is from 0 to 1. With 0.5, half of what is below shines through. Without it, it is 1.
- `amount` is how much of the block has patches, from 0.1 to 0.9. Without it, it is half of the
  block.

You can mix all kinds. A layer covers only what it paints, and dark lines such as joints stay on top.
Moss on bricks is one more line:

```
[block.look]
colors = ["mushroom", "mushroom_light", "moss"]
layers.bricks = { kind = "bricks", color = 2 }
layers.moss = { kind = "patches", color = 3, amount = 0.2 }
```

A block has at most 8 layers. Without any, as `layers = {}`, it is smooth.

## Patterns

Some blocks cannot be made from layers. They have a line like `pattern = "log"` instead. A block has
layers or a pattern, but not both.

| Pattern | The three colors |
|---|---|
| `plain` | the block, light patches, dark dots |
| `grass` | dark and light green on top, the soil |
| `log` | two colors of bark, the wood at the ends |
| `glass` | the glass, the frame |
| `lamp` | the frame, the light, the light at the edges |
| `chest` | two colors of boards, the lock |
| `leaves` | the leaves, the top, the bottom |
| `plant` | two colors of leaves, the heads |
| `door` | two colors of boards, the handle |
| `ladder` | the rails, the rungs |

How each pattern is painted is in a file with its name in `crates/draw/src/patterns`, and each kind
of layer in `crates/draw/src/layers`.

## Good to know

- Every other item is in the folders of `data/items` too. Open one that you like and see how it is
  made.
  `cargo preview lantern` shows the lantern.
- Never change an ID or delete an item after others have played with it, because their worlds need
  it. Write `retired = true` in its first lines instead. Then nobody can craft it any more. You can
  move an item to another folder or into a family, as long as its ID stays the same.
- `block.solid = false` makes a block that you can walk through. `gives = { stone = 1 }` in
  `block.dig` makes it leave something else than itself.
- There is more that a block can do, such as being a door or holding items. The
  [architecture document](architecture.md#items-and-recipes) lists everything.
