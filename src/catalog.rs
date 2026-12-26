//! Item catalog data model, disk JSON cache (`Mods\data\spawner\catalog.json`), bidirectional
//! related-item graph builder, and full-world IL2CPP item indexer (`Repository.prefabs`,
//! `Proto.ItemKit`, `CharacterTemplate.initialItemKits`, and `Resources.FindObjectsOfTypeAll`).

use crate::rvas::{
    LiveItemTemplate, METHOD_OPERABLE_GET_SHORT_NAME, TemplateSource, discover_live_item_templates,
    normalize_prefab_id, read_item_canonical_id,
};
use fots_modloader_il2cpp::{Il2CppObject, Il2CppString as RawIl2CppString};
use fots_modloader_sdk::generated::{offsets, types};
use fots_modloader_sdk::il2cpp::{
    read_field, read_il2cpp_string, read_object_collection, read_string_field,
};
use fots_modloader_sdk::unity::{
    Component, GameObject, is_unity_object_alive, read_repository, read_unity_object_name,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

/// Disk catalog schema version (v3 fixes Clothing/Container/Weapon classification + own-GO component lookup).
pub const CATALOG_SCHEMA_VERSION: u32 = 3;
/// Catalog cache filename stored inside `Mods\data\spawner\`.
pub const CATALOG_FILENAME: &str = "catalog.json";
/// Canonical item IDs forced visible (`displayed_on_screen = true`) in the Spawner catalog even
/// when vanilla prefab metadata hides them (e.g. Story-Mode `zapper` + vibe/shock devices).
pub const FORCED_VISIBLE_IDS: &[&str] = &["zapper", "egg1", "electro_nipple_clamps"];

/// Returns `true` if `id` should always be surfaced as visible (`displayed_on_screen = true`) in
/// the Spawner catalog regardless of vanilla prefab visibility flags.
pub fn is_forced_visible_id(id: &str) -> bool {
    let trimmed = id.trim();
    FORCED_VISIBLE_IDS
        .iter()
        .any(|&cand| trimmed.eq_ignore_ascii_case(cand))
}

/// Discovery origin recorded for a catalog entry.
#[derive(Debug, Default, Copy, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CatalogSource {
    #[default]
    Repository,
    PrefabAsset,
    SceneInstance,
}

impl CatalogSource {
    #[inline]
    pub const fn priority_rank(self) -> u8 {
        match self {
            Self::Repository => 0,
            Self::PrefabAsset => 1,
            Self::SceneInstance => 2,
        }
    }
}

impl From<TemplateSource> for CatalogSource {
    fn from(src: TemplateSource) -> Self {
        match src {
            TemplateSource::Repository => Self::Repository,
            TemplateSource::PrefabAsset => Self::PrefabAsset,
            TemplateSource::LooseSceneInstance | TemplateSource::OwnedSceneInstance => {
                Self::SceneInstance
            }
        }
    }
}

/// High-level item filter categories shown in the Spawner UI tab bar.
#[derive(Debug, Default, Copy, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ItemCategory {
    #[default]
    All,
    Restraints,
    Keys,
    Clothing,
    Containers,
    Tools,
    Weapons,
    Misc,
}

impl ItemCategory {
    pub const ALL_TABS: [ItemCategory; 8] = [
        ItemCategory::All,
        ItemCategory::Restraints,
        ItemCategory::Keys,
        ItemCategory::Clothing,
        ItemCategory::Containers,
        ItemCategory::Tools,
        ItemCategory::Weapons,
        ItemCategory::Misc,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Restraints => "Restraints",
            Self::Keys => "Keys",
            Self::Clothing => "Clothing",
            Self::Containers => "Containers",
            Self::Tools => "Tools",
            Self::Weapons => "Weapons",
            Self::Misc => "Misc",
        }
    }
}

/// Persisted metadata for a single spawnable `Proto.Item` prefab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogEntry {
    pub id: String,
    pub display_name: String,
    pub category: ItemCategory,
    pub displayed_on_screen: bool,
    #[serde(default)]
    pub source: CatalogSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_code: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub related_ids: Vec<String>,
}

/// Root JSON document persisted at `Mods\data\spawner\catalog.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogCache {
    pub version: u32,
    pub entries: Vec<CatalogEntry>,
}

impl Default for CatalogCache {
    fn default() -> Self {
        Self {
            version: CATALOG_SCHEMA_VERSION,
            entries: Vec::new(),
        }
    }
}

impl CatalogCache {
    pub fn new(entries: Vec<CatalogEntry>) -> Self {
        Self {
            version: CATALOG_SCHEMA_VERSION,
            entries,
        }
    }

    /// Resolve `Mods\data\spawner\catalog.json`, creating the data directory if needed.
    pub fn default_path() -> Result<PathBuf, String> {
        let dir = fots_modloader_sdk::mod_dir::ensure_current_mod_data_dir()?;
        Ok(dir.join(CATALOG_FILENAME))
    }

    pub fn load_from_path(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("failed to read catalog {}: {e}", path.display()))?;
        let mut cache: Self = serde_json::from_str(&raw)
            .map_err(|e| format!("failed to parse catalog {}: {e}", path.display()))?;
        if cache.version != CATALOG_SCHEMA_VERSION {
            return Err(format!(
                "unsupported catalog version {} (expected {})",
                cache.version, CATALOG_SCHEMA_VERSION
            ));
        }
        for entry in &mut cache.entries {
            if is_forced_visible_id(&entry.id) {
                entry.displayed_on_screen = true;
            }
        }
        Ok(cache)
    }

    pub fn save_to_path(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create dir {}: {e}", parent.display()))?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("failed to serialize catalog: {e}"))?;
        let pid = std::process::id();
        let tmp_path = path.with_extension(format!("json.{pid}.tmp"));
        fs::write(&tmp_path, json.as_bytes())
            .map_err(|e| format!("failed to write temp catalog {}: {e}", tmp_path.display()))?;
        if path.exists() {
            let _ = fs::remove_file(path);
        }
        fs::rename(&tmp_path, path).map_err(|e| {
            let _ = fs::remove_file(&tmp_path);
            format!("failed to move catalog into {}: {e}", path.display())
        })
    }
}

/// Raw pre-graph item data collected during catalog scanning (also used in unit tests).
#[derive(Debug, Clone, Default)]
pub struct RawCatalogItem {
    pub id: String,
    pub display_name: String,
    pub category: ItemCategory,
    pub displayed_on_screen: bool,
    pub source: CatalogSource,
    pub lock_code: Option<String>,
    pub key_code: Option<String>,
    pub replace_on_owner_change: Option<String>,
    pub generated_prefabs: Vec<String>,
}

/// Classification feature flags collected from an item prefab's components and tags.
#[derive(Debug, Clone, Default)]
pub struct CategorySignals {
    pub has_restraint: bool,
    pub has_lock: bool,
    pub has_key: bool,
    pub has_firearm: bool,
    pub has_bullet: bool,
    pub has_melee_weapon: bool,
    pub has_generator: bool,
    pub has_capacity: bool,
    pub tag_restraint: bool,
    pub tag_cloth: bool,
    pub tag_wearable: bool,
    pub tag_accessory: bool,
    pub tag_container: bool,
    pub tag_tool: bool,
    pub tag_weapon: bool,
    pub category_token_name: Option<String>,
}

/// Derive a single deterministic [`ItemCategory`] from collected component/tag signals.
///
/// Priority order prevents wearable clothing with pockets/stash capacity (`AM Booties`, `Ava boots`,
/// `Boxers`, jackets, bras) from falling into `Containers`, prevents wearable belts with a melee
/// slap/whip component from falling into `Weapons`, and prevents locked lockers/closets from
/// falling into `Restraints`.
pub fn classify_item(sig: &CategorySignals) -> ItemCategory {
    let cat_lower = sig
        .category_token_name
        .as_deref()
        .unwrap_or("")
        .to_ascii_lowercase();

    let is_clothing = sig.tag_cloth
        || sig.tag_wearable
        || sig.tag_accessory
        || cat_lower.contains("cloth")
        || cat_lower.contains("wear")
        || cat_lower.contains("outfit")
        || cat_lower.contains("shoe")
        || cat_lower.contains("boot")
        || cat_lower.contains("accessory")
        || cat_lower.contains("underwear")
        || cat_lower.contains("belt");

    if sig.has_key || cat_lower.contains("key") {
        return ItemCategory::Keys;
    }
    if sig.has_restraint
        || sig.tag_restraint
        || cat_lower.contains("restraint")
        || cat_lower.contains("bondage")
        || cat_lower.contains("cuff")
        || cat_lower.contains("gag")
    {
        return ItemCategory::Restraints;
    }
    if sig.has_firearm
        || sig.has_bullet
        || (sig.tag_weapon && !is_clothing)
        || cat_lower.contains("weapon")
        || cat_lower.contains("firearm")
        || cat_lower.contains("ammo")
    {
        return ItemCategory::Weapons;
    }
    if is_clothing {
        return ItemCategory::Clothing;
    }
    if sig.has_melee_weapon || sig.tag_weapon {
        return ItemCategory::Weapons;
    }
    if sig.tag_container
        || sig.has_capacity
        || cat_lower.contains("container")
        || cat_lower.contains("bag")
        || cat_lower.contains("box")
        || cat_lower.contains("case")
        || cat_lower.contains("locker")
        || cat_lower.contains("closet")
    {
        return ItemCategory::Containers;
    }
    if sig.tag_tool || sig.has_generator || cat_lower.contains("tool") {
        return ItemCategory::Tools;
    }
    if sig.has_lock {
        return ItemCategory::Restraints;
    }
    ItemCategory::Misc
}

fn normalize_code(code: Option<&str>) -> Option<String> {
    code.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
}

fn strip_key_stem(id_lower: &str) -> Option<&str> {
    if let Some(rest) = id_lower
        .strip_prefix("key_")
        .or_else(|| id_lower.strip_prefix("keys_"))
        .or_else(|| id_lower.strip_prefix("key-"))
        .or_else(|| id_lower.strip_suffix("_key"))
        .or_else(|| id_lower.strip_suffix("_keys"))
        .or_else(|| id_lower.strip_suffix("-key"))
    {
        let trimmed = rest.trim_matches(|c| c == '_' || c == '-' || c == ' ');
        if trimmed.len() >= 3 {
            return Some(trimmed);
        }
    }
    None
}

/// Build finalized, sorted [`CatalogEntry`] list with bidirectional `related_ids` links:
/// 1. Exact case-insensitive `ItemLock.code == ItemKey.code`
/// 2. Bidirectional `replaceOnOwnerChange` (`unrigged <-> rigged`)
/// 3. Bidirectional `ItemGenerator.items` (roll <-> strips)
/// 4. Lightweight token-stem fallback (`key_handcuffs_kate <-> handcuffs_kate`)
pub fn build_catalog_entries(raw_items: Vec<RawCatalogItem>) -> Vec<CatalogEntry> {
    let mut deduped: Vec<RawCatalogItem> = Vec::with_capacity(raw_items.len());
    let mut lower_id_to_idx: HashMap<String, usize> = HashMap::with_capacity(raw_items.len());

    for item in raw_items {
        let trimmed_id = normalize_prefab_id(&item.id);
        if trimmed_id.is_empty() {
            continue;
        }
        let lower_id = trimmed_id.to_ascii_lowercase();
        let display_name = if item.display_name.trim().is_empty() {
            trimmed_id.clone()
        } else {
            item.display_name.trim().to_string()
        };
        let normalized_item = RawCatalogItem {
            id: trimmed_id,
            display_name,
            ..item
        };
        if let Some(&existing_idx) = lower_id_to_idx.get(&lower_id) {
            if normalized_item.source.priority_rank() < deduped[existing_idx].source.priority_rank()
            {
                deduped[existing_idx] = normalized_item;
            }
            continue;
        }
        let idx = deduped.len();
        lower_id_to_idx.insert(lower_id, idx);
        deduped.push(normalized_item);
    }

    let n = deduped.len();
    let mut links: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); n];
    let add_edge = |links: &mut [BTreeSet<usize>], a: usize, b: usize| {
        if a != b {
            links[a].insert(b);
            links[b].insert(a);
        }
    };

    // 1. Exact case-insensitive ItemLock.code <-> ItemKey.code.
    let mut locks_by_code: HashMap<String, Vec<usize>> = HashMap::new();
    let mut keys_by_code: HashMap<String, Vec<usize>> = HashMap::new();
    for (idx, item) in deduped.iter().enumerate() {
        if let Some(code) = normalize_code(item.lock_code.as_deref()) {
            locks_by_code.entry(code).or_default().push(idx);
        }
        if let Some(code) = normalize_code(item.key_code.as_deref()) {
            keys_by_code.entry(code).or_default().push(idx);
        }
    }
    for (code, lock_indices) in &locks_by_code {
        if let Some(key_indices) = keys_by_code.get(code) {
            for &li in lock_indices {
                for &ki in key_indices {
                    add_edge(&mut links, li, ki);
                }
            }
        }
    }

    // 2. Bidirectional replaceOnOwnerChange (unrigged <-> rigged).
    // 3. Bidirectional ItemGenerator.items (generator <-> generated pieces).
    for (idx, item) in deduped.iter().enumerate() {
        if let Some(target_name) = item.replace_on_owner_change.as_deref()
            && let Some(&other) = lower_id_to_idx.get(&target_name.trim().to_ascii_lowercase())
        {
            add_edge(&mut links, idx, other);
        }
        for gen_name in &item.generated_prefabs {
            if let Some(&other) = lower_id_to_idx.get(&gen_name.trim().to_ascii_lowercase()) {
                add_edge(&mut links, idx, other);
            }
        }
    }

    // 4. Lightweight token-stem fallback (`key_<stem>` <-> `<stem>`).
    for (idx, item) in deduped.iter().enumerate() {
        let lower = item.id.to_ascii_lowercase();
        if let Some(stem) = strip_key_stem(&lower)
            && let Some(&other) = lower_id_to_idx.get(stem)
        {
            add_edge(&mut links, idx, other);
        }
    }

    let mut entries: Vec<CatalogEntry> = deduped
        .iter()
        .enumerate()
        .map(|(idx, item)| {
            let mut related_ids: Vec<String> =
                links[idx].iter().map(|&j| deduped[j].id.clone()).collect();
            related_ids.sort();
            CatalogEntry {
                id: item.id.clone(),
                display_name: item.display_name.clone(),
                category: item.category,
                displayed_on_screen: item.displayed_on_screen || is_forced_visible_id(&item.id),
                source: item.source,
                lock_code: item.lock_code.clone().filter(|s| !s.trim().is_empty()),
                key_code: item.key_code.clone().filter(|s| !s.trim().is_empty()),
                related_ids,
            }
        })
        .collect();

    entries.sort_by(|a, b| {
        a.display_name
            .to_ascii_lowercase()
            .cmp(&b.display_name.to_ascii_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    entries
}

/// Merge newly-scanned `fresh` catalog entries into previously persisted `existing` entries.
///
/// Keeps entries from previously-visited scenes/chapters while preferring fresh live metadata
/// (or higher-priority [`CatalogSource`]) and unioning bidirectional `related_ids`.
pub fn merge_catalog_entries(
    existing: Vec<CatalogEntry>,
    fresh: Vec<CatalogEntry>,
) -> Vec<CatalogEntry> {
    let mut by_key: HashMap<String, CatalogEntry> =
        HashMap::with_capacity(existing.len() + fresh.len());
    for mut entry in existing {
        if is_forced_visible_id(&entry.id) {
            entry.displayed_on_screen = true;
        }
        let key = entry.id.to_ascii_lowercase();
        by_key.insert(key, entry);
    }
    for mut entry in fresh {
        if is_forced_visible_id(&entry.id) {
            entry.displayed_on_screen = true;
        }
        let key = entry.id.to_ascii_lowercase();
        if let Some(prev) = by_key.remove(&key) {
            let mut merged_rel: BTreeSet<String> = prev.related_ids.into_iter().collect();
            for r in entry.related_ids {
                merged_rel.insert(r);
            }
            merged_rel.remove(&entry.id);
            entry.related_ids = merged_rel.into_iter().collect();
            if prev.source.priority_rank() < entry.source.priority_rank() {
                entry.source = prev.source;
            }
        }
        by_key.insert(key, entry);
    }
    let mut entries: Vec<CatalogEntry> = by_key.into_values().collect();
    entries.sort_by(|a, b| {
        a.display_name
            .to_ascii_lowercase()
            .cmp(&b.display_name.to_ascii_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    entries
}

struct RepoTagPtrs {
    accessory: *mut Il2CppObject,
    cloth: *mut Il2CppObject,
    restraint: *mut Il2CppObject,
    tool: *mut Il2CppObject,
    container: *mut Il2CppObject,
    weapon: *mut Il2CppObject,
    wearable: *mut Il2CppObject,
}

unsafe fn read_repo_tags(repo: *mut Il2CppObject) -> RepoTagPtrs {
    unsafe {
        let tags_obj: *mut Il2CppObject =
            read_field(repo, offsets::proto::repository::instance::TAGS);
        if tags_obj.is_null() {
            return RepoTagPtrs {
                accessory: core::ptr::null_mut(),
                cloth: core::ptr::null_mut(),
                restraint: core::ptr::null_mut(),
                tool: core::ptr::null_mut(),
                container: core::ptr::null_mut(),
                weapon: core::ptr::null_mut(),
                wearable: core::ptr::null_mut(),
            };
        }
        RepoTagPtrs {
            accessory: read_field(
                tags_obj,
                offsets::proto::repository_tags::instance::ACCESSORY,
            ),
            cloth: read_field(tags_obj, offsets::proto::repository_tags::instance::CLOTH),
            restraint: read_field(
                tags_obj,
                offsets::proto::repository_tags::instance::RESTRAINT,
            ),
            tool: read_field(tags_obj, offsets::proto::repository_tags::instance::TOOL),
            container: read_field(
                tags_obj,
                offsets::proto::repository_tags::instance::CONTAINER,
            ),
            weapon: read_field(tags_obj, offsets::proto::repository_tags::instance::WEAPON),
            wearable: read_field(
                tags_obj,
                offsets::proto::repository_tags::instance::WEARABLE,
            ),
        }
    }
}

unsafe fn read_item_display_name(item: *mut Il2CppObject, fallback_id: &str) -> String {
    unsafe {
        if let Ok(raw) = METHOD_OPERABLE_GET_SHORT_NAME.call0(item)
            && let Some(s) = read_il2cpp_string(raw as *mut RawIl2CppString)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        {
            return s;
        }
        if let Some(s) = read_string_field(
            item,
            offsets::proto::operable::instance::SHORT_NAME_OVERRIDE,
        ) {
            return s;
        }
        if let Some(s) = read_string_field(item, offsets::proto::operable::instance::SHORT_NAME) {
            return s;
        }
        if let Some(s) = read_string_field(item, offsets::proto::actor::instance::DISPLAY_NAME) {
            return s;
        }
        if let Some(s) = read_string_field(item, offsets::proto::actor::instance::NAME) {
            return s;
        }
        fallback_id.to_string()
    }
}

/// Result of a live Unity main-thread full item scan: persisted metadata + live template pointers.
pub struct CatalogScanResult {
    pub entries: Vec<CatalogEntry>,
    pub live_templates: HashMap<String, LiveItemTemplate>,
}

/// Scan all spawnable `Proto.Item` templates in memory (`Repository.prefabs`, `Proto.ItemKit`,
/// `CharacterTemplate.initialItemKits`, and `Resources.FindObjectsOfTypeAll<Proto.Item>()`) on the
/// Unity main thread and build the full item catalog plus live template lookup table.
///
/// # Safety
/// Must be called on the Unity main thread while `is_playing && !loading_scenes`.
pub unsafe fn scan_full_item_catalog() -> Result<CatalogScanResult, String> {
    unsafe {
        let repo_tags = read_repository()
            .map(|repo| read_repo_tags(repo))
            .unwrap_or(RepoTagPtrs {
                accessory: core::ptr::null_mut(),
                cloth: core::ptr::null_mut(),
                restraint: core::ptr::null_mut(),
                tool: core::ptr::null_mut(),
                container: core::ptr::null_mut(),
                weapon: core::ptr::null_mut(),
                wearable: core::ptr::null_mut(),
            });

        let templates = discover_live_item_templates();
        if templates.is_empty() {
            return Err("No spawnable Proto.Item templates discovered".to_string());
        }

        let mut raw_items = Vec::with_capacity(templates.len());
        let mut live_templates = HashMap::with_capacity(templates.len());

        for tmpl in templates {
            let item = tmpl.item_ptr as *mut Il2CppObject;
            let prefab_go = tmpl.go_ptr as *mut Il2CppObject;
            if !is_unity_object_alive(item) || !is_unity_object_alive(prefab_go) {
                continue;
            }

            let id = tmpl.id.clone();
            let display_name = read_item_display_name(item, &id);
            let displayed_on_screen =
                read_field::<u8>(item, offsets::proto::item::instance::DISPLAYED_ON_SCREEN) != 0;

            // Query ItemExtension components ONLY on the item's own GameObject (never GetComponentInChildren),
            // otherwise scene lockers/closets inherit Key/Restraint/Weapon components from items stored inside them.
            let restraint = GameObject::get_component_meta(prefab_go, types::proto::ITEM_RESTRAINT);
            let lock = GameObject::get_component_meta(prefab_go, types::proto::ITEM_LOCK);
            let key = GameObject::get_component_meta(prefab_go, types::proto::ITEM_KEY);
            let firearm = GameObject::get_component_meta(prefab_go, types::proto::ITEM_FIREARM);
            let bullet = GameObject::get_component_meta(prefab_go, types::proto::ITEM_BULLET);
            let melee = GameObject::get_component_meta(prefab_go, types::proto::ITEM_MELEE_WEAPON);
            let generator = GameObject::get_component_meta(prefab_go, types::proto::ITEM_GENERATOR);

            let capacity_raw: i32 = read_field(item, offsets::proto::item::instance::CAPACITY);
            let has_capacity = capacity_raw > 0 && capacity_raw < 0x7F80_0000;

            let category_token: *mut Il2CppObject =
                read_field(item, offsets::proto::actor::instance::CATEGORY);
            let category_token_name = read_unity_object_name(category_token);

            let mut sig = CategorySignals {
                has_restraint: restraint.is_some(),
                has_lock: lock.is_some(),
                has_key: key.is_some(),
                has_firearm: firearm.is_some(),
                has_bullet: bullet.is_some(),
                has_melee_weapon: melee.is_some(),
                has_generator: generator.is_some(),
                has_capacity,
                category_token_name,
                ..CategorySignals::default()
            };

            let tags_collection: *mut Il2CppObject =
                read_field(item, offsets::proto::persistent::instance::TAGS);
            let cached_tags_collection: *mut Il2CppObject =
                read_field(item, offsets::proto::item::instance::CACHED_TAGS);
            let mut all_tags = read_object_collection(tags_collection);
            all_tags.extend(read_object_collection(cached_tags_collection));
            for tag_ptr in all_tags {
                if tag_ptr.is_null() {
                    continue;
                }
                if !repo_tags.restraint.is_null() && tag_ptr == repo_tags.restraint {
                    sig.tag_restraint = true;
                }
                if !repo_tags.cloth.is_null() && tag_ptr == repo_tags.cloth {
                    sig.tag_cloth = true;
                }
                if !repo_tags.wearable.is_null() && tag_ptr == repo_tags.wearable {
                    sig.tag_wearable = true;
                }
                if !repo_tags.accessory.is_null() && tag_ptr == repo_tags.accessory {
                    sig.tag_accessory = true;
                }
                if !repo_tags.container.is_null() && tag_ptr == repo_tags.container {
                    sig.tag_container = true;
                }
                if !repo_tags.tool.is_null() && tag_ptr == repo_tags.tool {
                    sig.tag_tool = true;
                }
                if !repo_tags.weapon.is_null() && tag_ptr == repo_tags.weapon {
                    sig.tag_weapon = true;
                }
            }

            let lock_code =
                lock.and_then(|l| read_string_field(l, offsets::proto::item_lock::instance::CODE));
            let key_code =
                key.and_then(|k| read_string_field(k, offsets::proto::item_key::instance::CODE));

            let replace_item: *mut Il2CppObject = read_field(
                item,
                offsets::proto::item::instance::REPLACE_ON_OWNER_CHANGE,
            );
            let replace_on_owner_change = if is_unity_object_alive(replace_item) {
                let replace_go = Component::game_object(replace_item).unwrap_or(replace_item);
                read_item_canonical_id(replace_item, replace_go).or_else(|| {
                    read_unity_object_name(replace_item).map(|s| normalize_prefab_id(&s))
                })
            } else {
                None
            };

            let mut generated_prefabs = Vec::new();
            if let Some(gen_comp) = generator {
                // Proto.ItemGenerator.items (+0x48) is `List<Proto.Item>` (never GameObject).
                let gen_items_col: *mut Il2CppObject =
                    read_field(gen_comp, offsets::proto::item_generator::instance::ITEMS);
                for gen_item in read_object_collection(gen_items_col) {
                    if !is_unity_object_alive(gen_item) {
                        continue;
                    }
                    let gen_go = Component::game_object(gen_item).unwrap_or(gen_item);
                    let gen_name = read_item_canonical_id(gen_item, gen_go).or_else(|| {
                        read_unity_object_name(gen_item).map(|s| normalize_prefab_id(&s))
                    });
                    if let Some(name) = gen_name.filter(|s| !s.is_empty()) {
                        generated_prefabs.push(name);
                    }
                }
            }

            let source = CatalogSource::from(tmpl.source);
            live_templates.insert(id.to_ascii_lowercase(), tmpl);
            raw_items.push(RawCatalogItem {
                id,
                display_name,
                category: classify_item(&sig),
                displayed_on_screen,
                source,
                lock_code,
                key_code,
                replace_on_owner_change,
                generated_prefabs,
            });
        }

        Ok(CatalogScanResult {
            entries: build_catalog_entries(raw_items),
            live_templates,
        })
    }
}
