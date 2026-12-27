//! Safe `fots_modloader_sdk::Plugin` integration (`Mods\spawner.dll`, `load_order = 20`, tab `"Spawner"`).

#![forbid(unsafe_code)]

use crate::catalog::{
    CATALOG_FILENAME, CatalogCache, CatalogEntry, merge_catalog_entries, scan_full_item_catalog,
};
use crate::icons::{IconCache, MAX_RESOLVES_PER_FRAME, resolve_item_icon_live};
use crate::rvas::LiveItemTemplate;
use crate::spawn::{
    clear_instantiate_prefab_trampoline, install_instantiate_prefab_hook,
    spawn_item_in_front_of_player,
};
use crate::ui::{SpawnerUiState, draw_spawner_tab_inner};
use fots_modloader_sdk::prelude::{
    HookHandle, MainThread, Plugin, PluginContext, PluginMeta, Ui, info, warn,
};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;

const FLAG_AUTOTEST_SPAWNER_READY: &str = "autotest_spawner_ready";

/// Stateful Item Spawner plugin managed safely by `fots_modloader_sdk::export_plugin!`.
#[derive(Default)]
pub struct SpawnerPlugin {
    entries: Vec<CatalogEntry>,
    live_templates: HashMap<String, LiveItemTemplate>,
    catalog_loaded_or_indexed: bool,
    refresh_requested: bool,
    scene_refresh_pending: bool,
    auto_index_attempted: bool,
    pending_spawns: VecDeque<String>,
    icons: IconCache,
    ui: SpawnerUiState,
    instantiate_prefab_hook: Option<HookHandle>,
}

impl SpawnerPlugin {
    fn clear_live_state(&mut self) {
        self.icons.clear();
        self.live_templates.clear();
        self.scene_refresh_pending = true;
    }

    fn catalog_path(ctx: &PluginContext) -> Result<PathBuf, String> {
        if !ctx.mods_dir().as_os_str().is_empty() {
            return ctx
                .mod_data_dir("spawner")
                .map(|dir| dir.join(CATALOG_FILENAME))
                .map_err(|e| e.to_string());
        }
        CatalogCache::default_path()
    }
}

impl Plugin for SpawnerPlugin {
    const META: PluginMeta = PluginMeta::new("spawner", "0.1.0")
        .load_order(20)
        .with_ui_tab("Spawner");

    fn init(ctx: &PluginContext) -> Result<Self, Box<dyn std::error::Error>> {
        let mut plugin = Self::default();

        let ga_base = ctx.game_assembly_base();
        if ga_base != 0 {
            match install_instantiate_prefab_hook(&ctx.hooks()) {
                Ok(handle) => {
                    plugin.instantiate_prefab_hook = Some(handle);
                    info!(
                        "hooked GameManager::InstantiatePrefab (0x83E070) for non-repo save/load persistence"
                    );
                }
                Err(err) => {
                    warn!("failed to install InstantiatePrefab save/load fallback hook: {err}");
                }
            }
        } else {
            warn!("GameAssembly.dll base is 0 during init; deferring IL2CPP access");
        }

        if let Ok(path) = Self::catalog_path(ctx)
            && path.exists()
        {
            match CatalogCache::load_from_path(&path) {
                Ok(cache) if !cache.entries.is_empty() => {
                    let count = cache.entries.len();
                    plugin.entries = cache.entries;
                    plugin.catalog_loaded_or_indexed = true;
                    plugin.scene_refresh_pending = true;
                    info!("loaded {count} cached items from {}", path.display());
                }
                Ok(_) => {}
                Err(err) => {
                    warn!("ignoring stale catalog cache ({err}); will re-index on world entry");
                }
            }
        }

        info!("spawner plugin initialized (ga=0x{ga_base:X})");
        Ok(plugin)
    }

    fn on_active_scene_changed(&mut self, _prev: i32, _next: i32, _game: &MainThread) {
        self.clear_live_state();
    }

    fn on_scene_loaded(&mut self, _scene_handle: i32, _mode: i32, _game: &MainThread) {
        self.scene_refresh_pending = true;
    }

    fn on_scene_unloaded(&mut self, _scene_handle: i32, _game: &MainThread) {
        self.clear_live_state();
    }

    fn on_update(&mut self, game: &MainThread, _dt_secs: f32, ctx: &PluginContext) {
        let Some(gm) = game.game_manager() else {
            return;
        };
        if !gm.is_playing() || gm.is_loading_scenes() {
            return;
        }

        let need_initial = !self.catalog_loaded_or_indexed && !self.auto_index_attempted;
        let full_scan = self.refresh_requested || need_initial;
        let merge_scan = !full_scan && self.scene_refresh_pending;
        if full_scan {
            self.refresh_requested = false;
            self.scene_refresh_pending = false;
            self.auto_index_attempted = true;
        } else if merge_scan {
            self.scene_refresh_pending = false;
        }

        if full_scan || merge_scan {
            match scan_full_item_catalog(game) {
                Ok(scan) => {
                    let live_count = scan.entries.len();
                    self.live_templates = scan.live_templates;
                    let should_save = if full_scan {
                        self.entries = scan.entries;
                        self.catalog_loaded_or_indexed = true;
                        self.icons.clear();
                        true
                    } else {
                        let prev_len = self.entries.len();
                        let merged =
                            merge_catalog_entries(core::mem::take(&mut self.entries), scan.entries);
                        let grew = merged.len() > prev_len;
                        self.entries = merged;
                        self.catalog_loaded_or_indexed = true;
                        grew
                    };
                    let entry_count = self.entries.len();
                    if should_save {
                        let save_msg = match Self::catalog_path(ctx) {
                            Ok(path) => {
                                match CatalogCache::new(self.entries.clone()).save_to_path(&path) {
                                    Ok(()) => format!(
                                        "Indexed {entry_count} items ({live_count} live, saved to catalog.json)"
                                    ),
                                    Err(err) => {
                                        warn!("catalog save failed: {err}");
                                        format!("Indexed {entry_count} items (save failed)")
                                    }
                                }
                            }
                            Err(err) => {
                                warn!("catalog path failed: {err}");
                                format!("Indexed {entry_count} items")
                            }
                        };
                        info!("{save_msg}");
                        if full_scan {
                            self.ui.set_status(save_msg, false);
                        }
                    }
                    if entry_count > 0 {
                        ctx.set_shared_flag(FLAG_AUTOTEST_SPAWNER_READY, 1);
                    }
                }
                Err(err) => {
                    warn!("catalog scan failed: {err}");
                    if full_scan {
                        self.ui.set_status(format!("Scan failed: {err}"), true);
                    }
                }
            }
        }

        while let Some(id) = self.pending_spawns.pop_front() {
            let key = id.to_ascii_lowercase();
            let tmpl = self.live_templates.get(&key);
            let category = self
                .entries
                .iter()
                .find(|e| e.id.eq_ignore_ascii_case(&id))
                .map(|e| e.category);
            match spawn_item_in_front_of_player(game, &id, tmpl, category) {
                Ok(msg) => {
                    info!("{msg}");
                    self.ui.set_status(msg, false);
                }
                Err(err) => {
                    warn!("spawn '{id}' failed: {err}");
                    self.ui.set_status(err, true);
                }
            }
        }

        if !full_scan && !merge_scan {
            let pending_icons = self.icons.take_pending_batch(MAX_RESOLVES_PER_FRAME);
            if !pending_icons.is_empty() {
                let mut resolved = Vec::with_capacity(pending_icons.len());
                for id in pending_icons {
                    let tmpl = self.live_templates.get(&id.to_ascii_lowercase());
                    let icon = resolve_item_icon_live(game, &id, tmpl);
                    resolved.push((id, icon));
                }
                self.icons.apply_resolved_batch(resolved);
            }
        }
    }

    fn on_ui(&mut self, ui: &mut Ui<'_>, _ctx: &PluginContext) {
        let entries = &self.entries;
        let indexed = self.catalog_loaded_or_indexed;
        let icons = &mut self.icons;
        let actions = draw_spawner_tab_inner(ui, &mut self.ui, entries, indexed, |id| {
            icons.request_or_get(id)
        });
        if actions.request_refresh {
            self.refresh_requested = true;
            self.icons.clear();
            self.ui
                .set_status("Refreshing item catalog...".to_string(), false);
        }
        for id in actions.spawn_ids {
            self.pending_spawns.push_back(id);
        }
    }

    fn shutdown(&mut self, _ctx: &PluginContext) {
        self.instantiate_prefab_hook.take();
        clear_instantiate_prefab_trampoline();
        self.clear_live_state();
    }
}
