//! Spawn placement, save/load `InstantiatePrefab` fallback, and forced-visible catalog unit tests.

use crate::catalog::{
    build_catalog_entries, is_forced_visible_id, merge_catalog_entries, CatalogCache, CatalogEntry,
    CatalogSource, ItemCategory, RawCatalogItem, CATALOG_SCHEMA_VERSION,
};
use crate::rvas::{LiveItemTemplate, TemplateSource};
use crate::spawn::{
    canonical_item_lookup_key, needs_canonical_prefab_stamp, select_best_fallback_template,
};
use std::time::{SystemTime, UNIX_EPOCH};

#[test]
fn needs_canonical_prefab_stamp_detects_missing_and_clone_polluted_names() {
    assert!(needs_canonical_prefab_stamp(None));
    assert!(needs_canonical_prefab_stamp(Some("")));
    assert!(needs_canonical_prefab_stamp(Some("   ")));
    assert!(needs_canonical_prefab_stamp(Some("BodyHarness(Clone)")));
    assert!(needs_canonical_prefab_stamp(Some("BodyHarness (Clone)")));
    assert!(needs_canonical_prefab_stamp(Some("body_harness(clone)")));
    assert!(!needs_canonical_prefab_stamp(Some("body_harness")));
    assert!(!needs_canonical_prefab_stamp(Some("ballgag")));
}

#[test]
fn forced_visible_devices_are_unhidden_in_build_merge_and_cache_load() {
    assert!(is_forced_visible_id("zapper"));
    assert!(is_forced_visible_id("ZAPPER"));
    assert!(is_forced_visible_id("egg1"));
    assert!(is_forced_visible_id("electro_nipple_clamps"));
    assert!(!is_forced_visible_id("hair_hidden"));

    let built = build_catalog_entries(vec![
        RawCatalogItem {
            id: "zapper".into(),
            display_name: "Zapper".into(),
            category: ItemCategory::Clothing,
            displayed_on_screen: false,
            source: CatalogSource::SceneInstance,
            ..RawCatalogItem::default()
        },
        RawCatalogItem {
            id: "hair_hidden".into(),
            display_name: "Hidden hair".into(),
            category: ItemCategory::Misc,
            displayed_on_screen: false,
            source: CatalogSource::SceneInstance,
            ..RawCatalogItem::default()
        },
    ]);
    assert!(
        built
            .iter()
            .find(|e| e.id == "zapper")
            .unwrap()
            .displayed_on_screen
    );
    assert!(
        !built
            .iter()
            .find(|e| e.id == "hair_hidden")
            .unwrap()
            .displayed_on_screen
    );

    // Existing persisted v3 catalog.json with zapper=false is normalized visible on load & merge.
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("fots_spawner_zapper_{stamp}"));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("catalog.json");
    std::fs::write(
        &path,
        format!(
            r#"{{"version":{CATALOG_SCHEMA_VERSION},"entries":[{{"id":"zapper","display_name":"Zapper","category":"Clothing","displayed_on_screen":false,"source":"SceneInstance"}},{{"id":"egg1","display_name":"Vibrating egg","category":"Clothing","displayed_on_screen":false,"source":"SceneInstance"}},{{"id":"hair_hidden","display_name":"Hidden hair","category":"Misc","displayed_on_screen":false,"source":"SceneInstance"}}]}}"#
        ),
    )
    .unwrap();

    let loaded = CatalogCache::load_from_path(&path).expect("load v3 cache");
    assert!(
        loaded
            .entries
            .iter()
            .find(|e| e.id == "zapper")
            .unwrap()
            .displayed_on_screen
    );
    assert!(
        loaded
            .entries
            .iter()
            .find(|e| e.id == "egg1")
            .unwrap()
            .displayed_on_screen
    );
    assert!(
        !loaded
            .entries
            .iter()
            .find(|e| e.id == "hair_hidden")
            .unwrap()
            .displayed_on_screen
    );

    let merged = merge_catalog_entries(
        vec![CatalogEntry {
            id: "electro_nipple_clamps".into(),
            display_name: "Electro nipple clamps".into(),
            category: ItemCategory::Misc,
            displayed_on_screen: false,
            source: CatalogSource::SceneInstance,
            lock_code: None,
            key_code: None,
            related_ids: Vec::new(),
        }],
        Vec::new(),
    );
    assert!(merged[0].displayed_on_screen);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn instantiate_prefab_fallback_normalizes_and_prefers_prefab_over_scene_instance() {
    assert_eq!(
        canonical_item_lookup_key("BodyHarness(Clone)"),
        "bodyharness"
    );
    assert_eq!(canonical_item_lookup_key("body_harness"), "bodyharness");

    let templates = vec![
        LiveItemTemplate {
            id: "armbinder".into(),
            item_ptr: 0x100,
            go_ptr: 0x101,
            source: TemplateSource::OwnedSceneInstance,
        },
        LiveItemTemplate {
            id: "armbinder".into(),
            item_ptr: 0x200,
            go_ptr: 0x201,
            source: TemplateSource::PrefabAsset,
        },
        LiveItemTemplate {
            id: "body_harness".into(),
            item_ptr: 0x300,
            go_ptr: 0x301,
            source: TemplateSource::LooseSceneInstance,
        },
    ];
    let arm = select_best_fallback_template(&templates, "ARMBINDER (Clone)").unwrap();
    assert_eq!(arm.item_ptr, 0x200);
    assert_eq!(arm.source, TemplateSource::PrefabAsset);
    let bh = select_best_fallback_template(&templates, "BodyHarness(Clone)").unwrap();
    assert_eq!(bh.id, "body_harness");
    assert!(select_best_fallback_template(&templates, "   ").is_none());
}
