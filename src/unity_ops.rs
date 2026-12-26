//! Spawner-specific `Proto.Repository.prefabs` lookup and multi-source live `Proto.Item` template
//! discovery, backed by shared `fots_modloader_sdk::unity` & `fots_modloader_sdk::il2cpp` primitives.

use crate::rvas::{
    METHOD_PERSISTENT_GET_PREFAB_NAME, OFF_SERIALIZABLE_DICT_INNER, OFF_SERIALIZABLE_DICT_KEYS,
    OFF_SERIALIZABLE_DICT_VALUES,
};
use fots_modloader_il2cpp::{Il2CppObject, Il2CppString as RawIl2CppString};
use fots_modloader_sdk::generated::{offsets, types};
use fots_modloader_sdk::il2cpp::{Il2CppDict, Il2CppString, read_field, read_il2cpp_string};
use fots_modloader_sdk::unity::{Component, GameObject};
use std::collections::{HashMap, HashSet, VecDeque};

pub use fots_modloader_sdk::il2cpp::{read_object_collection, read_string_field};
pub use fots_modloader_sdk::unity::{
    get_component_by_meta, get_component_game_object, get_component_in_children_by_meta,
    get_component_transform, get_game_object_scene_handle, get_transform_forward,
    get_transform_position, is_item_character, is_unity_object_alive, read_local_character,
    read_repository, read_unity_object_name, read_world_ready_flags,
    resources_find_objects_of_type_all, set_game_object_active, set_transform_position,
};

/// Discovery source priority for a live `Proto.Item` template in memory.
///
/// Lower priority rank wins when multiple objects share the same canonical item ID:
/// `Repository` (0) < `PrefabAsset` (1) < `LooseSceneInstance` (2) < `OwnedSceneInstance` (3).
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum TemplateSource {
    Repository,
    PrefabAsset,
    LooseSceneInstance,
    OwnedSceneInstance,
}

impl TemplateSource {
    #[inline]
    pub const fn priority_rank(self) -> u8 {
        match self {
            Self::Repository => 0,
            Self::PrefabAsset => 1,
            Self::LooseSceneInstance => 2,
            Self::OwnedSceneInstance => 3,
        }
    }

    /// Returns `true` if `candidate` should replace an already-recorded template of `existing`.
    #[inline]
    pub const fn should_replace(existing: Self, candidate: Self) -> bool {
        candidate.priority_rank() < existing.priority_rank()
    }
}

/// Live Unity main-thread pointers for an indexed `Proto.Item` template.
///
/// Pointers are stored as `usize` so the cache can live in `Mutex<SpawnerRuntime>`, and MUST only
/// ever be dereferenced on the Unity main thread after validating [`is_unity_object_alive`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveItemTemplate {
    pub id: String,
    pub item_ptr: usize,
    pub go_ptr: usize,
    pub source: TemplateSource,
}

/// Normalize a raw prefab/object name into a canonical spawner ID by trimming whitespace and
/// stripping any repeated Unity `"(Clone)"` suffix.
pub fn normalize_prefab_id(raw: &str) -> String {
    let mut s = raw.trim();
    while let Some(stripped) = s
        .strip_suffix(" (Clone)")
        .or_else(|| s.strip_suffix("(Clone)"))
    {
        s = stripped.trim();
    }
    s.to_string()
}

/// Resolve the canonical spawner ID for a `Proto.Item` matching `Persistent::get_PrefabName()`
/// (`0x8945C0`), falling back to `Persistent.prefabName`, `Actor.name`, or `GameObject.name`.
///
/// # Safety
/// `item` and `go` must be live Unity objects on the Unity main thread.
pub unsafe fn read_item_canonical_id(
    item: *mut Il2CppObject,
    go: *mut Il2CppObject,
) -> Option<String> {
    unsafe {
        if let Ok(raw) = METHOD_PERSISTENT_GET_PREFAB_NAME.call0(item)
            && let Some(s) = read_il2cpp_string(raw as *mut RawIl2CppString)
                .map(|s| normalize_prefab_id(&s))
                .filter(|s| !s.is_empty())
        {
            return Some(s);
        }
        if let Some(s) = read_string_field(item, offsets::proto::persistent::instance::PREFAB_NAME)
            .map(|s| normalize_prefab_id(&s))
            .filter(|s| !s.is_empty())
        {
            return Some(s);
        }
        if let Some(s) = read_string_field(item, offsets::proto::actor::instance::NAME)
            .map(|s| normalize_prefab_id(&s))
            .filter(|s| !s.is_empty())
        {
            return Some(s);
        }
        read_unity_object_name(go)
            .map(|s| normalize_prefab_id(&s))
            .filter(|s| !s.is_empty())
    }
}

/// Enumerate all `(prefab_id, prefab_game_object)` pairs from `Repository.prefabs`.
///
/// Uses `_dict (+0x28)` first, falling back to `_keys (+0x38)` + `_values (+0x40)` if `_dict` is null.
///
/// # Safety
/// Must be called on the Unity main thread with a live `Proto.Repository`.
pub unsafe fn read_repository_prefab_pairs(
    repo: *mut Il2CppObject,
) -> Vec<(String, *mut Il2CppObject)> {
    unsafe {
        if !is_unity_object_alive(repo) {
            return Vec::new();
        }
        let prefabs_dict_base: *mut Il2CppObject =
            read_field(repo, offsets::proto::repository::instance::PREFABS);
        if prefabs_dict_base.is_null() {
            return Vec::new();
        }

        let inner_dict: *mut Il2CppObject =
            read_field(prefabs_dict_base, OFF_SERIALIZABLE_DICT_INNER);
        if let Some(dict) =
            Il2CppDict::<*mut RawIl2CppString, *mut Il2CppObject>::from_raw(inner_dict)
        {
            let mut out = Vec::with_capacity(dict.len());
            for (&k_ptr, &v_ptr) in dict.iter() {
                if let Some(id) = Il2CppString::from_raw(k_ptr)
                    .map(|s| s.to_rust_string())
                    .filter(|s| !s.is_empty())
                    && is_unity_object_alive(v_ptr)
                {
                    out.push((id, v_ptr));
                }
            }
            if !out.is_empty() {
                return out;
            }
        }

        let keys_obj: *mut Il2CppObject = read_field(prefabs_dict_base, OFF_SERIALIZABLE_DICT_KEYS);
        let vals_obj: *mut Il2CppObject =
            read_field(prefabs_dict_base, OFF_SERIALIZABLE_DICT_VALUES);
        let keys = read_object_collection(keys_obj);
        let vals = read_object_collection(vals_obj);
        let n = keys.len().min(vals.len());
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            if let Some(id) = Il2CppString::from_raw(keys[i] as *mut RawIl2CppString)
                .map(|s| s.to_rust_string())
                .filter(|s| !s.is_empty())
                && is_unity_object_alive(vals[i])
            {
                out.push((id, vals[i]));
            }
        }
        out
    }
}

/// Find a single prefab `GameObject` in `Repository.prefabs` by exact `prefab_id`.
///
/// # Safety
/// Must be called on the Unity main thread after `il2cpp_init`.
pub unsafe fn find_repository_prefab(prefab_id: &str) -> Option<*mut Il2CppObject> {
    unsafe {
        let repo = read_repository()?;
        let prefabs_dict_base: *mut Il2CppObject =
            read_field(repo, offsets::proto::repository::instance::PREFABS);
        if prefabs_dict_base.is_null() {
            return None;
        }

        let inner_dict: *mut Il2CppObject =
            read_field(prefabs_dict_base, OFF_SERIALIZABLE_DICT_INNER);
        if let Some(dict) =
            Il2CppDict::<*mut RawIl2CppString, *mut Il2CppObject>::from_raw(inner_dict)
        {
            for (&k_ptr, &v_ptr) in dict.iter() {
                if let Some(s) = Il2CppString::from_raw(k_ptr)
                    && s.to_rust_string() == prefab_id
                    && is_unity_object_alive(v_ptr)
                {
                    return Some(v_ptr);
                }
            }
        }

        let keys_obj: *mut Il2CppObject = read_field(prefabs_dict_base, OFF_SERIALIZABLE_DICT_KEYS);
        let vals_obj: *mut Il2CppObject =
            read_field(prefabs_dict_base, OFF_SERIALIZABLE_DICT_VALUES);
        let keys = read_object_collection(keys_obj);
        let vals = read_object_collection(vals_obj);
        let n = keys.len().min(vals.len());
        for i in 0..n {
            if let Some(s) = Il2CppString::from_raw(keys[i] as *mut RawIl2CppString)
                && s.to_rust_string() == prefab_id
                && is_unity_object_alive(vals[i])
            {
                return Some(vals[i]);
            }
        }
        None
    }
}

unsafe fn classify_item_template_source(
    item: *mut Il2CppObject,
    go: *mut Il2CppObject,
) -> TemplateSource {
    unsafe {
        if GameObject::scene_handle(go) == 0 {
            return TemplateSource::PrefabAsset;
        }
        let contained_in: *mut Il2CppObject =
            read_field(item, offsets::proto::item::instance::CONTAINED_IN);
        if is_unity_object_alive(contained_in) {
            TemplateSource::OwnedSceneInstance
        } else {
            TemplateSource::LooseSceneInstance
        }
    }
}

unsafe fn collect_item_kit_items(kit: *mut Il2CppObject, out: &mut Vec<*mut Il2CppObject>) {
    unsafe {
        if !is_unity_object_alive(kit) {
            return;
        }
        let entries_col: *mut Il2CppObject =
            read_field(kit, offsets::proto::item_kit::instance::ITEMS);
        for entry in read_object_collection(entries_col) {
            if entry.is_null() {
                continue;
            }
            let item_obj: *mut Il2CppObject =
                read_field(entry, offsets::proto::item_kit_entry::instance::ITEM);
            if is_unity_object_alive(item_obj) {
                out.push(item_obj);
            }
        }
    }
}

/// Discover all loaded spawnable `Proto.Item` templates across `Repository.prefabs`,
/// `Proto.ItemKit` assets, `Proto.CharacterTemplate.initialItemKits`,
/// `Resources.FindObjectsOfTypeAll<Proto.Item>()`, `Item.replaceOnOwnerChange`, and
/// `ItemGenerator.items`, deduplicated by case-insensitive canonical ID with priority ranking
/// (`Repository > PrefabAsset > LooseSceneInstance > OwnedSceneInstance`).
///
/// # Safety
/// Must be called on the Unity main thread while `is_playing && !loading_scenes`.
pub unsafe fn discover_live_item_templates() -> Vec<LiveItemTemplate> {
    unsafe {
        let mut best_by_key: HashMap<String, LiveItemTemplate> = HashMap::new();
        let mut visited_items: HashSet<usize> = HashSet::new();
        let mut pending_items: VecDeque<*mut Il2CppObject> = VecDeque::new();

        let mut register_template =
            |id: String, item: *mut Il2CppObject, go: *mut Il2CppObject, source: TemplateSource| {
                let norm = normalize_prefab_id(&id);
                if norm.is_empty() {
                    return;
                }
                let key = norm.to_ascii_lowercase();
                let candidate = LiveItemTemplate {
                    id: norm,
                    item_ptr: item as usize,
                    go_ptr: go as usize,
                    source,
                };
                match best_by_key.get(&key) {
                    Some(existing) if !TemplateSource::should_replace(existing.source, source) => {}
                    _ => {
                        best_by_key.insert(key, candidate);
                    }
                }
            };

        // 1. Authoritative Repository.prefabs dictionary (Priority 0).
        if let Some(repo) = read_repository() {
            for (repo_key, prefab_go) in read_repository_prefab_pairs(repo) {
                let Some(item) = GameObject::get_component_meta(prefab_go, types::proto::ITEM)
                    .or_else(|| {
                        GameObject::get_component_in_children_meta(
                            prefab_go,
                            types::proto::ITEM,
                            true,
                        )
                    })
                else {
                    continue;
                };
                if is_item_character(item) {
                    continue;
                }
                register_template(repo_key, item, prefab_go, TemplateSource::Repository);
                if visited_items.insert(item as usize) {
                    pending_items.push_back(item);
                }
            }
        }

        // 2. Loaded Proto.ItemKit assets (e.g. character outfits/equipment prefabs).
        let mut kit_items = Vec::new();
        for kit in resources_find_objects_of_type_all(types::proto::ITEM_KIT).unwrap_or_default() {
            collect_item_kit_items(kit, &mut kit_items);
        }

        // 3. Loaded Proto.CharacterTemplate.initialItemKits (covers any kit referenced by templates).
        for tmpl in
            resources_find_objects_of_type_all(types::proto::CHARACTER_TEMPLATE).unwrap_or_default()
        {
            let kits_col: *mut Il2CppObject = read_field(
                tmpl,
                offsets::proto::character_template::instance::INITIAL_ITEM_KITS,
            );
            for kit in read_object_collection(kits_col) {
                collect_item_kit_items(kit, &mut kit_items);
            }
        }

        for item in kit_items {
            if visited_items.insert(item as usize) {
                pending_items.push_back(item);
            }
        }

        // 4. All loaded Proto.Item objects in Unity memory (both prefab assets and scene instances).
        for item in resources_find_objects_of_type_all(types::proto::ITEM).unwrap_or_default() {
            if visited_items.insert(item as usize) {
                pending_items.push_back(item);
            }
        }

        // 5. Process queue and follow replaceOnOwnerChange / ItemGenerator.items references.
        while let Some(item) = pending_items.pop_front() {
            if !is_unity_object_alive(item) || is_item_character(item) {
                continue;
            }
            let Some(go) = Component::game_object(item) else {
                continue;
            };

            if let Some(id) = read_item_canonical_id(item, go) {
                let source = classify_item_template_source(item, go);
                register_template(id, item, go, source);
            }

            let replace_obj: *mut Il2CppObject = read_field(
                item,
                offsets::proto::item::instance::REPLACE_ON_OWNER_CHANGE,
            );
            if is_unity_object_alive(replace_obj) && visited_items.insert(replace_obj as usize) {
                pending_items.push_back(replace_obj);
            }

            if let Some(gen_comp) = GameObject::get_component_meta(go, types::proto::ITEM_GENERATOR)
            {
                // Proto.ItemGenerator.items (+0x48) is `List<Proto.Item>` (never GameObject).
                let gen_items_col: *mut Il2CppObject =
                    read_field(gen_comp, offsets::proto::item_generator::instance::ITEMS);
                for gen_item in read_object_collection(gen_items_col) {
                    if is_unity_object_alive(gen_item) && visited_items.insert(gen_item as usize) {
                        pending_items.push_back(gen_item);
                    }
                }
            }
        }

        best_by_key.into_values().collect()
    }
}
