//! Main-thread multi-tier item spawning via `fots_modloader_sdk::game::{MainThread, unity, proto}`:
//! 1. `Repository.prefabs` items -> `GameManager::instantiate_item(string)` (`0x83DF20`)
//! 2. Non-repository pure prefab assets (`scene.handle == 0`) -> `GameManager::instantiate_item_prefab` (`0x83DF70`)
//! 3. Non-repository scene-placed items (`scene.handle != 0`) -> `Item::copy(false)` (`0x7E0FD0`)
//!
//! Places spawned items directly into player pockets/bags, inventory, or free hands (falling back
//! to `Item::drop_at` in front of `localChar` with normal physics when full or for large
//! `Containers`), and hooks `Proto.GameManager::InstantiatePrefab(string)` (`0x83E070`) via
//! `fots_modloader_sdk::hooks::HookManager` so non-Repository spawned items survive save/load and MP snapshots.

use crate::catalog::ItemCategory;
use crate::rvas::{
    LiveItemTemplate, METHOD_GAME_MANAGER_INSTANTIATE_ITEM_GO, METHOD_ITEM_COPY,
    METHOD_ITEM_FIND_ATTACHMENT_TEMPLATE, METHOD_ITEM_IS_HELD, TemplateSource,
    discover_live_item_templates, normalize_prefab_id,
};
use crate::unity_ops::discover_raw_non_repo_templates;
use core::cell::Cell;
use core::ffi::c_void;
use core::mem::size_of;
use fots_modloader_sdk::prelude::{
    Character, HookError, HookHandle, HookManager, Item, MainThread, Quaternion, Vector3,
};
use fots_modloader_sdk::raw::fots_modloader_il2cpp::{
    Il2CppApi, Il2CppArrayHeader, Il2CppObject, Il2CppString as RawIl2CppString, MethodInfo,
};
use fots_modloader_sdk::raw::generated::{offsets, rvas};
use fots_modloader_sdk::raw::il2cpp::{
    Il2CppString, read_field, read_string_field, unbox_value, write_ref_field, write_value_field,
};
use fots_modloader_sdk::raw::unity::{
    Component as RawComponent, GameObject as RawGameObject, is_item_character,
    is_unity_object_alive,
};
use fots_modloader_sdk::safety::guard_ffi;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Forward distance (meters) in front of `localChar` where world-fallback spawned items are placed.
pub const SPAWN_FORWARD_DISTANCE: f32 = 0.9;
/// Vertical lift (meters) above `localChar` root for world-fallback spawns so items clear the floor.
pub const SPAWN_VERTICAL_OFFSET: f32 = 0.85;
/// Extra vertical lift passed as `distance_up` to `Proto.Item::DropAt` on world fallback.
pub const SPAWN_DROP_DIST_UP: f32 = 0.15;
/// `UnityEngine.CollisionDetectionMode.Continuous = 1` to prevent thin items tunneling through floors.
pub const RIGIDBODY_COLLISION_CONTINUOUS: i32 = 1;
/// `Proto.Item.Location` enum values (`dump.cs` TypeDefIndex 2247).
pub const ITEM_LOCATION_MOBILE: i32 = 0;
pub const ITEM_LOCATION_WORN: i32 = 1;
pub const ITEM_LOCATION_CONTAINED: i32 = 2;
pub const ITEM_LOCATION_HELD_LEFT_HAND: i32 = 3;
pub const ITEM_LOCATION_HELD_RIGHT_HAND: i32 = 4;
pub const ITEM_LOCATION_HELD_BOTH_HANDS: i32 = 5;
/// x64 IL2CPP offset of `System.Collections.Generic.List<T>._size`.
const OFFSET_LIST_SIZE: usize = 0x18;
/// Offset of `GuidComponent.guid` (`private Guid guid`, verified `dump.cs`).
const OFFSET_GUID_COMPONENT_GUID: usize = 0x18;
/// Offset of `GuidComponent.serializedGuid` (`[SerializeField] private byte[]`, verified `dump.cs`).
const OFFSET_GUID_COMPONENT_SERIALIZED_GUID: usize = 0x28;

/// Final placement destination of a newly spawned item.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum SpawnPlacementOutcome {
    RightHand,
    LeftHand,
    WorldDrop,
    DefaultTransform,
}

/// Returns `true` when `location` is one of `Proto.Item.Location`'s held-in-hand states
/// (`HeldLeftHand = 3`, `HeldRightHand = 4`, `HeldBothHands = 5`), strictly rejecting `Worn (1)`,
/// `Contained (2)`, and `Mobile (0)`.
#[inline]
pub const fn is_held_item_location(location: i32) -> bool {
    matches!(
        location,
        ITEM_LOCATION_HELD_LEFT_HAND
            | ITEM_LOCATION_HELD_RIGHT_HAND
            | ITEM_LOCATION_HELD_BOTH_HANDS
    )
}

/// Verify that `Item::SetOwner(local_char, ["rhand" | "lhand"])` genuinely placed the item into
/// the requested hand rather than silently falling back to `defaultAttachmentTemplate` (`Worn` or
/// `Contained` on `local_char`).
#[inline]
pub const fn verify_hand_placement(
    expected_right: bool,
    hand_contains_item: bool,
    location: i32,
) -> bool {
    if !hand_contains_item {
        return false;
    }
    if location == ITEM_LOCATION_HELD_BOTH_HANDS {
        return true;
    }
    if expected_right {
        location == ITEM_LOCATION_HELD_RIGHT_HAND
    } else {
        location == ITEM_LOCATION_HELD_LEFT_HAND
    }
}

/// Returns `true` when an item of `category` should attempt placement into a free right/left hand
/// instead of dropping straight into the world (skips large `Containers` lockers).
#[inline]
pub const fn should_attempt_inventory_placement(category: Option<ItemCategory>) -> bool {
    !matches!(category, Some(ItemCategory::Containers))
}

/// Format a concise user-facing Spawner UI status message for a spawn placement outcome.
pub fn format_spawn_status(id: &str, outcome: SpawnPlacementOutcome) -> String {
    match outcome {
        SpawnPlacementOutcome::RightHand => format!("Spawned '{id}' into right hand"),
        SpawnPlacementOutcome::LeftHand => format!("Spawned '{id}' into left hand"),
        SpawnPlacementOutcome::WorldDrop => format!("Spawned '{id}' in front of you"),
        SpawnPlacementOutcome::DefaultTransform => format!("Spawned '{id}' (default transform)"),
    }
}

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

fn select_best_fallback_by<'a, T>(
    items: &'a [T],
    prefab_id: &str,
    id_of: impl Fn(&T) -> &str,
    source_of: impl Fn(&T) -> TemplateSource,
) -> Option<&'a T> {
    let clean = normalize_prefab_id(prefab_id);
    if clean.is_empty() {
        return None;
    }
    let exact_needle = clean.to_ascii_lowercase();
    let canon_needle = canonical_item_lookup_key(&clean);

    let mut best: Option<(u8, u8, &'a T)> = None;
    for item in items {
        let src = source_of(item);
        if src == TemplateSource::Repository {
            continue;
        }
        let cand_id = id_of(item);
        let match_tier = if cand_id.eq_ignore_ascii_case(&exact_needle) {
            0u8
        } else if !canon_needle.is_empty() && canonical_item_lookup_key(cand_id) == canon_needle {
            1u8
        } else {
            continue;
        };
        let rank = src.priority_rank();
        let candidate = (match_tier, rank, item);
        if best.is_none_or(|b| (candidate.0, candidate.1) < (b.0, b.1)) {
            best = Some(candidate);
        }
    }
    best.map(|(_, _, t)| t)
}

/// Select the highest-priority live template matching `prefab_id` (exact case-insensitive ID
/// first, then normalized alphanumeric key fallback, preferring `PrefabAsset` > `LooseSceneInstance`
/// > `OwnedSceneInstance`).
pub fn select_best_fallback_template<'a>(
    templates: &'a [LiveItemTemplate],
    prefab_id: &str,
) -> Option<&'a LiveItemTemplate> {
    select_best_fallback_by(templates, prefab_id, |t| &t.id, |t| t.source)
}

type FnGmInstantiatePrefab = unsafe extern "C-unwind" fn(
    this: *mut Il2CppObject,
    prefab_name: *mut RawIl2CppString,
    method: *const MethodInfo,
) -> *mut Il2CppObject;

static ORIG_GM_INSTANTIATE_PREFAB: AtomicUsize = AtomicUsize::new(0);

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
    unsafe {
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
        if needs_canonical_prefab_stamp(existing_prefab.as_deref())
            && let Ok(managed_prefab) = Il2CppString::new(clean_id)
        {
            let _ = write_ref_field(
                spawned,
                offsets::proto::persistent::instance::PREFAB_NAME,
                managed_prefab.as_ptr() as *mut Il2CppObject,
            );
        }
        if let Some(spawned_go) = RawComponent::game_object(spawned) {
            let _ = RawGameObject::set_active(spawned_go, true);
        }
    }
}

/// Clone a non-Repository `Proto.Item` template cleanly (returning its `GameObject*`) without
/// moving it in front of `localChar`, so `Session::RestoreScene` can move it to the saved scene,
/// stamp its exact saved GUID, and execute `LoadFrom`.
unsafe fn clone_non_repo_prefab_game_object(
    gm_ptr: *mut Il2CppObject,
    clean_id: &str,
) -> Option<*mut Il2CppObject> {
    unsafe {
        if !is_unity_object_alive(gm_ptr) || Il2CppApi::get().is_none() {
            return None;
        }
        let templates = discover_raw_non_repo_templates();
        let resolved = select_best_fallback_by(&templates, clean_id, |t| &t.id, |t| t.source)?;
        let item_ptr = resolved.item_ptr;
        let go_ptr = resolved.go_ptr;
        if !is_unity_object_alive(item_ptr) || !is_unity_object_alive(go_ptr) {
            return None;
        }
        if is_item_character(item_ptr) {
            return None;
        }

        let cloned_item = {
            let _clone_guard = SpawnerCloneGuard::enter(item_ptr, clean_id);
            if RawGameObject::scene_handle(go_ptr) == 0 {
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
        RawComponent::game_object(cloned_item).filter(|&go| is_unity_object_alive(go))
    }
}

/// MinHook detour for `Proto.GameManager::InstantiatePrefab(string)` (`0x83E070`, non-ICF).
///
/// Preserves the fast path for all `Repository.prefabs` entries; on a `null` miss (all non-Repo
/// `PrefabAsset`/`SceneInstance` items during `Session::RestoreScene` / `LoadGame` or
/// `host_sync.sav` snapshot loads), falls back to cloning the live template cleanly.
unsafe extern "C-unwind" fn detour_gm_instantiate_prefab(
    this: *mut Il2CppObject,
    prefab_name: *mut RawIl2CppString,
    method: *const MethodInfo,
) -> *mut Il2CppObject {
    unsafe {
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
            let Some(raw_name) = Il2CppString::from_raw(prefab_name).map(|s| s.to_rust_string())
            else {
                return orig_result;
            };
            let clean_id = normalize_prefab_id(&raw_name);
            if clean_id.is_empty() {
                return orig_result;
            }
            clone_non_repo_prefab_game_object(this, &clean_id).unwrap_or(orig_result)
        })
    }
}

/// Install and enable the `Proto.GameManager::InstantiatePrefab(string)` (`0x83E070`) save/load
/// fallback hook via `fots_modloader_sdk::hooks::HookManager`, returning an RAII [`HookHandle`].
pub fn install_instantiate_prefab_hook(hooks: &HookManager) -> Result<HookHandle, HookError> {
    let (mut handle, orig) = unsafe {
        hooks.hook_rva(
            rvas::proto::game_manager::INSTANTIATE_PREFAB,
            detour_gm_instantiate_prefab as *mut c_void,
        )?
    };
    ORIG_GM_INSTANTIATE_PREFAB.store(orig as usize, Ordering::Release);
    if let Err(err) = handle.enable() {
        ORIG_GM_INSTANTIATE_PREFAB.store(0, Ordering::Release);
        return Err(err);
    }
    Ok(handle)
}

/// Clear the stored `GameManager::InstantiatePrefab` trampoline pointer during plugin shutdown.
pub fn clear_instantiate_prefab_trampoline() {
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
    /// Non-null `List<Item>` whose `_size` was temporarily zeroed during clone (never nulling
    /// `template_item.contents (+0x430)` so `Item::Start()` never NREs on line 100).
    contents_list: *mut Il2CppObject,
    saved_contents_size: i32,
    saved_attachment: *mut Il2CppObject,
    saved_contained_attachments: *mut Il2CppObject,
}

impl SpawnerCloneGuard {
    unsafe fn enter(template_item: *mut Il2CppObject, clean_id: &str) -> Self {
        unsafe {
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
            let temp_prefab_str = if needs_canonical_prefab_stamp(existing_prefab.as_deref())
                && !clean_id.is_empty()
            {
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
            // Keep `template_item.contents (+0x430)` non-null because `Item::Start` (`0x7F3FD0`)
            // unconditionally dereferences `this.contents` without re-allocating it in `Awake`.
            // If the template currently holds child items, temporarily zero `List<Item>._size`
            // so the clone gets a valid empty list without duplicating scene children.
            let contents_list: *mut Il2CppObject =
                read_field(template_item, offsets::proto::item::instance::CONTENTS);
            let saved_contents_size: i32 = if !contents_list.is_null() {
                let sz: i32 = read_field(contents_list, OFFSET_LIST_SIZE);
                if sz > 0 {
                    write_value_field::<i32>(contents_list, OFFSET_LIST_SIZE, 0);
                }
                sz
            } else {
                0
            };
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
                contents_list,
                saved_contents_size,
                saved_attachment,
                saved_contained_attachments,
            }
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
                if !self.contents_list.is_null() && self.saved_contents_size > 0 {
                    write_value_field::<i32>(
                        self.contents_list,
                        OFFSET_LIST_SIZE,
                        self.saved_contents_size,
                    );
                }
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

unsafe fn build_single_param_array(param: &str) -> Option<*mut Il2CppObject> {
    unsafe {
        let api = Il2CppApi::get()?;
        let managed = Il2CppString::new(param).ok()?;
        let str_cls = (api.il2cpp_object_get_class)(managed.as_ptr() as *const Il2CppObject);
        if str_cls.is_null() {
            return None;
        }
        let arr = (api.il2cpp_array_new)(str_cls, 1);
        if arr.is_null() {
            return None;
        }
        let slot = (arr as *mut u8).add(size_of::<Il2CppArrayHeader>()) as *mut *mut c_void;
        (api.il2cpp_gc_wbarrier_set_field)(arr, slot, managed.as_ptr() as *mut c_void);
        Some(arr)
    }
}

/// Pre-check via `Proto.Item::FindAttachmentTemplate([param], 0, 0)` (`0x7E37A0`) whether
/// `item` actually supports being held in `"rhand"` or `"lhand"` so non-holdable items skip
/// `SetOwner` entirely (preventing silent `defaultAttachmentTemplate` -> `Worn` fallback and
/// spurious MP `ItemOwnerSync` attach+detach traffic).
fn has_hand_attachment_template(item: Item<'_>, param: &str) -> bool {
    if !item.is_alive() {
        return false;
    }
    unsafe {
        let Some(param_arr) = build_single_param_array(param) else {
            return false;
        };
        let mut level: i32 = 0;
        let mut criterion: i32 = 0;
        let mut args = fots_modloader_sdk::il2cpp_args![param_arr, &mut level, &mut criterion];
        METHOD_ITEM_FIND_ATTACHMENT_TEMPLATE
            .invoke_instance(item.as_raw(), &mut args)
            .ok()
            .is_some_and(|tmpl| !tmpl.is_null())
    }
}

/// Post-check via `Proto.Item::IsHeld(local_char)` (`0x7E8DB0`) verifying `item` is strictly in
/// one of `HeldLeftHand` / `HeldRightHand` / `HeldBothHands` on `local_char` (never `Worn`).
fn is_item_held_by(item: Item<'_>, local_char: Character<'_>) -> bool {
    if !item.is_alive() || !local_char.is_alive() {
        return false;
    }
    unsafe {
        let mut args = fots_modloader_sdk::il2cpp_args![local_char.as_raw()];
        METHOD_ITEM_IS_HELD
            .invoke_instance(item.as_raw(), &mut args)
            .ok()
            .and_then(|boxed| unbox_value::<u8>(boxed))
            .is_some_and(|v| v != 0)
    }
}

/// Attempt to place `spawned` ONLY into a free hand (`"rhand"` -> `"lhand"`) on `local_char`.
///
/// Never places items into worn clothing pockets, bags, or `local_char`'s hidden `"store"`
/// container. Pre-checks `FindAttachmentTemplate(["rhand" | "lhand"], 0, 0)` (`0x7E37A0`) and
/// post-verifies `IsHeld(local_char)` (`0x7E8DB0`), `Item.currentLocation (+0x418) ∈ {3, 4, 5}`,
/// and hand-operator occupancy so items can NEVER silently become `Worn` / equipped. If hands are
/// busy or the item cannot be held in hand, returns `None` so the caller drops it cleanly in
/// front of the player.
fn try_place_in_free_hand<'mt>(
    spawned: Item<'mt>,
    local_char: Character<'mt>,
) -> Option<SpawnPlacementOutcome> {
    if !spawned.is_alive() || !local_char.is_alive() {
        return None;
    }
    let char_item = local_char.as_item();

    let try_hand = |param: &str, expected_right: bool| -> bool {
        let hand_before = if expected_right {
            local_char.items_on_right_hand()
        } else {
            local_char.items_on_left_hand()
        };
        if !hand_before.is_empty() || !has_hand_attachment_template(spawned, param) {
            return false;
        }
        if !spawned.set_owner(char_item, param) {
            return false;
        }
        let held_after = if expected_right {
            local_char.items_on_right_hand()
        } else {
            local_char.items_on_left_hand()
        };
        let Some(effective) = held_after
            .iter()
            .copied()
            .find(|&item| item == spawned)
            .or_else(|| held_after.first().copied())
        else {
            return false;
        };
        if !is_item_held_by(effective, local_char) {
            return false;
        }
        let location = unsafe {
            read_field::<i32>(
                effective.as_raw(),
                offsets::proto::item::instance::CURRENT_LOCATION,
            )
        };
        verify_hand_placement(expected_right, true, location)
    };

    if try_hand("rhand", true) {
        return Some(SpawnPlacementOutcome::RightHand);
    }
    if try_hand("lhand", false) {
        return Some(SpawnPlacementOutcome::LeftHand);
    }

    None
}

/// Configure all alive `UnityEngine.Rigidbody` components on a world-dropped spawned item with
/// `Continuous` collision detection, zero initial velocity, and normal physics (`isKinematic=false`,
/// `useGravity=true`) so fallback world spawns settle cleanly without tunneling or hovering frozen.
fn stabilize_spawned_rigidbodies(spawned: Item<'_>) {
    for rb in spawned.rigidbodies() {
        let _ = rb.set_is_kinematic(false);
        let _ = rb.set_use_gravity(true);
        let _ = rb.set_collision_detection_mode(RIGIDBODY_COLLISION_CONTINUOUS);
        let _ = rb.set_velocity(Vector3::default());
        let _ = rb.set_angular_velocity(Vector3::default());
    }
}

/// Compute the world spawn position `local_pos + normalized(local_forward) * 0.9 + (0, 0.85, 0)`.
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
/// (`Repository` string lookup, pure prefab `InstantiateItem(GameObject)`, or scene `Item::Copy(false)`),
/// placing it directly into the player's pocket/bag, inventory, or free hand (falling back to
/// `Item::DropAt` in front of `localChar` with normal physics when full or for large `Containers`).
pub fn spawn_item_in_front_of_player(
    game: &MainThread,
    prefab_id: &str,
    live_template: Option<&LiveItemTemplate>,
    category: Option<ItemCategory>,
) -> Result<String, String> {
    let id = prefab_id.trim();
    let clean_id = normalize_prefab_id(id);
    if clean_id.is_empty() {
        return Err("cannot spawn empty item ID".to_string());
    }
    let gm = game
        .game_manager()
        .ok_or_else(|| "GameManager is not ready yet".to_string())?;
    if !gm.is_playing() || gm.is_loading_scenes() {
        return Err("enter a world before spawning items".to_string());
    }

    let use_repo_path = live_template
        .map(|t| t.source == TemplateSource::Repository)
        .unwrap_or(false)
        || gm.repository().and_then(|r| r.find_prefab(id)).is_some();

    let (spawned, is_non_repo) = if use_repo_path {
        let item = gm.instantiate_item(id).map_err(|e| e.to_string())?;
        (item, false)
    } else {
        let resolved_tmpl = live_template
            .filter(|t| t.resolve_item(game).is_some() && t.resolve_go(game).is_some())
            .cloned()
            .or_else(|| {
                let needle = id.to_ascii_lowercase();
                discover_live_item_templates(game)
                    .into_iter()
                    .find(|t| t.id.to_ascii_lowercase() == needle)
            })
            .ok_or_else(|| format!("Item '{id}' is not loaded in the current scene"))?;

        let item = resolved_tmpl
            .resolve_item(game)
            .ok_or_else(|| format!("Template for '{id}' was unloaded"))?;
        let go = resolved_tmpl
            .resolve_go(game)
            .ok_or_else(|| format!("Template for '{id}' was unloaded"))?;
        if item.is_character() {
            return Err(format!("Refusing to clone character '{id}'"));
        }

        // Re-check scene handle at spawn time: Item::Copy calls MoveGameObjectToScene(newGo, go.scene)
        // which requires a valid scene (handle != 0), while pure prefab assets (handle == 0) use
        // GameManager::InstantiateItem(GameObject). Guard the template so Unity generates a fresh
        // GUID with zero collision and preserves `isPersistent = 1` + canonical `prefabName`.
        let obj = {
            let _clone_guard = unsafe { SpawnerCloneGuard::enter(item.as_raw(), &clean_id) };
            if go.scene_handle() == 0 {
                gm.instantiate_item_prefab(go).map_err(|e| e.to_string())?
            } else {
                item.copy(false).map_err(|e| e.to_string())?
            }
        };
        (obj, true)
    };

    if !spawned.is_alive() {
        return Err(format!("Spawning '{id}' returned null"));
    }

    if is_non_repo {
        unsafe { normalize_non_repo_spawned_item(spawned.as_raw(), &clean_id) };
    }

    let local_char_opt = gm.local_character();
    if should_attempt_inventory_placement(category)
        && let Some(local_char) = local_char_opt
        && let Some(outcome) = try_place_in_free_hand(spawned, local_char)
    {
        return Ok(format_spawn_status(id, outcome));
    }

    let mut positioned = false;
    if let Some(local_char) = local_char_opt
        && let Some(local_pos) = local_char.position()
    {
        let local_fwd = local_char.forward().unwrap_or(Vector3 {
            x: 0.0,
            y: 0.0,
            z: 1.0,
        });
        let target_pos = compute_spawn_position(local_pos, local_fwd);
        if let Some(item_tf) = spawned.transform()
            && item_tf.set_position(target_pos).is_ok()
        {
            positioned = true;
        }
        let drop_rot = Quaternion {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            w: 1.0,
        };
        if spawned
            .drop_at(target_pos, drop_rot, SPAWN_DROP_DIST_UP)
            .is_ok()
        {
            positioned = true;
        }
    }

    stabilize_spawned_rigidbodies(spawned);

    let outcome = if positioned {
        SpawnPlacementOutcome::WorldDrop
    } else {
        SpawnPlacementOutcome::DefaultTransform
    };
    Ok(format_spawn_status(id, outcome))
}
