//! Pure-Rust Item Spawner plugin (`Mods\spawner.dll`, `load_order = 20`) for `fots-loader`.
//!
//! Indexes all spawnable `Proto.Item` templates (`Proto.Repository.prefabs`, `Proto.ItemKit`,
//! `CharacterTemplate.initialItemKits`, and `Resources.FindObjectsOfTypeAll<Proto.Item>()`) to
//! `Mods\data\spawner\catalog.json`, lazily resolves visible 2D item sprites without holding the
//! runtime mutex across `GetNativeTexturePtr`, and spawns both repository and non-repository items
//! safely on the Unity main thread.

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

pub use plugin::{fots_plugin_info, fots_plugin_init, fots_plugin_shutdown};
