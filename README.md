# fots-spawner

In-game item spawner for **Flight of the Swallow** — search, browse, and spawn 334+ items directly into your inventory or onto the floor.

> **Compatibility:** Tested on **Flight of the Swallow v0.23** (Windows). No guarantee of compatibility with other game versions.

## Install

1. Install **[`fots-modloader`](https://github.com/kiklqq/fots-modloader)** ([Download latest](https://github.com/kiklqq/fots-modloader/releases/latest)) (`FotS_Modded.exe` and `modloader.dll`) into your game folder.
2. Download `spawner.dll` from the **[Latest Release](https://github.com/kiklqq/fots-spawner/releases/latest)** and place it in `<GameFolder>/Mods/spawner.dll`.
3. Launch **`FotS_Modded.exe`**, load into a level, and press **`F9`** to open the **Spawner** tab.

## Screenshots

![Spawner F9 item card browser](docs/images/spawner-grid.jpg)

## Features

- **334+ items included:** Finds items from across the entire game (including gear that isn't normally spawned on the ship) and caches the catalog locally for fast browsing.
- **Visual card browser:** 4-column grid inside the `F9` menu with live item icon previews, search bar, category filters (`All`, `Restraints`, `Keys`, `Clothing`, `Containers`, `Tools`, `Weapons`, `Misc`), and a `Show Hidden` toggle.
- **Smart spawning:** Places spawned items straight into a free hand when holdable — or drops them cleanly in front of you with normal physics when both hands are full (or for large containers).
- **Works with Save/Load & Multiplayer:** Spawned items save and load properly in both single-player and co-op sessions (including rare items that normally wouldn't reload from saves).

## Building from Source

Requires Rust (stable, `x86_64-pc-windows-msvc`):

```powershell
cargo build --release
# Output: target/release/spawner.dll
```

---

*Unofficial project — not affiliated with, endorsed by, or associated with the original creator of Flight of the Swallow.*
