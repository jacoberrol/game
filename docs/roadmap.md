# Roadmap

Each milestone ends with something Jake can run and judge. Only the next milestone is
broken into issues, because playtesting will change later ones.

| # | Milestone | Done when |
|---|---|---|
| 0 | **Foundations** | A test change goes from issue to merged through the agent flow, and the exe.dev connection question is answered |
| 1 | **Walk around** | Two clients on the Mac walk the same generated world and see each other |
| 2 | **Build** | Players dig, place, craft and store items, and everything survives a server restart. A new item can be added with only data and a texture, and it appears in an existing world without a client update |
| 3 | **Claim land** | Plots protect builds, and friends can join the exe.dev server by invite |
| 4 | **Trade** | NPC, market and direct trades work, and the free-coin test passes |
| 5 | **Automate** | An extractor-to-market chain earns coin while its owner is offline |
| 6 | **Pressure** | Upkeep, decay and auctions run, tuned with a simulated 20-player, 60-day economy |

The design is only proven at milestone 6, when upkeep meets automation. Avoid polishing
before then.

## Milestone 0 issues

1. Rust workspace, pinned toolchain, `check.sh`, CI
2. `CLAUDE.md`, agent definitions, `/work` skill, labels, issue template, branch rules
3. Minimal protocol with a server and bot that exchange messages
4. Test the bot against an exe.dev VM: does a WebSocket connect, does it last 2 hours,
   what is the delay; if it fails, choose EC2 and record the decision

## Milestone 1 issues

1. Core: item catalog with permanent IDs, chunks, coordinates
2. Core: world generation with regions and deposits
3. Core: movement and collision
4. Client: window, camera, `--screenshot`
5. Client: chunk meshes and textures, with placeholders
6. Server: simulation loop, joining, nearby chunk streaming
7. Client: networking, movement prediction, other players
8. Assets: texture tool and provider comparison (needs API keys from Jake)
