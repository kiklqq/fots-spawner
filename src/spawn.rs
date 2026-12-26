//! Main-thread multi-tier item spawning:
//! 1. `Repository.prefabs` items -> `Proto.GameManager::InstantiateItem(string)` (`0x83DF20`)
//! 2. Non-repository pure prefab assets (`scene.handle == 0`) -> `Proto.GameManager::InstantiateItem(GameObject)` (`0x83DF70`)
//! 3. Non-repository scene-placed items (`scene.handle != 0`) -> `Proto.Item::Copy(false)` (`0x7E0FD0`)
//!
//! Spawns the requested item cleanly in front of `localChar`, keeping `isPersistent = true` and
//! ensuring the cloned `GameObject` is active even if the source item was stored in a container.

use crate::rvas::{
    discover_live_item_templates, find_repository_prefab, normalize_prefab_id,
    read_object_collection, read_string_field, LiveItemTemplate, TemplateSource,
    METHOD_GAME_MANAGER_INSTANTIATE_ITEM, METHOD_GAME_MANAGER_INSTANTIATE_ITEM_GO,
    METHOD_ITEM_COPY, METHOD_ITEM_DROP_AT, METHOD_RIGIDBODY_SET_ANGULAR_VELOCITY,
    METHOD_RIGIDBODY_SET_COLLISION_DETECTION_MODE, METHOD_RIGIDBODY_SET_IS_KINEMATIC,
    METHOD_RIGIDBODY_SET_USE_GRAVITY, METHOD_RIGIDBODY_SET_VELOCITY,
    RVA_GAME_MANAGER_INSTANTIATE_PREFAB,
};
use core::cell::Cell;
use core::ffi::c_void;
use fots_modloader_abi::HookApi;
use fots_modloader_il2cpp::{
    Il2CppApi, Il2CppObject, Il2CppString as RawIl2CppString, MethodInfo, Quaternion, Vector3,
};
use fots_modloader_sdk::generated::{offsets, types};
use fots_modloader_sdk::il2cpp::{read_field, write_ref_field, write_value_field, Il2CppString};
use fots_modloader_sdk::safety::guard_ffi;
use fots_modloader_sdk::unity::{
    is_item_character, is_unity_object_alive, read_local_character, read_world_ready_flags,
    Component, GameManager, GameObject, Transform,
};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// Forward distance (meters) in front of `localChar` where spawned items are placed.
pub const SPAWN_FORWARD_DISTANCE: f32 = 0.9;
/// Vertical lift (meters) above `localChar` root so spawned items hover cleanly at waist/chest height.
pub const SPAWN_VERTICAL_OFFSET: f32 = 1.0;
/// Extra vertical lift passed as `distance_up` to `Proto.Item::DropAt`.
pub const SPAWN_DROP_DIST_UP: f32 = 0.0;
/// `UnityEngine.CollisionDetectionMode.Continuous = 1` to prevent thin items tunneling through floors.
pub const RIGIDBODY_COLLISION_CONTINUOUS: i32 = 1;
/// Offset of `GuidComponent.guid` (`private Guid guid`, verified `dump.cs`).
const OFFSET_GUID_COMPONENT_GUID: usize = 0x18;
/// Offset of `GuidComponent.serializedGuid` (`[SerializeField] private byte[]`, verified `dump.cs`).
const OFFSET_GUID_COMPONENT_SERIALIZED_GUID: usize = 0x28;

/// Returns `true` when `Persistent.prefabName` is missing, blank, or polluted with a Unity
/// `"(Clone)"` suffix and should be stamped with the canonical spawner ID.
pub fn needs_canonical_prefab_stamp(existing: Option<&str>) -> bool {
    let Some(raw) = existing.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    raw.to_ascii_lowercase().contains("(clone)")
}

/// Normalize an item/prefab identifier into a compact lowercase alphanumeric key so
/// `"body_harness"` and `"BodyHarness(Clone)"` match cleanly during save/load fallback lookup.
pub fn canonical_item_lookup_key(raw: &str) -> String {
    normalize_prefab_id(raw)
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Select the highest-priority live template matching `prefab_id` (exact case-insensitive ID
/// first, then normalized alphanumeric key fallback, preferring `PrefabAsset` > `LooseSceneInstance`
/// > `OwnedSceneInstance`).
pub fn select_best_fallback_template<'a>(
    templates: &'a [LiveItemTemplate],
    prefab_id: &str,
) -> Option<&'a LiveItemTemplate> {
    let clean = normalize_prefab_id(prefab_id);
    if clean.is_empty() {
        return None;
    }
    let exact_needle = clean.to_ascii_lowercase();
    let canon_needle = canonical_item_lookup_key(&clean);

    let mut best: Option<(u8, u8, &'a LiveItemTemplate)> = None;
    for tmpl in templates {
        if tmpl.source == TemplateSource::Repository {
            continue;
        }
        let match_tier = if tmpl.id.eq_ignore_ascii_case(&exact_needle) {
            0u8
        } else if !canon_needle.is_empty() && canonical_item_lookup_key(&tmpl.id) == canon_needle {
            1u8
        } else {
            continue;
        };
        let rank = tmpl.source.priority_rank();
        let candidate = (match_tier, rank, tmpl);
        if best.is_none_or(|b| (candidate.0, candidate.1) < (b.0, b.1)) {
            best = Some(candidate);
        }
    }
    best.map(|(_, _, t)| t)
}

type FnGmInstantiatePrefab = unsafe extern "C-unwind" fn(
    this: *mut Il2CppObject,
    prefab_name: *mut RawIl2CppString,
    method: *const MethodInfo,
) -> *mut Il2CppObject;

static ORIG_GM_INSTANTIATE_PREFAB: AtomicUsize = AtomicUsize::new(0);
static HOOK_HANDLE_INSTANTIATE_PREFAB: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static IN_INSTANTIATE_PREFAB_FALLBACK: Cell<bool> = const { Cell::new(false) };
}

struct FallbackReentrancyGuard;

impl FallbackReentrancyGuard {
    fn try_enter() -> Option<Self> {
        IN_INSTANTIATE_PREFAB_FALLBACK.with(|flag| {
            if flag.get() {
                None
            } else {
                flag.set(true);
                Some(Self)
            }
        })
    }
}

impl Drop for FallbackReentrancyGuard {
    fn drop(&mut self) {
        IN_INSTANTIATE_PREFAB_FALLBACK.with(|flag| flag.set(false));
    }
}

unsafe fn normalize_non_repo_spawned_item(spawned: *mut Il2CppObject, clean_id: &str) {
    write_value_field::<u8>(
        spawned,
        offsets::proto::persistent::instance::IS_PERSISTENT,
        1,
    );
    write_value_field::<u8>(
        spawned,
        offsets::proto::persistent::instance::IS_INSTANTIATED,
        1,
    );
    write_value_field::<u8>(spawned, offsets::proto::actor::instance::USE, 1);
    write_value_field::<u8>(spawned, offsets::proto::actor::instance::MANUAL_ID, 0);
    let _ = write_ref_field(
        spawned,
        offsets::proto::item::instance::CONTAINED_IN,
        core::ptr::null_mut(),
    );
    write_value_field::<u8>(spawned, offsets::proto::item::instance::CACHED_IS_OWNED, 0);
    let _ = write_ref_field(
        spawned,
        offsets::proto::item::instance::ATTACHMENT,
        core::ptr::null_mut(),
    );
    let existing_prefab =
        read_string_field(spawned, offsets::proto::persistent::instance::PREFAB_NAME);
    if needs_canonical_prefab_stamp(existing_prefab.as_deref()) {
        if let Ok(managed_prefab) = Il2CppString::new(clean_id) {
            let _ = write_ref_field(
                spawned,
                offsets::proto::persistent::instance::PREFAB_NAME,
                managed_prefab.as_ptr() as *mut Il2CppObject,
            );
        }
    }
    if let Some(spawned_go) = Component::game_object(spawned) {
        let _ = GameObject::set_active(spawned_go, true);
    }
}

/// Clone a non-Repository `Proto.Item` template cleanly (returning its `GameObject*`) without
/// freezing rigidbodies or moving it in front of `localChar`, so `Session::RestoreScene` can
/// move it to the saved scene, stamp its exact saved GUID, and execute `LoadFrom`.
unsafe fn clone_non_repo_prefab_game_object(
    gm_ptr: *mut Il2CppObject,
    clean_id: &str,
) -> Option<*mut Il2CppObject> {
    if !is_unity_object_alive(gm_ptr) || Il2CppApi::get().is_none() {
        return None;
    }
    let templates = discover_live_item_templates();
    let resolved_tmpl = select_best_fallback_template(&templates, clean_id)?;
    let item_ptr = resolved_tmpl.item_ptr as *mut Il2CppObject;
    let go_ptr = resolved_tmpl.go_ptr as *mut Il2CppObject;
    if !is_unity_object_alive(item_ptr) || !is_unity_object_alive(go_ptr) {
        return None;
    }
    if is_item_character(item_ptr) {
        return None;
    }

    let cloned_item = {
        let _clone_guard = SpawnerCloneGuard::enter(item_ptr, clean_id);
        if GameObject::scene_handle(go_ptr) == 0 {
            METHOD_GAME_MANAGER_INSTANTIATE_ITEM_GO
                .call1(gm_ptr, go_ptr)
                .ok()?
        } else {
            let mut keep_parent: u8 = 0;
            METHOD_ITEM_COPY.call1(item_ptr, &mut keep_parent).ok()?
        }
    };
    if !is_unity_object_alive(cloned_item) || cloned_item == item_ptr {
        return None;
    }

    normalize_non_repo_spawned_item(cloned_item, clean_id);
    Component::game_object(cloned_item).filter(|&go| is_unity_object_alive(go))
}

/// MinHook detour for `Proto.GameManager::InstantiatePrefab(string)` (`0x83E070`, non-ICF).
///
/// Preserves the fast path for all `Repository.prefabs` entries; on a `null` miss (all 310
/// non-Repository `PrefabAsset`/`SceneInstance` items during `Session::RestoreScene` / `LoadGame`
/// or `host_sync.sav` snapshot loads), falls back to cloning the live template cleanly.
unsafe extern "C-unwind" fn detour_gm_instantiate_prefab(
    this: *mut Il2CppObject,
    prefab_name: *mut RawIl2CppString,
    method: *const MethodInfo,
) -> *mut Il2CppObject {
    let orig_addr = ORIG_GM_INSTANTIATE_PREFAB.load(Ordering::Acquire);
    if orig_addr == 0 {
        return core::ptr::null_mut();
    }
    let orig: FnGmInstantiatePrefab = core::mem::transmute(orig_addr);
    let orig_result = orig(this, prefab_name, method);
    if is_unity_object_alive(orig_result) {
        return orig_result;
    }

    let Some(_reentrancy_guard) = FallbackReentrancyGuard::try_enter() else {
        return orig_result;
    };

    guard_ffi("spawner_instantiate_prefab_fallback", orig_result, || {
        let Some(raw_name) = Il2CppString::from_raw(prefab_name).map(|s| s.to_rust_string()) else {
            return orig_result;
        };
        let clean_id = normalize_prefab_id(&raw_name);
        if clean_id.is_empty() {
            return orig_result;
        }
        clone_non_repo_prefab_game_object(this, &clean_id).unwrap_or(orig_result)
    })
}

/// Install the `Proto.GameManager::InstantiatePrefab(string)` (`0x83E070`) save/load fallback hook
/// via `fots-loader`'s shared [`HookApi`].
///
/// # Safety
/// Must be called once during `fots_plugin_init` with a valid host `HookApi`.
pub unsafe fn install_instantiate_prefab_hook(hooks: HookApi) -> Result<u64, String> {
    if HOOK_HANDLE_INSTANTIATE_PREFAB.load(Ordering::Acquire) != 0 {
        return Ok(HOOK_HANDLE_INSTANTIATE_PREFAB.load(Ordering::Acquire));
    }
    let mut orig: *mut c_void = core::ptr::null_mut();
    let handle = (hooks.create_rva)(
        RVA_GAME_MANAGER_INSTANTIATE_PREFAB,
        0,
        detour_gm_instantiate_prefab as *mut c_void,
        &mut orig,
    );
    if handle == 0 || orig.is_null() {
        return Err("HostApi::hooks.create_rva(GameManager::InstantiatePrefab) failed".to_string());
    }
    ORIG_GM_INSTANTIATE_PREFAB.store(orig as usize, Ordering::Release);
    if (hooks.enable)(handle) == 0 {
        let _ = (hooks.remove)(handle);
        ORIG_GM_INSTANTIATE_PREFAB.store(0, Ordering::Release);
        return Err("HostApi::hooks.enable(GameManager::InstantiatePrefab) failed".to_string());
    }
    HOOK_HANDLE_INSTANTIATE_PREFAB.store(handle, Ordering::Release);
    Ok(handle)
}

/// Remove the `Proto.GameManager::InstantiatePrefab(string)` fallback hook on plugin shutdown.
///
/// # Safety
/// Must be called during plugin shutdown while `hooks` is still valid.
pub unsafe fn remove_instantiate_prefab_hook(hooks: HookApi) {
    let handle = HOOK_HANDLE_INSTANTIATE_PREFAB.swap(0, Ordering::AcqRel);
    if handle != 0 {
        let _ = (hooks.remove)(handle);
    }
    ORIG_GM_INSTANTIATE_PREFAB.store(0, Ordering::Release);
}

/// RAII guard for non-Repository template cloning (`InstantiateItem(GameObject)` / `Item::Copy`).
///
/// Temporarily clears `GuidComponent.{guid, serializedGuid}` and worn/contained state on the
/// template so Unity assigns a fresh collision-free GUID and loose state, and temporarily ensures
/// `isPersistent = 1` + canonical `prefabName` so multiplayer `SpawnEntity` detours capture the
/// clean canonical prefab ID instead of `"<Object>(Clone)"` or skipping `isPersistent == 0`.
struct SpawnerCloneGuard {
    template_item: *mut Il2CppObject,
    guid_comp: *mut Il2CppObject,
    saved_guid: [u8; 16],
    saved_serialized_guid: *mut Il2CppObject,
    saved_is_persistent: u8,
    saved_prefab_name: *mut Il2CppObject,
    _temp_prefab_str: Option<Il2CppString>,
    saved_contained_in: *mut Il2CppObject,
    saved_cached_is_owned: u8,
    saved_contents: *mut Il2CppObject,
    saved_attachment: *mut Il2CppObject,
    saved_contained_attachments: *mut Il2CppObject,
}

impl SpawnerCloneGuard {
    unsafe fn enter(template_item: *mut Il2CppObject, clean_id: &str) -> Self {
        let cached_gc: *mut Il2CppObject = read_field(
            template_item,
            offsets::proto::persistent::instance::CACHED_GUID_COMPONENT,
        );
        let guid_comp = if is_unity_object_alive(cached_gc) {
            cached_gc
        } else {
            let actor_gc: *mut Il2CppObject = read_field(
                template_item,
                offsets::proto::actor::instance::GUID_COMPONENT,
            );
            if is_unity_object_alive(actor_gc) {
                actor_gc
            } else {
                core::ptr::null_mut()
            }
        };

        let (saved_guid, saved_serialized_guid) = if !guid_comp.is_null() {
            let prev_guid: [u8; 16] = read_field(guid_comp, OFFSET_GUID_COMPONENT_GUID);
            let prev_bytes: *mut Il2CppObject =
                read_field(guid_comp, OFFSET_GUID_COMPONENT_SERIALIZED_GUID);
            write_value_field(guid_comp, OFFSET_GUID_COMPONENT_GUID, [0u8; 16]);
            let _ = write_ref_field(
                guid_comp,
                OFFSET_GUID_COMPONENT_SERIALIZED_GUID,
                core::ptr::null_mut(),
            );
            (prev_guid, prev_bytes)
        } else {
            ([0u8; 16], core::ptr::null_mut())
        };

        let saved_is_persistent: u8 = read_field(
            template_item,
            offsets::proto::persistent::instance::IS_PERSISTENT,
        );
        let saved_prefab_name: *mut Il2CppObject = read_field(
            template_item,
            offsets::proto::persistent::instance::PREFAB_NAME,
        );
        let existing_prefab = read_string_field(
            template_item,
            offsets::proto::persistent::instance::PREFAB_NAME,
        );
        let temp_prefab_str =
            if needs_canonical_prefab_stamp(existing_prefab.as_deref()) && !clean_id.is_empty() {
                if let Ok(managed) = Il2CppString::new(clean_id) {
                    let _ = write_ref_field(
                        template_item,
                        offsets::proto::persistent::instance::PREFAB_NAME,
                        managed.as_ptr() as *mut Il2CppObject,
                    );
                    Some(managed)
                } else {
                    None
                }
            } else {
                None
            };
        write_value_field::<u8>(
            template_item,
            offsets::proto::persistent::instance::IS_PERSISTENT,
            1,
        );

        let saved_contained_in: *mut Il2CppObject =
            read_field(template_item, offsets::proto::item::instance::CONTAINED_IN);
        let saved_cached_is_owned: u8 = read_field(
            template_item,
            offsets::proto::item::instance::CACHED_IS_OWNED,
        );
        let saved_contents: *mut Il2CppObject =
            read_field(template_item, offsets::proto::item::instance::CONTENTS);
        let saved_attachment: *mut Il2CppObject =
            read_field(template_item, offsets::proto::item::instance::ATTACHMENT);
        let saved_contained_attachments: *mut Il2CppObject = read_field(
            template_item,
            offsets::proto::item::instance::CONTAINED_ATTACHMENTS,
        );

        let _ = write_ref_field(
            template_item,
            offsets::proto::item::instance::CONTAINED_IN,
            core::ptr::null_mut(),
        );
        write_value_field::<u8>(
            template_item,
            offsets::proto::item::instance::CACHED_IS_OWNED,
            0,
        );
        let _ = write_ref_field(
            template_item,
            offsets::proto::item::instance::CONTENTS,
            core::ptr::null_mut(),
        );
        let _ = write_ref_field(
            template_item,
            offsets::proto::item::instance::ATTACHMENT,
            core::ptr::null_mut(),
        );
        let _ = write_ref_field(
            template_item,
            offsets::proto::item::instance::CONTAINED_ATTACHMENTS,
            core::ptr::null_mut(),
        );

        Self {
            template_item,
            guid_comp,
            saved_guid,
            saved_serialized_guid,
            saved_is_persistent,
            saved_prefab_name,
            _temp_prefab_str: temp_prefab_str,
            saved_contained_in,
            saved_cached_is_owned,
            saved_contents,
            saved_attachment,
            saved_contained_attachments,
        }
    }
}

impl Drop for SpawnerCloneGuard {
    fn drop(&mut self) {
        unsafe {
            if !self.template_item.is_null() {
                write_value_field::<u8>(
                    self.template_item,
                    offsets::proto::persistent::instance::IS_PERSISTENT,
                    self.saved_is_persistent,
                );
                let _ = write_ref_field(
                    self.template_item,
                    offsets::proto::persistent::instance::PREFAB_NAME,
                    self.saved_prefab_name,
                );
                let _ = write_ref_field(
                    self.template_item,
                    offsets::proto::item::instance::CONTAINED_IN,
                    self.saved_contained_in,
                );
                write_value_field::<u8>(
                    self.template_item,
                    offsets::proto::item::instance::CACHED_IS_OWNED,
                    self.saved_cached_is_owned,
                );
                let _ = write_ref_field(
                    self.template_item,
                    offsets::proto::item::instance::CONTENTS,
                    self.saved_contents,
                );
                let _ = write_ref_field(
                    self.template_item,
                    offsets::proto::item::instance::ATTACHMENT,
                    self.saved_attachment,
                );
                let _ = write_ref_field(
                    self.template_item,
                    offsets::proto::item::instance::CONTAINED_ATTACHMENTS,
                    self.saved_contained_attachments,
                );
            }
            if is_unity_object_alive(self.guid_comp) {
                write_value_field(self.guid_comp, OFFSET_GUID_COMPONENT_GUID, self.saved_guid);
                let _ = write_ref_field(
                    self.guid_comp,
                    OFFSET_GUID_COMPONENT_SERIALIZED_GUID,
                    self.saved_serialized_guid,
                );
            }
        }
    }
}

/// Switch all alive `UnityEngine.Rigidbody` components on `spawned` to `Continuous` collision
/// detection and zero linear/angular velocities so thin items (e.g. `posturecollar`, `chaincollar`)
/// cannot tunnel through thin ship deck colliders after spawning or dropping.
unsafe fn stabilize_spawned_rigidbodies(spawned: *mut Il2CppObject) {
    if !is_unity_object_alive(spawned) {
        return;
    }
    let mut rbs: Vec<*mut Il2CppObject> = Vec::with_capacity(4);
    let mut push_unique = |cand: *mut Il2CppObject| {
        if is_unity_object_alive(cand) && !rbs.contains(&cand) {
            rbs.push(cand);
        }
    };

    let primary_rb: *mut Il2CppObject =
        read_field(spawned, offsets::proto::persistent::instance::RB);
    push_unique(primary_rb);

    let rb_list_obj: *mut Il2CppObject =
        read_field(spawned, offsets::proto::persistent::instance::RIGIDBODIES);
    if !rb_list_obj.is_null() {
        for rb in read_object_collection(rb_list_obj) {
            push_unique(rb);
        }
    }

    if let Some(go) = Component::game_object(spawned) {
        if let Some(rb) = GameObject::get_component_meta(go, types::unity_engine::RIGIDBODY) {
            push_unique(rb);
        }
        if let Some(rb) =
            GameObject::get_component_in_children_meta(go, types::unity_engine::RIGIDBODY, true)
        {
            push_unique(rb);
        }
    }

    for rb in rbs {
        let mut mode: i32 = RIGIDBODY_COLLISION_CONTINUOUS;
        let mut mode_args = fots_modloader_sdk::il2cpp_args![&mut mode];
        let _ = METHOD_RIGIDBODY_SET_COLLISION_DETECTION_MODE.invoke_instance(rb, &mut mode_args);

        let mut zero_vel = Vector3::default();
        let mut vel_args = fots_modloader_sdk::il2cpp_args![&mut zero_vel];
        let _ = METHOD_RIGIDBODY_SET_VELOCITY.invoke_instance(rb, &mut vel_args);

        let mut zero_ang = Vector3::default();
        let mut ang_args = fots_modloader_sdk::il2cpp_args![&mut zero_ang];
        let _ = METHOD_RIGIDBODY_SET_ANGULAR_VELOCITY.invoke_instance(rb, &mut ang_args);

        let mut use_gravity = false;
        let mut grav_args = fots_modloader_sdk::il2cpp_args![&mut use_gravity];
        let _ = METHOD_RIGIDBODY_SET_USE_GRAVITY.invoke_instance(rb, &mut grav_args);

        let mut is_kinematic = true;
        let mut kin_args = fots_modloader_sdk::il2cpp_args![&mut is_kinematic];
        let _ = METHOD_RIGIDBODY_SET_IS_KINEMATIC.invoke_instance(rb, &mut kin_args);
    }
}

/// Compute the world spawn position `local_pos + normalized(local_forward) * 0.9 + (0, 1.0, 0)`.
pub fn compute_spawn_position(local_pos: Vector3, local_forward: Vector3) -> Vector3 {
    let len_sq = local_forward.x * local_forward.x
        + local_forward.y * local_forward.y
        + local_forward.z * local_forward.z;
    let dir = if len_sq.is_finite() && len_sq > 1e-6 {
        let inv_len = len_sq.sqrt().recip();
        Vector3 {
            x: local_forward.x * inv_len,
            y: local_forward.y * inv_len,
            z: local_forward.z * inv_len,
        }
    } else {
        Vector3 {
            x: 0.0,
            y: 0.0,
            z: 1.0,
        }
    };

    Vector3 {
        x: local_pos.x + dir.x * SPAWN_FORWARD_DISTANCE,
        y: local_pos.y + dir.y * SPAWN_FORWARD_DISTANCE + SPAWN_VERTICAL_OFFSET,
        z: local_pos.z + dir.z * SPAWN_FORWARD_DISTANCE,
    }
}

/// Instantiate `prefab_id` on the Unity main thread using the best available spawn path
/// (`Repository` string lookup, pure prefab `InstantiateItem(GameObject)`, or scene `Item::Copy(false)`)
/// and position it cleanly in front of `localChar`.
///
/// # Safety
/// Must be called on the Unity main thread after `il2cpp_init`.
pub unsafe fn spawn_item_in_front_of_player(
    prefab_id: &str,
    live_template: Option<&LiveItemTemplate>,
) -> Result<String, String> {
    let id = prefab_id.trim();
    let clean_id = normalize_prefab_id(id);
    if clean_id.is_empty() {
        return Err("cannot spawn empty item ID".to_string());
    }
    if Il2CppApi::get().is_none() {
        return Err("IL2CPP runtime is not initialized".to_string());
    }
    let Some((is_playing, loading_scenes)) = read_world_ready_flags() else {
        return Err("GameManager is not ready yet".to_string());
    };
    if !is_playing || loading_scenes {
        return Err("enter a world before spawning items".to_string());
    }

    let gm = GameManager::instance()
        .map_err(|e| format!("GameManager::instance failed: {e}"))?
        .ok_or_else(|| "GameManager instance is null".to_string())?;
    let gm_ptr = gm.as_ptr();
    if !is_unity_object_alive(gm_ptr) {
        return Err("GameManager instance is destroyed".to_string());
    }

    let use_repo_path = live_template
        .map(|t| t.source == TemplateSource::Repository)
        .unwrap_or(false)
        || find_repository_prefab(id).is_some();

    let (spawned, is_non_repo) = if use_repo_path {
        let managed_id = Il2CppString::new(id)?;
        let obj = METHOD_GAME_MANAGER_INSTANTIATE_ITEM.call1(gm_ptr, managed_id)?;
        (obj, false)
    } else {
        let resolved_tmpl = live_template
            .filter(|t| {
                is_unity_object_alive(t.item_ptr as *mut Il2CppObject)
                    && is_unity_object_alive(t.go_ptr as *mut Il2CppObject)
            })
            .cloned()
            .or_else(|| {
                let needle = id.to_ascii_lowercase();
                discover_live_item_templates()
                    .into_iter()
                    .find(|t| t.id.to_ascii_lowercase() == needle)
            })
            .ok_or_else(|| format!("Item '{id}' is not loaded in the current scene"))?;

        let item_ptr = resolved_tmpl.item_ptr as *mut Il2CppObject;
        let go_ptr = resolved_tmpl.go_ptr as *mut Il2CppObject;
        if !is_unity_object_alive(item_ptr) || !is_unity_object_alive(go_ptr) {
            return Err(format!("Template for '{id}' was unloaded"));
        }
        if is_item_character(item_ptr) {
            return Err(format!("Refusing to clone character '{id}'"));
        }

        // Re-check scene handle at spawn time: Item::Copy calls MoveGameObjectToScene(newGo, go.scene)
        // which requires a valid scene (handle != 0), while pure prefab assets (handle == 0) use
        // GameManager::InstantiateItem(GameObject). Guard the template so Unity generates a fresh
        // GUID with zero collision and preserves `isPersistent = 1` + canonical `prefabName`.
        let obj = {
            let _clone_guard = SpawnerCloneGuard::enter(item_ptr, &clean_id);
            if GameObject::scene_handle(go_ptr) == 0 {
                METHOD_GAME_MANAGER_INSTANTIATE_ITEM_GO.call1(gm_ptr, go_ptr)?
            } else {
                let mut keep_parent: u8 = 0;
                METHOD_ITEM_COPY.call1(item_ptr, &mut keep_parent)?
            }
        };
        (obj, true)
    };

    if !is_unity_object_alive(spawned) {
        return Err(format!("Spawning '{id}' returned null"));
    }

    if is_non_repo {
        normalize_non_repo_spawned_item(spawned, &clean_id);
    }

    let mut positioned = false;
    let mut final_target_pos: Option<Vector3> = None;
    if let Some(local_char) = read_local_character() {
        if let Some(char_tf) = Component::transform(local_char) {
            if let Some(local_pos) = Transform::position(char_tf) {
                let local_fwd = Transform::forward(char_tf).unwrap_or(Vector3 {
                    x: 0.0,
                    y: 0.0,
                    z: 1.0,
                });
                let target_pos = compute_spawn_position(local_pos, local_fwd);
                final_target_pos = Some(target_pos);
                if let Some(item_tf) = Component::transform(spawned) {
                    if Transform::set_position(item_tf, target_pos).is_ok() {
                        positioned = true;
                    }
                }
                let mut drop_pos = target_pos;
                let mut drop_rot = Quaternion {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                    w: 1.0,
                };
                let mut dist_up: f32 = SPAWN_DROP_DIST_UP;
                let mut drop_args =
                    fots_modloader_sdk::il2cpp_args![&mut drop_pos, &mut drop_rot, &mut dist_up];
                if METHOD_ITEM_DROP_AT
                    .invoke_instance(spawned, &mut drop_args)
                    .is_ok()
                {
                    positioned = true;
                }
            }
        }
    }

    stabilize_spawned_rigidbodies(spawned);
    if let Some(target_pos) = final_target_pos {
        if let Some(item_tf) = Component::transform(spawned) {
            if Transform::set_position(item_tf, target_pos).is_ok() {
                positioned = true;
            }
        }
    }

    if positioned {
        Ok(format!("Spawned '{id}'"))
    } else {
        Ok(format!("Spawned '{id}' (default transform)"))
    }
}
