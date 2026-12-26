//! `fots-abi` plugin lifecycle integration (`Mods\spawner.dll`, `load_order = 20`, tab `"Spawner"`).

use crate::catalog::{CatalogCache, CatalogEntry, merge_catalog_entries, scan_full_item_catalog};
use crate::icons::{IconCache, MAX_RESOLVES_PER_FRAME, resolve_item_icon_live};
use crate::rvas::LiveItemTemplate;
use crate::spawn::{
    install_instantiate_prefab_hook, remove_instantiate_prefab_hook, spawn_item_in_front_of_player,
};
use crate::ui::{SpawnerUiState, draw_spawner_tab_inner};
use core::ffi::{c_char, c_void};
use core::mem::size_of;
use fots_modloader_abi::{
    FOTS_ABI_VERSION, HostApi, PLUGIN_FLAG_RUNTIME_INIT, PluginCallbacks, PluginInfo, UiApi,
};
use fots_modloader_il2cpp::Il2CppApi;
use fots_modloader_sdk::host_log::HostLog;
use fots_modloader_sdk::safety::guard_ffi;
use fots_modloader_sdk::unity::read_world_ready_flags;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::{Mutex, OnceLock};

const PLUGIN_NAME_C: &[u8] = b"spawner\0";
const PLUGIN_VERSION_C: &[u8] = b"0.1.0\0";
const TAB_TITLE_C: &[u8] = b"Spawner\0";
const FLAG_AUTOTEST_SPAWNER_READY_C: &[u8] = b"autotest_spawner_ready\0";

static HOST_LOG: HostLog = HostLog::new("spawner");

static PLUGIN_INFO: PluginInfo = PluginInfo {
    abi_version: FOTS_ABI_VERSION,
    flags: PLUGIN_FLAG_RUNTIME_INIT,
    load_order: 20,
    name: PLUGIN_NAME_C.as_ptr() as *const c_char,
    version: PLUGIN_VERSION_C.as_ptr() as *const c_char,
};

static HOST_API: AtomicPtr<HostApi> = AtomicPtr::new(core::ptr::null_mut());
static PLUGIN_INITIALIZED: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
struct SpawnerRuntime {
    entries: Vec<CatalogEntry>,
    live_templates: HashMap<String, LiveItemTemplate>,
    live_generation: u64,
    catalog_loaded_or_indexed: bool,
    refresh_requested: bool,
    scene_refresh_pending: bool,
    auto_index_attempted: bool,
    pending_spawns: VecDeque<String>,
    icons: IconCache,
    ui: SpawnerUiState,
}

static RUNTIME: OnceLock<Mutex<SpawnerRuntime>> = OnceLock::new();

fn runtime() -> &'static Mutex<SpawnerRuntime> {
    RUNTIME.get_or_init(|| Mutex::new(SpawnerRuntime::default()))
}

fn set_host_shared_flag(key_c: &[u8], value: u8) {
    let host_ptr = HOST_API.load(Ordering::Acquire);
    if host_ptr.is_null() {
        return;
    }
    unsafe {
        ((*host_ptr).set_shared_flag)(key_c.as_ptr() as *const c_char, value);
    }
}

/// Return static `fots-abi` metadata for `fots-loader`.
#[unsafe(no_mangle)]
pub extern "C" fn fots_plugin_info() -> *const PluginInfo {
    &PLUGIN_INFO as *const PluginInfo
}

/// Runtime initialization invoked by `fots-loader` once `GameAssembly.dll` is verified.
///
/// # Safety
/// `host` must point to a valid `fots-loader` [`HostApi`] table that outlives the plugin.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fots_plugin_init(host: *const HostApi) -> i32 {
    unsafe {
        guard_ffi("spawner_plugin_init", -1, || {
            if host.is_null() {
                return -1;
            }
            let host_ref = &*host;
            if host_ref.abi_version != FOTS_ABI_VERSION
                || (host_ref.struct_size as usize) < size_of::<HostApi>()
            {
                return -1;
            }
            if PLUGIN_INITIALIZED
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                return 0;
            }

            HOST_API.store(host as *mut HostApi, Ordering::Release);
            HOST_LOG.attach(host_ref.log);

            let ga_base = (host_ref.game_assembly_base)();
            if ga_base != 0 {
                if let Err(err) = Il2CppApi::init_global(ga_base as *mut c_void) {
                    HOST_LOG.error(format!(
                        "Il2CppApi::init_global(0x{ga_base:X}) failed: {err}"
                    ));
                    HOST_LOG.detach();
                    HOST_API.store(core::ptr::null_mut(), Ordering::Release);
                    PLUGIN_INITIALIZED.store(false, Ordering::Release);
                    return -2;
                }
                match install_instantiate_prefab_hook(host_ref.hooks) {
                    Ok(handle) => {
                        HOST_LOG.info(format!(
                        "hooked GameManager::InstantiatePrefab (0x83E070, handle={handle}) for non-repo save/load persistence"
                    ));
                    }
                    Err(err) => {
                        HOST_LOG.warn(format!(
                            "failed to install InstantiatePrefab save/load fallback hook: {err}"
                        ));
                    }
                }
            } else {
                HOST_LOG.warn(
                    "GameAssembly.dll base is 0 during fots_plugin_init; deferring IL2CPP access",
                );
            }

            // Load persisted disk catalog if already indexed on a previous session.
            if let Ok(path) = CatalogCache::default_path()
                && path.exists()
            {
                match CatalogCache::load_from_path(&path) {
                    Ok(cache) if !cache.entries.is_empty() => {
                        let count = cache.entries.len();
                        let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
                        rt.entries = cache.entries;
                        rt.catalog_loaded_or_indexed = true;
                        rt.scene_refresh_pending = true;
                        HOST_LOG.info(format!(
                            "loaded {count} cached items from {}",
                            path.display()
                        ));
                    }
                    Ok(_) => {}
                    Err(err) => {
                        HOST_LOG.warn(format!(
                            "ignoring stale catalog cache ({err}); will re-index on world entry"
                        ));
                    }
                }
            }

            let callbacks = PluginCallbacks {
                user_data: core::ptr::null_mut(),
                on_active_scene_changed: Some(cb_on_active_scene_changed),
                on_scene_loaded: Some(cb_on_scene_loaded),
                on_scene_unloaded: Some(cb_on_scene_unloaded),
                on_update: Some(cb_on_update),
                on_application_quit: Some(cb_on_application_quit),
                on_il2cpp_shutdown: Some(cb_on_il2cpp_shutdown),
                ..PluginCallbacks::default()
            };
            let cb_id = (host_ref.register_callbacks)(&callbacks as *const PluginCallbacks);
            let tab_id = (host_ref.register_ui_tab)(
                TAB_TITLE_C.as_ptr() as *const c_char,
                tab_draw_spawner,
                core::ptr::null_mut(),
            );

            HOST_LOG.info(format!(
                "spawner plugin initialized (ga=0x{ga_base:X}, cb_id={cb_id}, tab_id={tab_id})"
            ));
            0
        })
    }
}

/// Clean plugin shutdown invoked by `fots-loader` (idempotent).
///
/// # Safety
/// Safe to invoke during process teardown or plugin unload.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fots_plugin_shutdown() {
    unsafe {
        guard_ffi("spawner_plugin_shutdown", (), || {
            let host_ptr = HOST_API.load(Ordering::Acquire);
            if !host_ptr.is_null() {
                remove_instantiate_prefab_hook((*host_ptr).hooks);
            }
            clear_runtime_live_state();
            HOST_LOG.detach();
            HOST_API.store(core::ptr::null_mut(), Ordering::Release);
            PLUGIN_INITIALIZED.store(false, Ordering::Release);
        });
    }
}

fn clear_runtime_live_state() {
    if let Ok(mut rt) = runtime().lock() {
        rt.live_generation = rt.live_generation.wrapping_add(1);
        rt.icons.clear();
        rt.live_templates.clear();
        rt.scene_refresh_pending = true;
    }
}

unsafe extern "C" fn cb_on_active_scene_changed(
    _prev_scene: i32,
    _next_scene: i32,
    _user_data: *mut c_void,
) {
    guard_ffi("spawner_active_scene_changed", (), clear_runtime_live_state);
}

unsafe extern "C" fn cb_on_scene_loaded(_scene_handle: i32, _mode: i32, _user_data: *mut c_void) {
    guard_ffi("spawner_scene_loaded", (), || {
        if let Ok(mut rt) = runtime().lock() {
            rt.scene_refresh_pending = true;
        }
    });
}

unsafe extern "C" fn cb_on_scene_unloaded(_scene_handle: i32, _user_data: *mut c_void) {
    guard_ffi("spawner_scene_unloaded", (), clear_runtime_live_state);
}

unsafe extern "C" fn cb_on_application_quit(_user_data: *mut c_void) {
    guard_ffi("spawner_app_quit", (), clear_runtime_live_state);
}

unsafe extern "C" fn cb_on_il2cpp_shutdown(_user_data: *mut c_void) {
    guard_ffi("spawner_il2cpp_shutdown", (), clear_runtime_live_state);
}

unsafe extern "C" fn cb_on_update(
    _game_manager: *mut c_void,
    _dt_secs: f32,
    _user_data: *mut c_void,
) {
    unsafe {
        guard_ffi("spawner_on_update", (), || {
            let Some((is_playing, loading_scenes)) = read_world_ready_flags() else {
                return;
            };
            if !is_playing || loading_scenes {
                return;
            }

            // Determine pending work without holding the mutex across any Unity/IL2CPP calls.
            let (full_scan, merge_scan, spawn_batch, icon_batch, live_gen) = {
                let Ok(mut rt) = runtime().try_lock() else {
                    return;
                };
                let need_initial = !rt.catalog_loaded_or_indexed && !rt.auto_index_attempted;
                let full = rt.refresh_requested || need_initial;
                let merge = !full && rt.scene_refresh_pending;
                if full {
                    rt.refresh_requested = false;
                    rt.scene_refresh_pending = false;
                    rt.auto_index_attempted = true;
                } else if merge {
                    rt.scene_refresh_pending = false;
                }

                let mut spawns = Vec::new();
                while let Some(id) = rt.pending_spawns.pop_front() {
                    let tmpl = rt.live_templates.get(&id.to_ascii_lowercase()).cloned();
                    spawns.push((id, tmpl));
                }

                let pending_icons = if full || merge || Il2CppApi::get().is_none() {
                    Vec::new()
                } else {
                    rt.icons
                        .take_pending_batch(MAX_RESOLVES_PER_FRAME)
                        .into_iter()
                        .map(|id| {
                            let tmpl = rt.live_templates.get(&id.to_ascii_lowercase()).cloned();
                            (id, tmpl)
                        })
                        .collect()
                };

                (full, merge, spawns, pending_icons, rt.live_generation)
            };

            if full_scan || merge_scan {
                match scan_full_item_catalog() {
                    Ok(scan) => {
                        let live_count = scan.entries.len();
                        let (final_entries, should_save) = {
                            let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
                            rt.live_templates = scan.live_templates;
                            if full_scan {
                                rt.entries = scan.entries;
                                rt.catalog_loaded_or_indexed = true;
                                rt.icons.clear();
                                (rt.entries.clone(), true)
                            } else {
                                let prev_len = rt.entries.len();
                                let merged = merge_catalog_entries(
                                    core::mem::take(&mut rt.entries),
                                    scan.entries,
                                );
                                let grew = merged.len() > prev_len;
                                rt.entries = merged;
                                rt.catalog_loaded_or_indexed = true;
                                (rt.entries.clone(), grew)
                            }
                        };
                        let entry_count = final_entries.len();
                        if should_save {
                            let save_msg = match CatalogCache::default_path() {
                                Ok(path) => {
                                    match CatalogCache::new(final_entries).save_to_path(&path) {
                                        Ok(()) => format!(
                                            "Indexed {entry_count} items ({live_count} live, saved to catalog.json)"
                                        ),
                                        Err(err) => {
                                            HOST_LOG.warn(format!("catalog save failed: {err}"));
                                            format!("Indexed {entry_count} items (save failed)")
                                        }
                                    }
                                }
                                Err(err) => {
                                    HOST_LOG.warn(format!("catalog path failed: {err}"));
                                    format!("Indexed {entry_count} items")
                                }
                            };
                            HOST_LOG.info(&save_msg);
                            if full_scan {
                                let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
                                rt.ui.set_status(save_msg, false);
                            }
                        }
                        if entry_count > 0 {
                            set_host_shared_flag(FLAG_AUTOTEST_SPAWNER_READY_C, 1);
                        }
                    }
                    Err(err) => {
                        HOST_LOG.warn(format!("catalog scan failed: {err}"));
                        if full_scan {
                            let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
                            rt.ui.set_status(format!("Scan failed: {err}"), true);
                        }
                    }
                }
            }

            for (id, tmpl) in spawn_batch {
                let (effective_tmpl, category) = runtime()
                    .lock()
                    .ok()
                    .map(|rt| {
                        let key = id.to_ascii_lowercase();
                        let t = tmpl.or_else(|| rt.live_templates.get(&key).cloned());
                        let cat = rt
                            .entries
                            .iter()
                            .find(|e| e.id.eq_ignore_ascii_case(&id))
                            .map(|e| e.category);
                        (t, cat)
                    })
                    .unwrap_or((None, None));
                match spawn_item_in_front_of_player(&id, effective_tmpl.as_ref(), category) {
                    Ok(msg) => {
                        HOST_LOG.info(&msg);
                        let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
                        rt.ui.set_status(msg, false);
                    }
                    Err(err) => {
                        HOST_LOG.warn(format!("spawn '{id}' failed: {err}"));
                        let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
                        rt.ui.set_status(err, true);
                    }
                }
            }

            // Lazy icon resolution on main thread WITHOUT holding RUNTIME mutex across GetNativeTexturePtr.
            if !icon_batch.is_empty() {
                let mut resolved = Vec::with_capacity(icon_batch.len());
                for (id, tmpl) in icon_batch {
                    let icon = resolve_item_icon_live(&id, tmpl.as_ref());
                    resolved.push((id, icon));
                }
                if let Ok(mut rt) = runtime().lock()
                    && rt.live_generation == live_gen
                {
                    rt.icons.apply_resolved_batch(resolved);
                }
            }
        });
    }
}

unsafe extern "C" fn tab_draw_spawner(ui: *mut c_void, api: *const UiApi, _user_data: *mut c_void) {
    unsafe {
        guard_ffi("spawner_tab_draw", (), || {
            if api.is_null() {
                return;
            }
            let Ok(mut rt) = runtime().try_lock() else {
                return;
            };
            let rt_ref = &mut *rt;
            let entries = &rt_ref.entries;
            let indexed = rt_ref.catalog_loaded_or_indexed;
            let icons = &mut rt_ref.icons;
            let actions =
                draw_spawner_tab_inner(ui, &*api, &mut rt_ref.ui, entries, indexed, |id| {
                    icons.request_or_get(id)
                });
            if actions.request_refresh {
                rt_ref.refresh_requested = true;
                rt_ref.icons.clear();
                rt_ref
                    .ui
                    .set_status("Refreshing item catalog...".to_string(), false);
            }
            for id in actions.spawn_ids {
                rt_ref.pending_spawns.push_back(id);
            }
        });
    }
}
