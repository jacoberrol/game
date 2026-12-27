# Game design

An open-world voxel game about building an estate and keeping it. You gather, build,
automate and trade. The bigger your estate, the more it costs to maintain, and land you
cannot maintain goes to your rivals.

Items marked **(chosen by Jake)** came from the design session. Everything else is a
proposed default. All numbers are first guesses, live in `data/*.toml`, and will be tuned.

## Decisions

| Topic | Decision |
|---|---|
| World | 1 m voxel blocks, dig and place **(chosen by Jake)** |
| Size | Finite, 2048 x 2048 m, 128 m tall **(size chosen by Jake; height proposed)** |
| Time | A day lasts 2 real hours, and the season is that of the real date **(chosen by Jake)** |
| Players | Up to ~20 at once in one world **(chosen by Jake)** |
| Core loop | Build and trade, with pressure from estate upkeep **(chosen by Jake)** |
| Conflict | Land claims, no PvP; competition is economic **(chosen by Jake)** |
| Missed upkeep | Grace period, decay, then auction **(chosen by Jake)** |
| Automation | Linked machines, no conveyor belts **(chosen by Jake)** |
| Offline | Estate keeps running; production stops when storage is full **(chosen by Jake)** |
| Economy | Player market, with NPCs setting a price floor and ceiling **(chosen by Jake)** |
| Resources | Wood, stone, ore, fiber, coal **(chosen by Jake)** |
| Sound | Short, soft effects without a melody, made by code **(chosen by Jake)** |
| Art | Storybook: softly rounded blocks, soft and leafy tree tops in several shapes, small 3D plants, and warm, uneven paint with pen lines **(chosen by Jake)** |

Not in the first version: combat, monsters, hunger, death, farming, music, background sounds such
as wind and birds, mobile clients.

## Day, night and seasons

- The sun moves as at 54 degrees north, between the Netherlands and Denmark **(northern Europe
  chosen by Jake)**. At midsummer it is up for 17 of 24 parts of a day and gets 59 degrees high.
  At midwinter that is 7.4 parts and 12.5 degrees.
- North is fixed. The sun rises in the east, is in the south at noon and sets in the west. It
  rises and sets farther north in summer and farther south in winter.
- Midnight in the world is at every even hour in UTC, so noon is at every odd hour.
- Dusk is long, and nights at midsummer stay pale. Nights are dark in mood, but players can
  still walk, build and tell blocks apart.
- **Only light follows the days of the world.** Upkeep, auctions, NPC limits and all other
  economic rules count real days.
- The sun moves on while the server is down. Upkeep, machines and cut trees do not.

## How people look

- People are tall and slim, with small hands, sturdy boots and **no face (chosen by Jake)**. Hair,
  clothes and feet show where they look. They have the ink lines and flat shade of the world.
- Everyone is as big as the space they take up: 0.6 m wide and 1.8 m tall. Swinging hands and
  feet can reach up to 0.15 m out of it.
- There are ten skin tones, from pale to deep brown. All are equally likely, and none goes with
  certain hair or clothes. Hair differs in style, texture and color.
- Clothes are clean, simple and for everyday: knitted sweaters, shirts, wool coats, rain
  jackets, scarves, hats, trousers and boots in muted colors. No logos, folk costumes or uniforms.
- A look follows from the name, so someone always looks the same. Among twenty people, hardly
  ever do two have the same top color, hair and extra.
- Legs and arms swing as fast as someone walks, and settle within a moment of stopping.
- People stand at ease: elbows a little bent, and more weight on one leg. How exactly, and where
  the head turns, follows from the name too.
- NPC traders will be made from the same parts, so they belong to the same world.

## Resources, deposits, forests and herds

Players gather by hand anywhere. Machines work only where their resource is:

| Resource | Where machines will work |
|---|---|
| Ore, coal | On a **deposit**: a marked rich spot of one resource that never runs out |
| Fiber | At a **herd** |
| Wood | In a **forest** |
| Stone | On any rock of one's own land, because stone is under every plot |

Wood has no deposits, because it comes from trees that grow back, and stone has none either
**(chosen by Jake)**. Fiber comes from herds of animals and from single plants.

Ore and coal are clustered by region, herds and forests are spread, and each quarter of the world lacks
one of the four. So no single area has everything and players have reasons to trade. Only the forest
and the herd near the start can also be in the quarter that has no others.

These places matter because plain land will not be scarce. The world has 4,096 plots, and 20
players with 30 plots each would use only 600. Start with 12 deposits of each kind, 12 herds and 30 forests,
so good ones are worth competing for.

### Forests

- **One forest is 100 to 200 blocks from the start in every world,** and the others are spread over
  three quarters of it. From most places there, the next one is at most about 250 blocks away.
- Most forests are as large as 2 x 2 plots, and every sixth as 3 x 3. They are long rather than round,
  with bays, and do not follow the plots. Where a forest covers a whole plot, that plot has about 40
  trees, where other land has about 4. Players can walk between the trees.
- **Trees have three sizes.** Small ones have a trunk of 4 to 6 blocks and no branches. Middle ones
  have 7 to 11, and a few branches. Old ones have 12 to 18, in a trunk that is 2 x 2 blocks thick, and
  long branches on all sides from low on. Every branch carries leaves of its own. About half of the
  trees in a forest are middle ones, and 2 or 3 on each plot are old. Elsewhere, two of three are small
  and few are old.
- A larger tree has more blocks, so it gives more wood. Branches and leaves start so high that
  players can walk below them.
- **Trees in a forest grow back** some time after the last of their trunk was dug: small ones after
  20 minutes, middle ones after 45, and old ones after 2 hours **(chosen by Jake)**. They come back
  whole, and at the same place. Branches do not have to be dug for that. Leaves and branches that are
  left over become part of the tree again. Single trees elsewhere do
  not grow back, and nobody plants trees.
- A tree needs room. Where it was and one block around it, there may be only what was there when the
  world was made, or nothing, and the ground below the trunk must still be there. So a tree never
  grows into, through or next to a building, and anything built there keeps it away. It does not grow
  into a player either. If something is in the way, it tries again after a minute.
- This is the same on claimed land and at its border.
- The time counts only while the server runs, as for machines, but also with nobody near.
- The numbers are in `data/worldgen.toml`.

### Herds

- **One herd is 100 to 200 blocks from the start in every world,** and the others are spread over three
  quarters of it.
- A herd has 6 animals. They walk around and graze in a meadow, which is one plot without a deposit or a
  forest. They never leave it, and everyone sees them in the same places.
- **Players shear them by hand,** by holding the button for digging for 2 seconds. This gives 4 fiber. The
  animal stands still meanwhile, flakes of wool fly, and it gives nothing more for 20 minutes. This time
  counts only while the server runs, but also with nobody near.
- An animal looks the same without its wool **(chosen by Jake)**. Whoever looks at one reads "Shear", or in how
  many minutes its wool is back.
- On claimed land, only those who may change the land can shear.
- Nobody can hurt, move or lose an animal. They walk only where they fit, climb one block at most, and do not
  go through walls. If someone builds where an animal is, it goes to the nearest free place of its plot,
  on top of what is built if there is no other. So nobody can shut a herd out of its plot.
- Players and animals walk through each other.
- The numbers are in `data/herds.toml`, and how many herds there are is in `data/worldgen.toml`.

## Digging, placing and carrying

- Digging by hand takes a time that depends on the block:

| Block | Seconds | Gives |
|---|---|---|
| Grass, dirt | 0.5 | 1 dirt |
| Leaves | 0.5 | nothing |
| Fiber plant | 0.5 | 2 fiber |
| Log | 1.5 | 1 wood |
| Rock | 2.5 | 1 stone |
| Ore vein, coal seam | 3 | 2 ore or coal |
| Rich ore vein, rich coal seam | 3 | 3 ore or coal |
| Lantern | 0.5 | itself |
| Other building blocks | 1 | itself |

- **Digging deep pays (chosen by Jake).** Pockets of ore and coal are larger and more common from 14
  blocks below the ground, and again from 28, where they are also rich. Rich blocks have more and
  larger lumps. In a tunnel, a minute by hand gives about this much, without the time to get down:

| Blocks below the ground | Ore | Coal | Stone |
|---|---|---|---|
| 6 | 3 | 5 | 19 |
| 20 | 9 | 10 | 12 |
| 34 | 17 | 19 | 10 |

- The numbers are in `data/worldgen.toml` and in the files of these blocks. Grass and soil cover
  all rock, so no ore shows at the surface.
- Deposits cannot be dug, because machines need them and they never run out.
- The lowest layer of the world is bedrock, one block thick and much darker than rock. Nobody can
  dig, craft or place it, not even in a solo game with every item. Land there that players
  changed before this layer came keeps its old rock and holes, and nobody falls out of the world.
- Better tools dig 3 times as fast. Carrying them is enough, and only the fastest tool counts.
- Players can carry 1,000 items, all kinds together. What does not fit completely is not added.
- In a solo game, players have every item without limit **(chosen by Jake)**. Placing and crafting
  use nothing up, there is always room, and the best tool counts as carried. The blocks and what
  is put into a storage are real and stay in a saved world. Items taken out of a storage are gone.
  What the player carried before is kept, and there again with the normal rules (`--normal`).
- The bar has 10 places for what a player wants to place quickly, with the keys 1 to 9 and 0
  **(chosen by Jake)**. I opens the inventory, with everything carried by category, a search, and
  the bar below. The player drags items into places, or points at one and presses a number, or
  clicks it for the chosen place. Dragging also swaps two places and empties one.
- Only blocks go in the bar. A new kind goes into the first free place by itself, once. An item
  that ran out keeps its place, drawn faintly. With every item, a new bar starts with what can be
  crafted.
- Players dig and place up to 5 m from their eyes. They point at the first block that is solid
  or can be dug, such as a fiber plant. An open door and a ladder count with their whole block,
  except for someone inside.
- A storage block holds 5,000 items, all kinds together. E opens it, and buttons move 1, 10 or
  everything that fits, both ways. Several players can use one at the same time. It can only be
  dug when it is empty.
- A door is as high as the door blocks placed above each other, mostly two. E opens and closes all
  of it. It stays open while someone stands in it. It opens to the inside, away from where the
  player who placed it stood.
- Holding jump climbs a ladder, 2.5 blocks a second. Without it, players sink as slowly, also from
  the top. A ladder stays if the wall behind it goes.
- Doors and storages face the player who places them, and ladders face away from the wall.
- A block goes in an empty place next to another block, and a solid one never inside a player.

### Roofs

- **Roof tiles laid as steps, each row one block up and one block in, become a smooth slope of
  45 degrees.**
- Ridges, corners, valleys and gable ends close by themselves. Walls, floors, single blocks and
  rows of roof tiles stay whole. When a block next to a slope is placed or dug, the slope changes
  at once.
- The exact rule: a roof tile with nothing solid above it goes down to a side if no roof tile is
  beside it there, and the next one is a step lower on that side or a step higher on the opposite
  side, or at the corner of a roof, diagonally behind it. So the lowest row runs down to its outer
  edge, also against a wall of another kind.
- A single roof tile on a floor of them becomes a small pyramid, and a row of them a small ridge.
  Between two roofs that face each other, a lowest row that both share stays flat.
- **From below, the roof is as smooth as from above.** It is 0.7 m thick, measured straight down,
  and hangs a little into the empty place below each block. Its underside looks like wooden
  boards. On top of a wall or any other block, a roof tile goes down to that block, without a gap.
- **Over a wall, the roof looks as thick as over an empty place,** and the wall seems to go up to its
  underside in a straight line. So a gable that is filled with planks shows one slanted band of roof.
  The part of the tile's place below the band looks like the block below, and the part of that block
  in the band looks like the roof. Both are still whole blocks for everything but the look. Glass,
  doors, chests, lanterns and other blocks that are not a plain cube of one material keep their look.
  Stones that stick out of a deposit are left out where they would reach into the roof.
- **Roofs built by hand look and feel the same.** Players can place a tile only at the side of
  another block, so there are tiles below the ones that are seen. Where the place below such a
  tile is empty, only what hangs from the upper tile is left of it, as if it were not there. It is
  still a tile of its own: digging it gives one item and changes nothing that is seen, because the
  upper tile hangs there too. If it stands on something, it goes down to that. On a wall it looks
  like a part of the wall, and on glass and the like, it looks like the underside where it is seen
  from under the roof. If the tile above it is dug, it becomes a normal tile again.
- Heads stop at the underside. Nothing pushes a player further than they can walk: if a roof
  appears around a head, it lowers them where there is room, and otherwise they can walk out.
- Players walk up and down slopes without jumping, as fast as on flat ground. A whole block still
  needs a jump. If a block below a player becomes whole again, it lifts the player.
- A sloped block is still one block: it is dug like any other, gives back one item, and nothing
  can be placed in the part that is cut off. For light it counts as a whole block, but light goes
  through the place of a tile that only hangs from the one above.
- What hangs below a roof tile belongs to that tile: looking at it means the tile, for digging
  too. The place itself is empty. A block placed against the underside goes into it, takes the
  place of what hangs there, and closes against the tile.
- A block cannot be placed if a roof that it makes would leave a player no room.

## Sounds

- There are sounds for hitting a block while digging, a block breaking, placing, picking something
  up, your own steps, landing after a deep fall, and choosing in the item bar.
- Digging, placing and steps sound like the material: earth, stone, wood, metal, glass, cloth or
  leaves. Digging and placing are dull impacts with some grit, not notes. Only metal rings on
  after a hit **(all chosen by Jake)**.
- Steps are dull and nearly silent, far behind digging and placing: a soft shoe rolls onto the
  ground and does not hit it **(chosen by Jake)**.
- Doors sound like their material being placed. Climbing makes no sound yet.
- A jump makes no sound. Landing after it, or after a drop of one block, is one soft step. From two
  blocks on, a landing starts about as quiet as a step and gets louder with depth.
- Repeated sounds differ a little, so that digging does not sound like a machine.
- The blocks that others dig and place are heard from their direction up to 32 m away, and fade
  with distance. The steps, jumps and landings of others are not heard **(chosen by Jake)**.
- You hear others break a block, but not each hit before that.
- N switches the sound off and on.

## Crafting

Every item is made directly from the five raw resources. There are no intermediate parts.
Better items need more of the same materials.

E opens the crafting menu, unless you look at a storage or a door. It shows what you carry, all recipes by category, and what is missing
for each. You craft anywhere, once or as often as possible with one click, but never more than
you can carry. The player stands still meanwhile.

The menu is meant to grow **(chosen by Jake)**. The table below is only the starting set.
Adding an item or recipe should be a data change, as described in
[architecture.md](architecture.md#items-and-recipes).

| Item | Wood | Stone | Ore | Fiber | Coal |
|---|---|---|---|---|---|
| Planks x4 | 1 | | | | |
| Stone brick x4 | | 4 | | | |
| Glass x4 | | 4 | | | 1 |
| Roof tile x4 | | 3 | | | 1 |
| Cloth block x4 | | | | 4 | |
| Metal block x4 | | | 4 | | 2 |
| Lantern | | | 1 | | 1 |
| Door x2 | 6 | | 1 | | |
| Ladder x4 | 2 | | | 1 | |
| Better tools (faster gathering) | 10 | | 20 | 5 | 10 |
| Storage | 20 | | 5 | | |
| Extractor | 40 | 40 | 60 | 10 | 20 |
| Workshop | 60 | 60 | 40 | 20 | 20 |
| Trade depot | 80 | 80 | 40 | 60 | 20 |

## Estates

- A plot is 32 x 32 m, full height. Only the owner and people they allow can dig, build, open doors
  and use storages on it. Everyone can walk there. For a block at a border, its own place counts.
- The first plot is the **home plot**. It has no upkeep and can never be lost.
- More plots must touch a side of land you already own, or be bought at auction. Claiming will cost
  coin. Until there is coin (milestone 4), a player can have 9 plots, the home plot included.
- Unclaimed land can be edited by anyone.
- The plot where new players start and the 8 around it stay open to all, so nobody can shut them in.
- Only land that the player has seen can be claimed: the game must have sent it, which is up to 11
  plots away. Otherwise a changed client could take any plot in the world, such as a deposit that
  nobody has found.
- A plot cannot be claimed while someone else stands on it. Who built there does not count, so claim
  land before building on it. The first plot is free.
- The owner allows people by name, on all of their land at once. They must have played in the world
  before.
- A plot can be given up, for a claim by mistake. What stands there stays, also storages with what is
  in them, and is open to all. The home plot can only be given up last, and the next claim is then the
  new home. Giving up a plot in the middle can leave land in two parts.
- Plots are claimed and given up on the [map](#map), which shows whose land is where.
  Walking onto land of another owner shows the name for a moment.
- The numbers are in `data/plots.toml`.

### Map

- While playing, a small round map is in the upper right corner. It updates by itself, and where the
  player looks is always up. N, E, S and W are painted on its ring, each on a colored part, and turn
  with it, so that the top of a letter points outwards **(chosen by Jake)**. The one of N is red.
- It shows only land that the player has explored, which is all land within 100 blocks of where they
  have been **(chosen by Jake)**. The rest is gray. The map reaches a little farther, 128 blocks.
- The player is a bright icon of circles around each other with a soft pulse. Other players are quieter ones.
  Those beyond the map are at its edge, in their direction, as far as the server sends them: 9 plots.
- Deposits in explored land have a mark with the first letter of their name and their color. A herd has one
  too, in the middle of its plot.
- Land of the player and of others is colored, but only where it is explored.
- L frees the mouse and makes the map larger, with the borders of the plots and a legend. A click on an
  explored plot shows whose it is, with a button to claim it or give it up. L, M or Escape goes back.
- The wheel zooms the large map out in 3 steps, up to the **whole world**, and in again. The buttons beside
  the map do the same. Zoomed out, it is a square with north at the top. An arrow at the player shows
  where they look. L always starts near the player.
- Zoomed out, the map shows explored land as the player saw it last, all deposits and herds found there, and
  whose land it is now. A flag always marks the start. Only land near the player can be claimed or given up. For
  other land, the map says whose it is.
- Land that was explored before the game remembered its look has the color of sand, until the player comes
  there again.
- M hides and shows the small map. Land is explored meanwhile. Each game starts with the map shown.
- Explored land, its look, its deposits and its herds are remembered on the player's computer, for each server
  and name and for the own world. In a new world at the same address, the map starts empty.
- The numbers are in `data/map.toml`.

### Upkeep

Upkeep is paid in wood, stone and fiber, drawn automatically from estate storage once per
real day. Running machines also burn coal. Cost grows faster than size:

`units per day = 10 x (plots beyond home) ^ 1.4`

| Extra plots | Units per day | Per plot |
|---|---|---|
| 1 | 10 | 10 |
| 4 | 70 | 17 |
| 16 | 485 | 30 |
| 64 | 3,378 | 53 |

Small estates can be kept by hand. Large ones need automation. Upkeep can be prepaid for
up to 30 days, which protects anyone taking a break.

### When upkeep is missed

1. **Days 1-3, grace:** warnings only. Paying the arrears clears everything.
2. **Day 4:** machines stop.
3. **From day 5:** the plot farthest from home goes to a 24-hour public auction, one per
   day, until upkeep is affordable. Paying the arrears cancels any auction without bids.

Buildings and machines transfer with the plot. Storage contents go back to the owner's
home plot. Auction proceeds pay the arrears first and the rest goes to the owner. A plot
with no bids becomes unclaimed.

Upkeep and machine clocks only advance while the server is running, so an outage never
costs anyone land.

## Automation

- **Extractor:** placed on a deposit, in a forest for wood, or on rock for stone. Produces that
  resource and burns coal.
- **Workshop:** turns raw resources into one chosen item.
- **Storage:** holds a limited amount. When full, machines feeding it stop.
- **Trade depot:** posts market orders from storage at prices you set.
- **Links:** connect two machines up to 32 m apart. Goods transfer directly, with no
  visible items on belts.

## Trade and money

- **Market:** players post buy and sell orders. Goods and coin are held when an order is
  posted, so trades always settle, even when a player is offline. 2% fee.
- **NPC traders:** always sell at a high price and buy at a low one. NPC buying has a daily
  limit per resource, so large automated estates cannot create unlimited coin.
- **Direct trade:** two nearby players swap items and coin in a confirm window.
- Coin enters through NPC purchases and leaves through fees, land claims and NPC sales.
- An automated test must prove there is no loop of NPC trades and crafting that makes free
  coin.

## Open questions, answered by playtesting

- Is upkeep motivating, or a chore?
- Does the market work with only 3-5 players online?
- Can new players get a useful deposit or forest once early players hold the best ones?
