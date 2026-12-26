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
pattern = "rock"
colors = ["pebble", "pebble_light", "pebble_dark"]
rounding = 0.15
```

- `name` is what players read.
- `material` is how it sounds: `earth`, `stone`, `wood`, `metal`, `glass`, `cloth` or `leaves`.
- `block.dig` says how many seconds it takes to dig. Then you get the block back.
- `[block.look]` starts the part about the look. All lines about the look go below it, and all other
  lines go above it.
- `pattern` is how it is painted. There is a [list](#patterns).
- `colors` are up to three colors, by their [names](#colors).
- `rounding` is how round the edges are, from 0 to 0.4.

## 3. Make it glow

Change two things and save the file:

1. Write a new line below `material`: `light = 10`
2. Change the colors to `["gold_light", "eggshell", "amber"]`.

The stone in the window turns yellow. `light` is how many blocks far it shines, from 1 to 15. The
preview does not show this light. You see it in the game.

Quotes must be straight, like `"`. If your editor makes them curly, like `“`, the window shows a
message. Then copy a straight one from another line.

Now play with it. Change a color, save, and look at the window. Try the pattern `"brick"`.

## 4. Make a mistake

Write `rounding = 5` and save. Your block stays in the window, and below it you read:

    building/glow_stone.toml, line 9: rounding must be from 0 to 0.4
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
pattern = "rock"
colors = ["gold_light", "eggshell", "amber"]
rounding = 0.15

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
pattern = "rock"

[item.granite_block]
name = "Granite block"
block.look.colors = ["mushroom", "mushroom_light", "mushroom_dark"]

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
- An item can change what its family has, but not take it away.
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

## Patterns

| Pattern | The three colors |
|---|---|
| `plain` | the block, light patches, dark dots |
| `grass` | dark and light green on top, the soil |
| `dirt` | the block, light patches, dark stones |
| `rock` | the block, light patches, dark patches |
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

How each pattern is painted is in a file with its name in `crates/draw/src/patterns`.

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
