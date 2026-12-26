# fots-spawner

In-game item spawner plugin (`spawner.dll`) for **Flight of the Swallow**, built on [`fots-modloader`](https://github.com/kiklqq/fots-modloader).

> **Status:** Experimental prototype / proof of concept — not a production-grade project. Expect rough edges, bugs, and breaking changes.
>
> **Compatibility:** Tested on **Flight of the Swallow v0.23**; no guarantee of compatibility with other game versions.
>
> *Unofficial project — not affiliated with, endorsed by, or associated with the original creator of Flight of the Swallow.*

## Installation

1. Install [`fots-modloader`](https://github.com/kiklqq/fots-modloader) ([Download latest](https://github.com/kiklqq/fots-modloader/releases/latest)) (`FotS_Modded.exe` + `modloader.dll`) in your game root.
2. Download `spawner.dll` from the **[Latest Release](https://github.com/kiklqq/fots-spawner/releases/latest)** and copy it into `<GameRoot>/Mods/spawner.dll`.
3. Launch `FotS_Modded.exe`, enter a world, and press **`F9`** to open the **Spawner** tab.

## Features & How It Works

- **Full item discovery (334+ items):** Indexes items across `Proto.Repository.prefabs`, `Proto.ItemKit` assets, `CharacterTemplate.initialItemKits`, `ItemGenerator.items`, `replaceOnOwnerChange`, and loaded scene `Proto.Item` templates, cached cleanly to `Mods/data/spawner/catalog.json`.
- **4-column visual card grid:** Paginated (`12` items/page) overlay tab inside the `F9` modloader menu with search, category tabs (`All`, `Restraints`, `Keys`, `Clothing`, `Containers`, `Tools`, `Weapons`, `Misc`), `Show Hidden` toggle, and lazy rate-limited DX11 sprite preview resolution with true aspect-ratio preservation.
- **3-tier main-thread spawning & direct-to-inventory placement:** Instantiates via `GameManager::InstantiateItem(string)` for repository prefabs, `GameManager::InstantiateItem(GameObject)` for pure prefab assets, or `Item::Copy(false)` under an RAII clone guard (preventing `GuidComponent` collisions and stamping canonical `prefabName` for multiplayer compatibility). Places items directly into a worn pocket/bag, built-in inventory, or free hand via `Item::SetOwner`, falling back to normal-physics `Item::DropAt` (gravity enabled, `Continuous` collision) when full or for containers.
- **Save/Load persistence:** Hooks `GameManager::InstantiatePrefab(string)` (`0x83E070`) so all 310 non-Repository spawned items survive saving and loading in both single-player `.sav` files and multiplayer `host_sync.sav`.

## Building from Source

```powershell
cargo build --release
```

Output DLL: `target/release/spawner.dll`.

## License

MIT — Copyright (c) 2026 kiklqq.
