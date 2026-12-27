//! Spawn placement, save/load `InstantiatePrefab` fallback, and forced-visible catalog unit tests.

#![forbid(unsafe_code)]

use crate::catalog::{
    CATALOG_SCHEMA_VERSION, CatalogCache, CatalogEntry, CatalogSource, ItemCategory,
    RawCatalogItem, build_catalog_entries, is_forced_visible_id, merge_catalog_entries,
};
use crate::rvas::{LiveItemTemplate, TemplateSource};
use crate::spawn::{
    ITEM_LOCATION_CONTAINED, ITEM_LOCATION_HELD_BOTH_HANDS, ITEM_LOCATION_HELD_LEFT_HAND,
    ITEM_LOCATION_HELD_RIGHT_HAND, ITEM_LOCATION_MOBILE, ITEM_LOCATION_WORN, SpawnPlacementOutcome,
    canonical_item_lookup_key, format_spawn_status, is_held_item_location,
    needs_canonical_prefab_stamp, select_best_fallback_template,
    should_attempt_inventory_placement, verify_hand_placement,
};
use fots_modloader_sdk::raw::generated::offsets;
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
        LiveItemTemplate::new_for_test("armbinder", 0x100, TemplateSource::OwnedSceneInstance),
        LiveItemTemplate::new_for_test("armbinder", 0x200, TemplateSource::PrefabAsset),
        LiveItemTemplate::new_for_test("body_harness", 0x300, TemplateSource::LooseSceneInstance),
    ];
    let arm = select_best_fallback_template(&templates, "ARMBINDER (Clone)").unwrap();
    assert_eq!(arm.test_tag, 0x200);
    assert_eq!(arm.source, TemplateSource::PrefabAsset);
    let bh = select_best_fallback_template(&templates, "BodyHarness(Clone)").unwrap();
    assert_eq!(bh.id, "body_harness");
    assert!(select_best_fallback_template(&templates, "   ").is_none());
}

#[test]
fn hands_only_placement_verifies_held_location_and_rejects_worn_or_contained_fallback() {
    assert_eq!(offsets::proto::item::instance::CURRENT_LOCATION, 0x418);

    // Only HeldLeftHand (3), HeldRightHand (4), HeldBothHands (5) count as genuinely held.
    assert!(!is_held_item_location(ITEM_LOCATION_MOBILE));
    assert!(!is_held_item_location(ITEM_LOCATION_WORN));
    assert!(!is_held_item_location(ITEM_LOCATION_CONTAINED));
    assert!(is_held_item_location(ITEM_LOCATION_HELD_LEFT_HAND));
    assert!(is_held_item_location(ITEM_LOCATION_HELD_RIGHT_HAND));
    assert!(is_held_item_location(ITEM_LOCATION_HELD_BOTH_HANDS));

    // Right hand accepts HeldRightHand / HeldBothHands ONLY when hand operator holds the item.
    assert!(verify_hand_placement(
        true,
        true,
        ITEM_LOCATION_HELD_RIGHT_HAND
    ));
    assert!(verify_hand_placement(
        true,
        true,
        ITEM_LOCATION_HELD_BOTH_HANDS
    ));
    assert!(!verify_hand_placement(true, true, ITEM_LOCATION_WORN));
    assert!(!verify_hand_placement(true, true, ITEM_LOCATION_CONTAINED));
    assert!(!verify_hand_placement(
        true,
        true,
        ITEM_LOCATION_HELD_LEFT_HAND
    ));
    assert!(!verify_hand_placement(
        true,
        false,
        ITEM_LOCATION_HELD_RIGHT_HAND
    ));

    // Left hand accepts HeldLeftHand / HeldBothHands ONLY when hand operator holds the item.
    assert!(verify_hand_placement(
        false,
        true,
        ITEM_LOCATION_HELD_LEFT_HAND
    ));
    assert!(verify_hand_placement(
        false,
        true,
        ITEM_LOCATION_HELD_BOTH_HANDS
    ));
    assert!(!verify_hand_placement(false, true, ITEM_LOCATION_WORN));
    assert!(!verify_hand_placement(
        false,
        true,
        ITEM_LOCATION_HELD_RIGHT_HAND
    ));
    assert!(!verify_hand_placement(
        false,
        false,
        ITEM_LOCATION_HELD_LEFT_HAND
    ));

    assert!(should_attempt_inventory_placement(Some(
        ItemCategory::Tools
    )));
    assert!(!should_attempt_inventory_placement(Some(
        ItemCategory::Containers
    )));
    assert_eq!(
        format_spawn_status("zapper", SpawnPlacementOutcome::RightHand),
        "Spawned 'zapper' into right hand"
    );
    assert_eq!(
        format_spawn_status("zapper", SpawnPlacementOutcome::LeftHand),
        "Spawned 'zapper' into left hand"
    );
    assert_eq!(
        format_spawn_status("zapper", SpawnPlacementOutcome::WorldDrop),
        "Spawned 'zapper' in front of you"
    );
}
