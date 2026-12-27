//! Spawner-specific multi-source live `Proto.Item` template discovery backed by
//! `fots_modloader_sdk::game::{MainThread, unity, proto}` and weak cross-frame handles.

use fots_modloader_sdk::prelude::{GameObject, Item, MainThread, WeakObject};
use fots_modloader_sdk::raw::fots_modloader_il2cpp::Il2CppObject;
use fots_modloader_sdk::raw::generated::{offsets, types};
use fots_modloader_sdk::raw::il2cpp::{read_field, read_object_collection, read_string_field};
use fots_modloader_sdk::raw::unity::{
    Component as RawComponent, GameObject as RawGameObject, is_item_character,
    is_unity_object_alive, read_unity_object_name, resources_find_objects_of_type_all,
};
use std::collections::{HashMap, HashSet, VecDeque};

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

/// Cross-frame `Send + Sync` weak reference pair for an indexed `Proto.Item` template.
///
/// Validated safely on the Unity main thread via [`Self::resolve_item`] / [`Self::resolve_go`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveItemTemplate {
    pub id: String,
    item: Option<WeakObject<Item<'static>>>,
    go: Option<WeakObject<GameObject<'static>>>,
    pub source: TemplateSource,
    #[cfg(test)]
    pub test_tag: usize,
}

impl LiveItemTemplate {
    fn from_live(id: String, item: Item<'_>, go: GameObject<'_>, source: TemplateSource) -> Self {
        Self {
            id,
            item: Some(item.weak()),
            go: Some(go.weak()),
            source,
            #[cfg(test)]
            test_tag: 0,
        }
    }

    /// Resolve the template's `Proto.Item` handle if still alive on the Unity main thread.
    #[inline]
    pub fn resolve_item<'mt>(&self, game: &'mt MainThread) -> Option<Item<'mt>> {
        self.item?.resolve(game)
    }

    /// Resolve the template's `UnityEngine.GameObject` handle if still alive on the Unity main thread.
    #[inline]
    pub fn resolve_go<'mt>(&self, game: &'mt MainThread) -> Option<GameObject<'mt>> {
        self.go?.resolve(game)
    }

    #[cfg(test)]
    pub fn new_for_test(id: impl Into<String>, test_tag: usize, source: TemplateSource) -> Self {
        Self {
            id: id.into(),
            item: None,
            go: None,
            source,
            test_tag,
        }
    }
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

/// Resolve the canonical spawner ID for a live `Proto.Item` (`Persistent.PrefabName` ->
/// `Persistent.prefabName` -> `Actor.name` -> `GameObject.name`).
pub fn read_item_canonical_id(item: Item<'_>, go: GameObject<'_>) -> Option<String> {
    if let Some(s) = item
        .prefab_name()
        .map(|s| normalize_prefab_id(&s))
        .filter(|s| !s.is_empty())
    {
        return Some(s);
    }
    go.name()
        .map(|s| normalize_prefab_id(&s))
        .filter(|s| !s.is_empty())
}

fn classify_item_template_source(item: Item<'_>, go: GameObject<'_>) -> TemplateSource {
    if go.scene_handle() == 0 {
        return TemplateSource::PrefabAsset;
    }
    let contained = unsafe {
        let ptr: *mut Il2CppObject =
            read_field(item.as_raw(), offsets::proto::item::instance::CONTAINED_IN);
        is_unity_object_alive(ptr)
    };
    if contained {
        TemplateSource::OwnedSceneInstance
    } else {
        TemplateSource::LooseSceneInstance
    }
}

unsafe fn collect_item_kit_raw_items(kit: *mut Il2CppObject, out: &mut Vec<*mut Il2CppObject>) {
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

unsafe fn collect_all_kit_raw_items() -> Vec<*mut Il2CppObject> {
    unsafe {
        let mut kit_items = Vec::new();
        for kit in resources_find_objects_of_type_all(types::proto::ITEM_KIT).unwrap_or_default() {
            collect_item_kit_raw_items(kit, &mut kit_items);
        }
        for tmpl in
            resources_find_objects_of_type_all(types::proto::CHARACTER_TEMPLATE).unwrap_or_default()
        {
            let kits_col: *mut Il2CppObject = read_field(
                tmpl,
                offsets::proto::character_template::instance::INITIAL_ITEM_KITS,
            );
            for kit in read_object_collection(kits_col) {
                collect_item_kit_raw_items(kit, &mut kit_items);
            }
        }
        kit_items
    }
}

unsafe fn collect_item_graph_neighbors(
    item_raw: *mut Il2CppObject,
    go_raw: *mut Il2CppObject,
    out: &mut Vec<*mut Il2CppObject>,
) {
    unsafe {
        let replace_obj: *mut Il2CppObject = read_field(
            item_raw,
            offsets::proto::item::instance::REPLACE_ON_OWNER_CHANGE,
        );
        if is_unity_object_alive(replace_obj) {
            out.push(replace_obj);
        }
        if let Some(gen_comp) =
            RawGameObject::get_component_meta(go_raw, types::proto::ITEM_GENERATOR)
        {
            // Proto.ItemGenerator.items (+0x48) is `List<Proto.Item>` (never GameObject).
            let gen_items_col: *mut Il2CppObject =
                read_field(gen_comp, offsets::proto::item_generator::instance::ITEMS);
            for gen_item in read_object_collection(gen_items_col) {
                if is_unity_object_alive(gen_item) {
                    out.push(gen_item);
                }
            }
        }
    }
}

/// Discover all loaded spawnable `Proto.Item` templates across `Repository.prefabs`,
/// `Proto.ItemKit` assets, `Proto.CharacterTemplate.initialItemKits`,
/// `Resources.FindObjectsOfTypeAll<Proto.Item>()`, `Item.replaceOnOwnerChange`, and
/// `ItemGenerator.items`, deduplicated by case-insensitive canonical ID with priority ranking
/// (`Repository > PrefabAsset > LooseSceneInstance > OwnedSceneInstance`).
pub fn discover_live_item_templates(game: &MainThread) -> Vec<LiveItemTemplate> {
    let mut best_by_key: HashMap<String, LiveItemTemplate> = HashMap::new();
    let mut visited_items: HashSet<usize> = HashSet::new();
    let mut pending_items: VecDeque<Item<'_>> = VecDeque::new();

    let mut register_template =
        |id: String, item: Item<'_>, go: GameObject<'_>, source: TemplateSource| {
            let norm = normalize_prefab_id(&id);
            if norm.is_empty() {
                return;
            }
            let key = norm.to_ascii_lowercase();
            let candidate = LiveItemTemplate::from_live(norm, item, go, source);
            match best_by_key.get(&key) {
                Some(existing) if !TemplateSource::should_replace(existing.source, source) => {}
                _ => {
                    best_by_key.insert(key, candidate);
                }
            }
        };

    // 1. Authoritative Repository.prefabs dictionary (Priority 0).
    if let Some(repo) = game.game_manager().and_then(|gm| gm.repository()) {
        for (repo_key, prefab_go) in repo.prefabs() {
            let Some(item) = prefab_go
                .component::<Item<'static>>()
                .or_else(|| prefab_go.component_in_children::<Item<'static>>(true))
            else {
                continue;
            };
            if item.is_character() {
                continue;
            }
            register_template(repo_key, item, prefab_go, TemplateSource::Repository);
            if visited_items.insert(item.as_raw() as usize) {
                pending_items.push_back(item);
            }
        }
    }

    // 2 & 3. Loaded Proto.ItemKit and CharacterTemplate.initialItemKits assets.
    for raw_item in unsafe { collect_all_kit_raw_items() } {
        if visited_items.insert(raw_item as usize) {
            pending_items.push_back(unsafe { Item::from_raw(raw_item, game) });
        }
    }

    // 4. All loaded Proto.Item objects in Unity memory (both prefab assets and scene instances).
    for item in game.find_all_resources::<Item<'static>>() {
        if visited_items.insert(item.as_raw() as usize) {
            pending_items.push_back(item);
        }
    }

    // 5. Process queue and follow replaceOnOwnerChange / ItemGenerator.items references.
    let mut neighbors = Vec::new();
    while let Some(item) = pending_items.pop_front() {
        if !item.is_alive() || item.is_character() {
            continue;
        }
        let Some(go) = item.game_object() else {
            continue;
        };

        if let Some(id) = read_item_canonical_id(item, go) {
            let source = classify_item_template_source(item, go);
            register_template(id, item, go, source);
        }

        neighbors.clear();
        unsafe { collect_item_graph_neighbors(item.as_raw(), go.as_raw(), &mut neighbors) };
        for raw_next in neighbors.drain(..) {
            if visited_items.insert(raw_next as usize) {
                pending_items.push_back(unsafe { Item::from_raw(raw_next, game) });
            }
        }
    }

    best_by_key.into_values().collect()
}

/// Raw non-Repository template entry used exclusively by `spawn.rs`'s `InstantiatePrefab`
/// save/load fallback detour (which runs inside an IL2CPP hook without a `&MainThread` token).
pub(crate) struct RawNonRepoTemplate {
    pub id: String,
    pub item_ptr: *mut Il2CppObject,
    pub go_ptr: *mut Il2CppObject,
    pub source: TemplateSource,
}

unsafe fn read_raw_item_canonical_id(
    item: *mut Il2CppObject,
    go: *mut Il2CppObject,
) -> Option<String> {
    unsafe {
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

/// Enumerate all non-Repository live `Proto.Item` templates on the Unity main thread for the
/// `GameManager::InstantiatePrefab` save/load fallback detour.
///
/// # Safety
/// Must be called on the Unity main thread after `il2cpp_init`.
pub(crate) unsafe fn discover_raw_non_repo_templates() -> Vec<RawNonRepoTemplate> {
    unsafe {
        let mut best_by_key: HashMap<String, RawNonRepoTemplate> = HashMap::new();
        let mut visited: HashSet<usize> = HashSet::new();
        let mut pending: VecDeque<*mut Il2CppObject> = VecDeque::new();

        for raw in collect_all_kit_raw_items() {
            if visited.insert(raw as usize) {
                pending.push_back(raw);
            }
        }
        for raw in resources_find_objects_of_type_all(types::proto::ITEM).unwrap_or_default() {
            if visited.insert(raw as usize) {
                pending.push_back(raw);
            }
        }

        let mut neighbors = Vec::new();
        while let Some(item) = pending.pop_front() {
            if !is_unity_object_alive(item) || is_item_character(item) {
                continue;
            }
            let Some(go) = RawComponent::game_object(item) else {
                continue;
            };
            if let Some(id) = read_raw_item_canonical_id(item, go) {
                let source = if RawGameObject::scene_handle(go) == 0 {
                    TemplateSource::PrefabAsset
                } else {
                    let contained: *mut Il2CppObject =
                        read_field(item, offsets::proto::item::instance::CONTAINED_IN);
                    if is_unity_object_alive(contained) {
                        TemplateSource::OwnedSceneInstance
                    } else {
                        TemplateSource::LooseSceneInstance
                    }
                };
                let key = id.to_ascii_lowercase();
                let should_insert = match best_by_key.get(&key) {
                    Some(existing) => TemplateSource::should_replace(existing.source, source),
                    None => true,
                };
                if should_insert {
                    best_by_key.insert(
                        key,
                        RawNonRepoTemplate {
                            id,
                            item_ptr: item,
                            go_ptr: go,
                            source,
                        },
                    );
                }
            }

            neighbors.clear();
            collect_item_graph_neighbors(item, go, &mut neighbors);
            for raw_next in neighbors.drain(..) {
                if visited.insert(raw_next as usize) {
                    pending.push_back(raw_next);
                }
            }
        }

        best_by_key.into_values().collect()
    }
}
