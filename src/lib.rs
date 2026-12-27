//! Pure-Rust Item Spawner plugin (`Mods\spawner.dll`, `load_order = 20`) for `fots-loader`.
//!
//! Indexes all spawnable `Proto.Item` templates (`Proto.Repository.prefabs`, `Proto.ItemKit`,
//! `CharacterTemplate.initialItemKits`, and `Resources.FindObjectsOfTypeAll<Proto.Item>()`) to
//! `Mods\data\spawner\catalog.json`, lazily resolves visible 2D item sprites on the Unity main
//! thread via `fots-sdk`, and spawns both repository and non-repository items safely into player
//! inventory/hands or in front of the player.

pub mod catalog;
pub mod icons;
pub mod plugin;
pub mod rvas;
pub mod search;
pub mod spawn;
pub mod ui;
pub mod unity_ops;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_spawn;

fots_modloader_sdk::export_plugin!(plugin::SpawnerPlugin);
