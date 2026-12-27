//! Comprehensive offline unit test suite for `fots-spawner`.

use crate::__fots_plugin_abi::fots_plugin_info;
use crate::catalog::{
    CATALOG_SCHEMA_VERSION, CatalogCache, CatalogEntry, CatalogSource, CategorySignals,
    ItemCategory, RawCatalogItem, build_catalog_entries, classify_item, merge_catalog_entries,
};
use crate::icons::{
    CachedIcon, IconCache, MAX_ICON_ASPECT, MAX_RESOLVES_PER_FRAME, MIN_ICON_ASPECT,
    fit_icon_dimensions, is_placeholder_icon_name, unity_outer_uv_to_dx11_uv,
    unity_rect_to_dx11_uv,
};
use crate::plugin::SpawnerPlugin;
use crate::rvas::{
    RVA_ACTOR_GET_CATEGORY_SPRITE, RVA_CHARACTER_GET_ITEMS_ON_OPERATOR,
    RVA_COMPONENT_GET_GAME_OBJECT, RVA_GAME_MANAGER_INSTANTIATE_ITEM,
    RVA_GAME_MANAGER_INSTANTIATE_ITEM_GO, RVA_GAME_MANAGER_INSTANTIATE_PREFAB,
    RVA_GAME_OBJECT_GET_SCENE, RVA_GAME_OBJECT_SET_ACTIVE, RVA_ITEM_COPY, RVA_ITEM_DROP_AT,
    RVA_ITEM_FITS_INSIDE, RVA_ITEM_GET_CONTENTS, RVA_ITEM_GET_SPRITE, RVA_ITEM_IS_CHARACTER,
    RVA_ITEM_IS_CONTAINER, RVA_ITEM_SET_OWNER, RVA_OPERABLE_GET_SHORT_NAME,
    RVA_OPERABLE_GET_SPRITE, RVA_PERSISTENT_GET_PREFAB_NAME,
    RVA_RESOURCES_FIND_OBJECTS_OF_TYPE_ALL, RVA_RIGIDBODY_SET_ANGULAR_VELOCITY,
    RVA_RIGIDBODY_SET_COLLISION_DETECTION_MODE, RVA_RIGIDBODY_SET_IS_KINEMATIC,
    RVA_RIGIDBODY_SET_USE_GRAVITY, RVA_RIGIDBODY_SET_VELOCITY, RVA_SPRITE_GET_OUTER_UVS,
    RVA_SPRITE_GET_RECT, RVA_SPRITE_GET_TEXTURE, RVA_SPRITE_GET_TEXTURE_RECT,
    RVA_SPRITE_GET_TEXTURE_RECT_INTERNAL, RVA_TEXTURE_GET_HEIGHT, RVA_TEXTURE_GET_WIDTH,
    TemplateSource, UnityRect, UnityVec4, normalize_prefab_id,
};
use crate::search::query_catalog;
use crate::spawn::{
    RIGIDBODY_COLLISION_CONTINUOUS, SPAWN_DROP_DIST_UP, SPAWN_FORWARD_DISTANCE,
    SPAWN_VERTICAL_OFFSET, SpawnPlacementOutcome, compute_spawn_position, format_spawn_status,
    should_attempt_inventory_placement,
};
use crate::ui::{
    GRID_COLUMNS, ICON_SIZE, ITEMS_PER_PAGE, SpawnerUiState, draw_spawner_tab_inner,
    format_card_subtitle, truncate_cell_text,
};
use core::ffi::{CStr, c_char, c_void};
use fots_modloader_sdk::prelude::{NativeTexture, Plugin, Ui, Vector3};
use fots_modloader_sdk::raw::fots_modloader_abi::{
    FOTS_ABI_VERSION, PLUGIN_FLAG_RUNTIME_INIT, UiApi, UiChildFn, UiColumnFn,
};
use fots_modloader_sdk::raw::generated::rvas as sdk_rvas;
use std::time::{SystemTime, UNIX_EPOCH};

#[test]
fn plugin_info_metadata_and_load_order_match_spec() {
    assert_eq!(SpawnerPlugin::META.name, "spawner");
    assert_eq!(SpawnerPlugin::META.version, "0.1.0");
    assert_eq!(SpawnerPlugin::META.load_order, 20);
    assert_eq!(SpawnerPlugin::META.ui_tab, Some("Spawner"));
    const { assert!(SpawnerPlugin::META.runtime_init) };
    const { assert!(!SpawnerPlugin::META.early_init) };

    let ptr = fots_plugin_info();
    assert!(!ptr.is_null());
    let info = unsafe { *ptr };
    assert_eq!(info.abi_version, FOTS_ABI_VERSION);
    assert_eq!(info.flags, PLUGIN_FLAG_RUNTIME_INIT);
    assert_eq!(info.load_order, 20);
    let name = unsafe { CStr::from_ptr(info.name) }.to_str().unwrap();
    let version = unsafe { CStr::from_ptr(info.version) }.to_str().unwrap();
    assert_eq!(name, "spawner");
    assert_eq!(version, "0.1.0");
}

#[test]
fn verified_non_icf_rvas_match_re_specification() {
    assert_eq!(RVA_GAME_MANAGER_INSTANTIATE_ITEM, 0x83DF20);
    const { assert!(!sdk_rvas::proto::game_manager::INSTANTIATE_ITEM_A2.icf_shared) };
    assert_eq!(RVA_GAME_MANAGER_INSTANTIATE_ITEM_GO, 0x83DF70);
    const { assert!(!sdk_rvas::proto::game_manager::INSTANTIATE_ITEM_A2_2.icf_shared) };
    assert_eq!(RVA_GAME_MANAGER_INSTANTIATE_PREFAB, 0x83E070);
    const { assert!(!sdk_rvas::proto::game_manager::INSTANTIATE_PREFAB.icf_shared) };
    assert_eq!(RVA_ITEM_COPY, 0x7E0FD0);
    const { assert!(!sdk_rvas::proto::item::COPY.icf_shared) };
    assert_eq!(RVA_ITEM_DROP_AT, 0x7E16C0);
    const { assert!(!sdk_rvas::proto::item::DROP_AT.icf_shared) };
    assert_eq!(RVA_ITEM_GET_CONTENTS, 0x7E5740);
    const { assert!(!sdk_rvas::proto::item::GET_CONTENTS.icf_shared) };
    assert_eq!(RVA_ITEM_IS_CONTAINER, 0x7E8930);
    const { assert!(!sdk_rvas::proto::item::IS_CONTAINER.icf_shared) };
    assert_eq!(RVA_ITEM_FITS_INSIDE, 0x7E3FD0);
    const { assert!(!sdk_rvas::proto::item::FITS_INSIDE.icf_shared) };
    assert_eq!(RVA_ITEM_SET_OWNER, 0x7F16F0);
    const { assert!(!sdk_rvas::proto::item::SET_OWNER.icf_shared) };
    assert_eq!(RVA_CHARACTER_GET_ITEMS_ON_OPERATOR, 0x733120);
    const { assert!(!sdk_rvas::proto::character::GET_ITEMS_ON_OPERATOR.icf_shared) };
    assert_eq!(
        fots_modloader_sdk::generated::offsets::proto::character::instance::OP_LEFT_HAND,
        0xA60
    );
    assert_eq!(
        fots_modloader_sdk::generated::offsets::proto::character::instance::OP_RIGHT_HAND,
        0xA68
    );
    assert_eq!(RVA_ITEM_IS_CHARACTER, 0x7E8800);
    const { assert!(!sdk_rvas::proto::item::IS_CHARACTER.icf_shared) };
    assert_eq!(RVA_PERSISTENT_GET_PREFAB_NAME, 0x8945C0);
    const { assert!(!sdk_rvas::proto::persistent::GET_PREFAB_NAME.icf_shared) };
    assert_eq!(RVA_OPERABLE_GET_SHORT_NAME, 0x87B920);
    const { assert!(!sdk_rvas::proto::operable::GET_SHORT_NAME.icf_shared) };
    assert_eq!(RVA_ITEM_GET_SPRITE, 0x7F5C50);
    const { assert!(!sdk_rvas::proto::item::GET_SPRITE.icf_shared) };
    assert_eq!(RVA_OPERABLE_GET_SPRITE, 0x87BA50);
    const { assert!(!sdk_rvas::proto::operable::GET_SPRITE.icf_shared) };
    assert_eq!(RVA_ACTOR_GET_CATEGORY_SPRITE, 0x6C6BB0);
    const { assert!(!sdk_rvas::proto::actor::GET_CATEGORY_SPRITE.icf_shared) };
    assert_eq!(RVA_COMPONENT_GET_GAME_OBJECT, 0x2B1EA60);
    const { assert!(!sdk_rvas::unity_engine::component::GET_GAME_OBJECT.icf_shared) };
    assert_eq!(RVA_GAME_OBJECT_GET_SCENE, 0x2B21D40);
    const { assert!(!sdk_rvas::unity_engine::game_object::GET_SCENE.icf_shared) };
    assert_eq!(RVA_GAME_OBJECT_SET_ACTIVE, 0x2B21770);
    const { assert!(!sdk_rvas::unity_engine::game_object::SET_ACTIVE.icf_shared) };
    assert_eq!(RVA_RESOURCES_FIND_OBJECTS_OF_TYPE_ALL, 0x2B2B1A0);
    assert_eq!(RVA_SPRITE_GET_TEXTURE, 0x2B2F210);
    assert_eq!(RVA_SPRITE_GET_OUTER_UVS, 0x2B2EB50);
    assert_eq!(RVA_SPRITE_GET_TEXTURE_RECT_INTERNAL, 0x2B2ED50);
    assert_eq!(RVA_SPRITE_GET_TEXTURE_RECT, 0x2B2F140);
    assert_eq!(RVA_SPRITE_GET_RECT, 0x2B2F0F0);
    assert_eq!(RVA_TEXTURE_GET_WIDTH, 0x2B08820);
    assert_eq!(RVA_TEXTURE_GET_HEIGHT, 0x2B087E0);
    assert_eq!(RVA_RIGIDBODY_SET_COLLISION_DETECTION_MODE, 0x2B9E880);
    const {
        assert!(!sdk_rvas::unity_engine::rigidbody::SET_COLLISION_DETECTION_MODE.icf_shared);
    }
    assert_eq!(RVA_RIGIDBODY_SET_IS_KINEMATIC, 0x2B9EAD0);
    const { assert!(!sdk_rvas::unity_engine::rigidbody::SET_IS_KINEMATIC.icf_shared) };
    assert_eq!(RVA_RIGIDBODY_SET_USE_GRAVITY, 0x2B9ED90);
    const { assert!(!sdk_rvas::unity_engine::rigidbody::SET_USE_GRAVITY.icf_shared) };
    assert_eq!(RVA_RIGIDBODY_SET_VELOCITY, 0x2B9EE30);
    const { assert!(!sdk_rvas::unity_engine::rigidbody::SET_VELOCITY.icf_shared) };
    assert_eq!(RVA_RIGIDBODY_SET_ANGULAR_VELOCITY, 0x2B9E790);
    const { assert!(!sdk_rvas::unity_engine::rigidbody::SET_ANGULAR_VELOCITY.icf_shared) };
}

#[test]
fn category_classifier_prioritizes_components_and_tags() {
    assert_eq!(
        classify_item(&CategorySignals {
            has_key: true,
            ..CategorySignals::default()
        }),
        ItemCategory::Keys
    );
    assert_eq!(
        classify_item(&CategorySignals {
            has_restraint: true,
            tag_wearable: true,
            ..CategorySignals::default()
        }),
        ItemCategory::Restraints
    );
    assert_eq!(
        classify_item(&CategorySignals {
            has_firearm: true,
            ..CategorySignals::default()
        }),
        ItemCategory::Weapons
    );
    assert_eq!(
        classify_item(&CategorySignals {
            has_capacity: true,
            ..CategorySignals::default()
        }),
        ItemCategory::Containers
    );
    assert_eq!(
        classify_item(&CategorySignals {
            tag_cloth: true,
            ..CategorySignals::default()
        }),
        ItemCategory::Clothing
    );
    // Clothing with pocket/stash capacity (e.g. AM Booties, Ava boots, Boxers, jackets) must stay Clothing.
    assert_eq!(
        classify_item(&CategorySignals {
            tag_cloth: true,
            has_capacity: true,
            ..CategorySignals::default()
        }),
        ItemCategory::Clothing
    );
    // Wearable belt with melee slap component must stay Clothing, while non-clothing crops remain Weapons.
    assert_eq!(
        classify_item(&CategorySignals {
            tag_wearable: true,
            has_melee_weapon: true,
            ..CategorySignals::default()
        }),
        ItemCategory::Clothing
    );
    assert_eq!(
        classify_item(&CategorySignals {
            has_melee_weapon: true,
            ..CategorySignals::default()
        }),
        ItemCategory::Weapons
    );
    // Locked container (e.g. tall locker / closet with ItemLock) must stay Containers, not Restraints.
    assert_eq!(
        classify_item(&CategorySignals {
            has_capacity: true,
            has_lock: true,
            ..CategorySignals::default()
        }),
        ItemCategory::Containers
    );
    assert_eq!(
        classify_item(&CategorySignals {
            has_generator: true,
            ..CategorySignals::default()
        }),
        ItemCategory::Tools
    );
    assert_eq!(
        classify_item(&CategorySignals::default()),
        ItemCategory::Misc
    );
}

#[test]
fn catalog_graph_builds_bidirectional_links_across_all_rules() {
    let entries = build_catalog_entries(vec![
        RawCatalogItem {
            id: "handcuffs_police".into(),
            display_name: "Police handcuffs".into(),
            category: ItemCategory::Restraints,
            displayed_on_screen: true,
            lock_code: Some("PoliceCuffs".into()),
            ..RawCatalogItem::default()
        },
        RawCatalogItem {
            id: "key_police_cuffs".into(),
            display_name: "Key Police handcuffs".into(),
            category: ItemCategory::Keys,
            displayed_on_screen: true,
            key_code: Some("policecuffs".into()),
            ..RawCatalogItem::default()
        },
        RawCatalogItem {
            id: "collar_unrigged".into(),
            display_name: "Steel collar".into(),
            category: ItemCategory::Restraints,
            displayed_on_screen: true,
            replace_on_owner_change: Some("collar_rigged".into()),
            ..RawCatalogItem::default()
        },
        RawCatalogItem {
            id: "collar_rigged".into(),
            display_name: "Steel collar (worn)".into(),
            category: ItemCategory::Restraints,
            displayed_on_screen: true,
            ..RawCatalogItem::default()
        },
        RawCatalogItem {
            id: "tape_roll".into(),
            display_name: "Duct tape roll".into(),
            category: ItemCategory::Tools,
            displayed_on_screen: true,
            generated_prefabs: vec!["tape_strip".into()],
            ..RawCatalogItem::default()
        },
        RawCatalogItem {
            id: "tape_strip".into(),
            display_name: "Duct tape strip".into(),
            category: ItemCategory::Restraints,
            displayed_on_screen: true,
            ..RawCatalogItem::default()
        },
        RawCatalogItem {
            id: "handcuffs_kate".into(),
            display_name: "Kate cuffs".into(),
            category: ItemCategory::Restraints,
            displayed_on_screen: true,
            ..RawCatalogItem::default()
        },
        RawCatalogItem {
            id: "key_handcuffs_kate".into(),
            display_name: "Kate key".into(),
            category: ItemCategory::Keys,
            displayed_on_screen: true,
            ..RawCatalogItem::default()
        },
    ]);

    let find = |id: &str| entries.iter().find(|e| e.id == id).unwrap();
    // 1. Case-insensitive Lock <-> Key code.
    assert!(
        find("handcuffs_police")
            .related_ids
            .contains(&"key_police_cuffs".to_string())
    );
    assert!(
        find("key_police_cuffs")
            .related_ids
            .contains(&"handcuffs_police".to_string())
    );
    // 2. replaceOnOwnerChange bidirectional.
    assert!(
        find("collar_unrigged")
            .related_ids
            .contains(&"collar_rigged".to_string())
    );
    assert!(
        find("collar_rigged")
            .related_ids
            .contains(&"collar_unrigged".to_string())
    );
    // 3. ItemGenerator.items bidirectional.
    assert!(
        find("tape_roll")
            .related_ids
            .contains(&"tape_strip".to_string())
    );
    assert!(
        find("tape_strip")
            .related_ids
            .contains(&"tape_roll".to_string())
    );
    // 4. Token-stem fallback bidirectional.
    assert!(
        find("handcuffs_kate")
            .related_ids
            .contains(&"key_handcuffs_kate".to_string())
    );
    assert!(
        find("key_handcuffs_kate")
            .related_ids
            .contains(&"handcuffs_kate".to_string())
    );
}

#[test]
fn catalog_json_cache_roundtrips_cleanly() {
    let entries = build_catalog_entries(vec![
        RawCatalogItem {
            id: "handcuffs_police".into(),
            display_name: "Police handcuffs".into(),
            category: ItemCategory::Restraints,
            displayed_on_screen: true,
            lock_code: Some("p01".into()),
            ..RawCatalogItem::default()
        },
        RawCatalogItem {
            id: "key_police".into(),
            display_name: "Key Police handcuffs".into(),
            category: ItemCategory::Keys,
            displayed_on_screen: true,
            key_code: Some("P01".into()),
            ..RawCatalogItem::default()
        },
    ]);
    let cache = CatalogCache::new(entries);
    assert_eq!(cache.version, CATALOG_SCHEMA_VERSION);

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("fots_spawner_test_{stamp}"));
    let path = dir.join("catalog.json");

    cache.save_to_path(&path).expect("save catalog.json");
    let loaded = CatalogCache::load_from_path(&path).expect("load catalog.json");
    assert_eq!(loaded, cache);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn search_ranks_matches_and_emits_deduplicated_sibling_cards() {
    let entries = build_catalog_entries(vec![
        RawCatalogItem {
            id: "handcuffs_police".into(),
            display_name: "Police handcuffs".into(),
            category: ItemCategory::Restraints,
            displayed_on_screen: true,
            lock_code: Some("cuff_p".into()),
            ..RawCatalogItem::default()
        },
        RawCatalogItem {
            id: "key_police".into(),
            display_name: "Key Police".into(),
            category: ItemCategory::Keys,
            displayed_on_screen: true,
            key_code: Some("cuff_p".into()),
            ..RawCatalogItem::default()
        },
        RawCatalogItem {
            id: "handcuffs".into(),
            display_name: "Handcuffs".into(),
            category: ItemCategory::Restraints,
            displayed_on_screen: true,
            ..RawCatalogItem::default()
        },
        RawCatalogItem {
            id: "hair_hidden".into(),
            display_name: "Hidden handcuffs hair".into(),
            category: ItemCategory::Misc,
            displayed_on_screen: false,
            ..RawCatalogItem::default()
        },
    ]);

    // Searching "handcuffs": exact "Handcuffs" ranks first; "Police handcuffs" immediately followed
    // by its sibling "Key Police" without duplicates; hidden item excluded when show_hidden=false.
    let hits = query_catalog(&entries, "handcuffs", ItemCategory::All, false);
    let ids: Vec<&str> = hits.iter().map(|h| h.entry.id.as_str()).collect();
    assert_eq!(ids, vec!["handcuffs", "handcuffs_police", "key_police"]);
    assert!(!hits[0].is_related_sibling);
    assert!(!hits[1].is_related_sibling);
    assert!(hits[2].is_related_sibling);

    // Reverse search ("key"): "Key Police" is immediately followed by "Police handcuffs".
    let rev = query_catalog(&entries, "key", ItemCategory::All, false);
    let rev_ids: Vec<&str> = rev.iter().map(|h| h.entry.id.as_str()).collect();
    assert_eq!(rev_ids, vec!["key_police", "handcuffs_police"]);
    assert!(!rev[0].is_related_sibling);
    assert!(rev[1].is_related_sibling);

    // Hidden items appear when show_hidden=true.
    let with_hidden = query_catalog(&entries, "handcuffs", ItemCategory::All, true);
    assert!(with_hidden.iter().any(|h| h.entry.id == "hair_hidden"));
}

#[test]
fn unity_bottom_left_rect_converts_to_dx11_top_left_uv() {
    // Unity D3D11 Texture2D stores row 0 at the bottom (v=0) and row H-1 at the top (v=1).
    // Texture 512x256, sprite rect at Unity bottom-left (x=64, y=32, w=128, h=64):
    //   u_min = 64/512 = 0.125, u_max = 192/512 = 0.375
    //   v_min (bottom of sprite) = 32/256 = 0.125, v_max (top of sprite) = 96/256 = 0.375
    // egui quad top gets v0 = v_max = 0.375, quad bottom gets v1 = v_min = 0.125 (right-side up!).
    let uv = unity_rect_to_dx11_uv(
        UnityRect {
            x: 64.0,
            y: 32.0,
            width: 128.0,
            height: 64.0,
        },
        512,
        256,
    );
    assert!((uv[0] - 0.125).abs() < 1e-6);
    assert!((uv[1] - 0.375).abs() < 1e-6);
    assert!((uv[2] - 0.375).abs() < 1e-6);
    assert!((uv[3] - 0.125).abs() < 1e-6);

    // Sprite::GetOuterUVs() maps (u_min, v_min, u_max, v_max) -> [u_min, v_max, u_max, v_min].
    let outer = unity_outer_uv_to_dx11_uv(UnityVec4 {
        x: 0.25,
        y: 0.10,
        z: 0.50,
        w: 0.35,
    })
    .expect("valid outer UVs");
    assert!((outer[0] - 0.25).abs() < 1e-6);
    assert!((outer[1] - 0.35).abs() < 1e-6);
    assert!((outer[2] - 0.50).abs() < 1e-6);
    assert!((outer[3] - 0.10).abs() < 1e-6);
    assert!(unity_outer_uv_to_dx11_uv(UnityVec4::default()).is_none());

    // Degenerate dimensions safely return flipped full-quad UV (v0=1 top, v1=0 bottom).
    assert_eq!(
        unity_rect_to_dx11_uv(UnityRect::default(), 0, 256),
        [0.0, 1.0, 1.0, 0.0]
    );

    // Built-in solid-white UI placeholder names are rejected cleanly.
    assert!(is_placeholder_icon_name("UnityWhite"));
    assert!(is_placeholder_icon_name("UISprite"));
    assert!(is_placeholder_icon_name("Background"));
    assert!(is_placeholder_icon_name("Square"));
    assert!(is_placeholder_icon_name("Filled Square"));
    assert!(is_placeholder_icon_name("Placeholder"));
    assert!(is_placeholder_icon_name("Blank"));
    assert!(!is_placeholder_icon_name("icon_ava_boots"));
}

#[test]
fn spawn_position_places_item_in_front_and_above_player() {
    assert!((SPAWN_VERTICAL_OFFSET - 0.85).abs() < 1e-6);
    assert!((SPAWN_DROP_DIST_UP - 0.15).abs() < 1e-6);
    assert_eq!(RIGIDBODY_COLLISION_CONTINUOUS, 1);
    assert!(!should_attempt_inventory_placement(Some(
        ItemCategory::Containers
    )));
    assert!(should_attempt_inventory_placement(Some(
        ItemCategory::Restraints
    )));
    assert!(should_attempt_inventory_placement(Some(
        ItemCategory::Clothing
    )));
    assert!(should_attempt_inventory_placement(None));
    assert_eq!(
        format_spawn_status("ballgag", SpawnPlacementOutcome::PocketOrBag),
        "Spawned 'ballgag' into pocket/bag"
    );
    assert_eq!(
        format_spawn_status("ballgag", SpawnPlacementOutcome::Inventory),
        "Spawned 'ballgag' into inventory"
    );
    assert_eq!(
        format_spawn_status("ballgag", SpawnPlacementOutcome::RightHand),
        "Spawned 'ballgag' into right hand"
    );
    assert_eq!(
        format_spawn_status("ballgag", SpawnPlacementOutcome::LeftHand),
        "Spawned 'ballgag' into left hand"
    );
    assert_eq!(
        format_spawn_status("locker", SpawnPlacementOutcome::WorldDrop),
        "Spawned 'locker' in front of you"
    );

    let pos = Vector3 {
        x: 10.0,
        y: 2.0,
        z: -5.0,
    };
    let fwd = Vector3 {
        x: 0.0,
        y: 0.0,
        z: 2.0,
    };
    let target = compute_spawn_position(pos, fwd);
    assert!((target.x - 10.0).abs() < 1e-5);
    assert!((target.y - (2.0 + SPAWN_VERTICAL_OFFSET)).abs() < 1e-5);
    assert!((target.z - (-5.0 + SPAWN_FORWARD_DISTANCE)).abs() < 1e-5);

    // Zero forward vector falls back safely to +Z.
    let fallback = compute_spawn_position(pos, Vector3::default());
    assert!((fallback.z - (-5.0 + SPAWN_FORWARD_DISTANCE)).abs() < 1e-5);
}

#[test]
fn icon_cache_enqueues_once_and_never_retries_missing() {
    let mut cache = IconCache::default();
    assert_eq!(cache.request_or_get("a"), None);
    assert_eq!(cache.pending_count(), 1);
    assert_eq!(cache.request_or_get("a"), None);
    assert_eq!(cache.pending_count(), 1);

    let icon = CachedIcon {
        texture: unsafe {
            NativeTexture::from_raw_srv(0x1234 as *mut c_void, [0.0, 0.0, 0.5, 0.5]).unwrap()
        },
        aspect: 1.0,
    };
    cache.insert_ready_for_test("a", icon);
    assert_eq!(cache.request_or_get("a"), Some(icon));

    cache.insert_missing_for_test("b");
    assert_eq!(cache.request_or_get("b"), None);
    assert_eq!(cache.pending_count(), 1);

    cache.clear();
    assert_eq!(cache.pending_count(), 0);
}

#[test]
fn spawner_tab_renders_paginated_cards_icons_and_actions_via_mock_ui_api() {
    #[derive(Default)]
    struct MockUi {
        labels: Vec<String>,
        buttons: Vec<String>,
        tabs: Vec<(String, bool)>,
        textures: Vec<(usize, f32, f32, [f32; 4])>,
        grid_rows: Vec<usize>,
        cards_drawn: usize,
        click_button_index: Option<(String, usize)>,
        click_tab: Option<String>,
        button_counts: std::collections::HashMap<String, usize>,
    }

    unsafe fn cstr(p: *const c_char) -> String {
        unsafe {
            if p.is_null() {
                String::new()
            } else {
                CStr::from_ptr(p).to_string_lossy().into_owned()
            }
        }
    }

    unsafe extern "C" fn m_heading(ui: *mut c_void, text: *const c_char) {
        unsafe {
            (*(ui as *mut MockUi)).labels.push(cstr(text));
        }
    }
    unsafe extern "C" fn m_label(ui: *mut c_void, text: *const c_char) {
        unsafe {
            (*(ui as *mut MockUi)).labels.push(cstr(text));
        }
    }
    unsafe extern "C" fn m_colored_label(
        ui: *mut c_void,
        _r: u8,
        _g: u8,
        _b: u8,
        text: *const c_char,
    ) {
        unsafe {
            (*(ui as *mut MockUi)).labels.push(cstr(text));
        }
    }
    unsafe extern "C" fn m_separator(_ui: *mut c_void) {}
    unsafe extern "C" fn m_button(ui: *mut c_void, text: *const c_char) -> u8 {
        unsafe {
            let st = &mut *(ui as *mut MockUi);
            let s = cstr(text);
            let idx = *st.button_counts.entry(s.clone()).or_insert(0);
            *st.button_counts.get_mut(&s).unwrap() += 1;
            st.buttons.push(s.clone());
            u8::from(st.click_button_index.as_ref() == Some(&(s, idx)))
        }
    }
    unsafe extern "C" fn m_checkbox(_ui: *mut c_void, _text: *const c_char, _v: *mut u8) -> u8 {
        0
    }
    unsafe extern "C" fn m_slider_f32(
        _ui: *mut c_void,
        _l: *const c_char,
        _v: *mut f32,
        _min: f32,
        _max: f32,
    ) -> u8 {
        0
    }
    unsafe extern "C" fn m_slider_i32(
        _ui: *mut c_void,
        _l: *const c_char,
        _v: *mut i32,
        _min: i32,
        _max: i32,
    ) -> u8 {
        0
    }
    unsafe extern "C" fn m_text_input(
        _ui: *mut c_void,
        _l: *const c_char,
        _buf: *mut u8,
        _cap: usize,
        _len: *mut usize,
    ) -> u8 {
        0
    }
    unsafe extern "C" fn m_sparkline(
        _ui: *mut c_void,
        _s: *const f32,
        _c: usize,
        _m: f32,
        _h: f32,
    ) {
    }
    unsafe extern "C" fn m_progress_bar(_ui: *mut c_void, _f: f32, _t: *const c_char) {}
    unsafe extern "C" fn m_horizontal(ui: *mut c_void, cb: UiChildFn, ud: *mut c_void) {
        unsafe {
            cb(ui, &MOCK_UI_API as *const UiApi, ud);
        }
    }
    unsafe extern "C" fn m_collapsing(
        ui: *mut c_void,
        _t: *const c_char,
        _d: u8,
        cb: UiChildFn,
        ud: *mut c_void,
    ) {
        unsafe {
            cb(ui, &MOCK_UI_API as *const UiApi, ud);
        }
    }
    unsafe extern "C" fn m_zero_f32() -> f32 {
        0.0
    }
    unsafe extern "C" fn m_selectable_tab(
        ui: *mut c_void,
        text: *const c_char,
        selected: u8,
    ) -> u8 {
        unsafe {
            let st = &mut *(ui as *mut MockUi);
            let s = cstr(text);
            let clicked = st.click_tab.as_deref() == Some(s.as_str());
            st.tabs.push((s, selected != 0));
            u8::from(clicked)
        }
    }
    unsafe extern "C" fn m_combo_box(
        _ui: *mut c_void,
        _l: *const c_char,
        _i: *const *const c_char,
        _c: usize,
        _s: *mut usize,
    ) -> u8 {
        0
    }
    unsafe extern "C" fn m_draw_native_texture(
        ui: *mut c_void,
        srv_ptr: *mut c_void,
        w: f32,
        h: f32,
        u0: f32,
        v0: f32,
        u1: f32,
        v1: f32,
    ) {
        unsafe {
            (*(ui as *mut MockUi))
                .textures
                .push((srv_ptr as usize, w, h, [u0, v0, u1, v1]));
        }
    }
    unsafe extern "C" fn m_columns(ui: *mut c_void, count: usize, cb: UiColumnFn, ud: *mut c_void) {
        unsafe {
            (*(ui as *mut MockUi)).grid_rows.push(count);
            for col in 0..count {
                cb(ui, &MOCK_UI_API as *const UiApi, col, ud);
            }
        }
    }
    unsafe extern "C" fn m_card_begin(ui: *mut c_void, cb: UiChildFn, ud: *mut c_void) {
        unsafe {
            (*(ui as *mut MockUi)).cards_drawn += 1;
            cb(ui, &MOCK_UI_API as *const UiApi, ud);
        }
    }

    static MOCK_UI_API: UiApi = UiApi {
        heading: m_heading,
        label: m_label,
        colored_label: m_colored_label,
        separator: m_separator,
        button: m_button,
        checkbox: m_checkbox,
        slider_f32: m_slider_f32,
        slider_i32: m_slider_i32,
        text_input: m_text_input,
        sparkline: m_sparkline,
        progress_bar: m_progress_bar,
        horizontal_begin: m_horizontal,
        collapsing: m_collapsing,
        gpu_frame_ms: m_zero_f32,
        present_frame_ms: m_zero_f32,
        selectable_tab: m_selectable_tab,
        combo_box: m_combo_box,
        draw_native_texture: m_draw_native_texture,
        columns: m_columns,
        card_begin: m_card_begin,
    };

    // Build ITEMS_PER_PAGE + 6 entries to verify pagination caps lazy icon requests to ITEMS_PER_PAGE.
    let total_entries = ITEMS_PER_PAGE + 6;
    let entries: Vec<CatalogEntry> = (0..total_entries)
        .map(|i| CatalogEntry {
            id: format!("item_{i:02}"),
            display_name: format!("Item {i:02}"),
            category: if i % 2 == 0 {
                ItemCategory::Restraints
            } else {
                ItemCategory::Keys
            },
            displayed_on_screen: true,
            source: CatalogSource::Repository,
            lock_code: None,
            key_code: None,
            related_ids: Vec::new(),
        })
        .collect();

    let mut ui_state = SpawnerUiState::default();
    let mut requested_icons = Vec::new();
    let mut mock = MockUi {
        click_button_index: Some(("Spawn".to_string(), 0)),
        ..MockUi::default()
    };

    let actions = {
        let mut ui = unsafe { Ui::from_raw((&mut mock as *mut MockUi).cast(), &MOCK_UI_API) };
        draw_spawner_tab_inner(&mut ui, &mut ui_state, &entries, true, |id| {
            requested_icons.push(id.to_string());
            // Use tall boot aspect (0.5) on item_00 to verify aspect preservation.
            let aspect = if id == "item_00" { 0.5 } else { 1.0 };
            Some(CachedIcon {
                texture: unsafe {
                    NativeTexture::from_raw_srv(0xDEAD as *mut c_void, [0.1, 0.2, 0.8, 0.9])
                        .unwrap()
                },
                aspect,
            })
        })
    };

    assert_eq!(requested_icons.len(), ITEMS_PER_PAGE);
    assert_eq!(
        mock.grid_rows,
        vec![GRID_COLUMNS; ITEMS_PER_PAGE / GRID_COLUMNS]
    );
    assert_eq!(mock.cards_drawn, ITEMS_PER_PAGE);
    assert_eq!(mock.textures.len(), ITEMS_PER_PAGE);
    assert_eq!(
        mock.textures[0],
        (0xDEAD, ICON_SIZE * 0.5, ICON_SIZE, [0.1, 0.2, 0.8, 0.9])
    );
    assert_eq!(
        mock.textures[1],
        (0xDEAD, ICON_SIZE, ICON_SIZE, [0.1, 0.2, 0.8, 0.9])
    );
    assert_eq!(actions.spawn_ids, vec!["item_00".to_string()]);
    assert!(!actions.request_refresh);
    assert!(mock.tabs.iter().any(|(t, sel)| t == "All" && *sel));
    assert!(mock.tabs.iter().any(|(t, sel)| t == "Restraints" && !*sel));
    assert!(mock.buttons.iter().any(|b| b == "Next"));
    // Unfiltered "All" tab shows clean category label subtitle, never raw prefab IDs like "item_00".
    assert!(mock.labels.iter().any(|l| l == "Restraints"));
    assert!(!mock.labels.iter().any(|l| l.contains("item_00")));

    // Page 2 has 6 remaining items -> 2 rows of 4 columns (row 0 = 4 cards, row 1 = 2 cards + 2 empty cells).
    ui_state.page = 1;
    let mut mock_page2 = MockUi {
        click_button_index: Some(("Spawn".to_string(), 5)),
        ..MockUi::default()
    };
    let actions_p2 = {
        let mut ui = unsafe { Ui::from_raw((&mut mock_page2 as *mut MockUi).cast(), &MOCK_UI_API) };
        draw_spawner_tab_inner(&mut ui, &mut ui_state, &entries, true, |_| None)
    };
    assert_eq!(mock_page2.grid_rows, vec![GRID_COLUMNS, GRID_COLUMNS]);
    assert_eq!(mock_page2.cards_drawn, 6);
    assert_eq!(
        mock_page2.textures[0],
        (0, ICON_SIZE, ICON_SIZE, [0.0, 0.0, 1.0, 1.0])
    );
    assert_eq!(
        actions_p2.spawn_ids,
        vec![format!("item_{:02}", total_entries - 1)]
    );

    // Filtered category tab omits redundant per-card category subtitles.
    ui_state.selected_category = ItemCategory::Restraints;
    ui_state.page = 0;
    let mut mock_filtered = MockUi::default();
    {
        let mut ui =
            unsafe { Ui::from_raw((&mut mock_filtered as *mut MockUi).cast(), &MOCK_UI_API) };
        let _ = draw_spawner_tab_inner(&mut ui, &mut ui_state, &entries, true, |_| None);
    }
    assert!(!mock_filtered.labels.iter().any(|l| l == "Restraints"));
}

#[test]
fn truncate_cell_text_handles_ascii_and_cyrillic_boundaries_safely() {
    assert_eq!(truncate_cell_text("Short", 10), "Short");
    assert_eq!(
        truncate_cell_text("Restrained Elegance collar", 15),
        "Restrained E..."
    );
    assert_eq!(
        truncate_cell_text("Наручники охранника длинное название", 12),
        "Наручники..."
    );
    assert_eq!(truncate_cell_text("abc", 3), "abc");
    assert_eq!(truncate_cell_text("abcd", 3), "...");
    assert_eq!(truncate_cell_text("abcd", 0), "");
}

#[test]
fn stale_v1_catalog_cache_is_rejected_to_force_full_rebuild() {
    assert_eq!(CATALOG_SCHEMA_VERSION, 3);

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("fots_spawner_v1_reject_{stamp}"));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("catalog.json");
    std::fs::write(
        &path,
        r#"{"version":1,"entries":[{"id":"handcuffs","display_name":"Police handcuffs","category":"Restraints","displayed_on_screen":true}]}"#,
    )
    .unwrap();

    let err = CatalogCache::load_from_path(&path).unwrap_err();
    assert!(
        err.contains("unsupported catalog version 1"),
        "expected v1 schema rejection, got: {err}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn normalize_prefab_id_strips_clone_suffixes_and_whitespace() {
    assert_eq!(normalize_prefab_id("  bra_sandy (Clone)  "), "bra_sandy");
    assert_eq!(
        normalize_prefab_id("workshirt (Clone) (Clone)"),
        "workshirt"
    );
    assert_eq!(normalize_prefab_id("ava_boots(Clone)"), "ava_boots");
    assert_eq!(
        normalize_prefab_id("key_handcuffs_sandy"),
        "key_handcuffs_sandy"
    );
    assert_eq!(normalize_prefab_id("   "), "");
}

#[test]
fn template_source_priority_prefers_repo_then_prefab_then_loose_then_owned() {
    assert!(TemplateSource::should_replace(
        TemplateSource::OwnedSceneInstance,
        TemplateSource::LooseSceneInstance
    ));
    assert!(TemplateSource::should_replace(
        TemplateSource::LooseSceneInstance,
        TemplateSource::PrefabAsset
    ));
    assert!(TemplateSource::should_replace(
        TemplateSource::PrefabAsset,
        TemplateSource::Repository
    ));
    assert!(!TemplateSource::should_replace(
        TemplateSource::Repository,
        TemplateSource::PrefabAsset
    ));
    assert!(!TemplateSource::should_replace(
        TemplateSource::PrefabAsset,
        TemplateSource::PrefabAsset
    ));

    // build_catalog_entries deduplicates case-insensitively and prefers higher-priority source.
    let entries = build_catalog_entries(vec![
        RawCatalogItem {
            id: "Handcuffs (Clone)".into(),
            display_name: "Scene cuffs".into(),
            category: ItemCategory::Restraints,
            displayed_on_screen: true,
            source: CatalogSource::SceneInstance,
            ..RawCatalogItem::default()
        },
        RawCatalogItem {
            id: "handcuffs".into(),
            display_name: "Police handcuffs".into(),
            category: ItemCategory::Restraints,
            displayed_on_screen: true,
            source: CatalogSource::Repository,
            ..RawCatalogItem::default()
        },
        RawCatalogItem {
            id: "bra_sandy".into(),
            display_name: "Sandy bra".into(),
            category: ItemCategory::Clothing,
            displayed_on_screen: true,
            source: CatalogSource::SceneInstance,
            ..RawCatalogItem::default()
        },
    ]);
    assert_eq!(entries.len(), 2);
    let cuffs = entries.iter().find(|e| e.id == "handcuffs").unwrap();
    assert_eq!(cuffs.display_name, "Police handcuffs");
    assert_eq!(cuffs.source, CatalogSource::Repository);
    let bra = entries.iter().find(|e| e.id == "bra_sandy").unwrap();
    assert_eq!(bra.category, ItemCategory::Clothing);
    assert_eq!(bra.source, CatalogSource::SceneInstance);
}

#[test]
fn merge_catalog_entries_preserves_other_scene_items_and_updates_fresh() {
    let existing = vec![
        CatalogEntry {
            id: "bra_sandy".into(),
            display_name: "Sandy bra".into(),
            category: ItemCategory::Clothing,
            displayed_on_screen: true,
            source: CatalogSource::SceneInstance,
            lock_code: None,
            key_code: None,
            related_ids: vec![],
        },
        CatalogEntry {
            id: "handcuffs_detention".into(),
            display_name: "Detention cuffs (old)".into(),
            category: ItemCategory::Restraints,
            displayed_on_screen: true,
            source: CatalogSource::SceneInstance,
            lock_code: Some("det".into()),
            key_code: None,
            related_ids: vec!["key_detention_old".into()],
        },
    ];
    let fresh = vec![
        CatalogEntry {
            id: "handcuffs_detention".into(),
            display_name: "Detention cuffs".into(),
            category: ItemCategory::Restraints,
            displayed_on_screen: true,
            source: CatalogSource::PrefabAsset,
            lock_code: Some("det".into()),
            key_code: None,
            related_ids: vec!["key_detention_new".into()],
        },
        CatalogEntry {
            id: "ava_boots".into(),
            display_name: "Ava boots".into(),
            category: ItemCategory::Clothing,
            displayed_on_screen: true,
            source: CatalogSource::SceneInstance,
            lock_code: None,
            key_code: None,
            related_ids: vec![],
        },
    ];

    let merged = merge_catalog_entries(existing, fresh);
    assert_eq!(merged.len(), 3);
    assert!(merged.iter().any(|e| e.id == "bra_sandy"));
    assert!(merged.iter().any(|e| e.id == "ava_boots"));
    let det = merged
        .iter()
        .find(|e| e.id == "handcuffs_detention")
        .unwrap();
    assert_eq!(det.display_name, "Detention cuffs");
    assert_eq!(det.source, CatalogSource::PrefabAsset);
    assert_eq!(
        det.related_ids,
        vec![
            "key_detention_new".to_string(),
            "key_detention_old".to_string()
        ]
    );
}

#[test]
fn icon_cache_batch_take_and_apply_decouples_mutex_from_live_resolution() {
    let mut cache = IconCache::default();
    for i in 0..10 {
        assert_eq!(cache.request_or_get(&format!("item_{i}")), None);
    }
    assert_eq!(cache.pending_count(), 10);

    let batch = cache.take_pending_batch(MAX_RESOLVES_PER_FRAME);
    assert_eq!(batch.len(), MAX_RESOLVES_PER_FRAME);
    assert_eq!(cache.pending_count(), 10 - MAX_RESOLVES_PER_FRAME);

    let icon = CachedIcon {
        texture: unsafe {
            NativeTexture::from_raw_srv(0xBEEF as *mut c_void, [0.0, 0.0, 1.0, 1.0]).unwrap()
        },
        aspect: 1.0,
    };
    cache.apply_resolved_batch(vec![
        (batch[0].clone(), Some(icon)),
        (batch[1].clone(), None),
    ]);
    assert_eq!(cache.request_or_get(&batch[0]), Some(icon));
    // Missing slot must never re-enqueue.
    let pending_before = cache.pending_count();
    assert_eq!(cache.request_or_get(&batch[1]), None);
    assert_eq!(cache.pending_count(), pending_before);
}

#[test]
fn fit_icon_dimensions_preserves_aspect_and_uniform_tile_max_edge() {
    // Square icon fills full box.
    assert_eq!(fit_icon_dimensions(64.0, 1.0), (64.0, 64.0));
    // Tall boot (e.g. 180x500 -> aspect 0.36) preserves tall silhouette with max edge == 64.
    let (tw, th) = fit_icon_dimensions(64.0, 0.36);
    assert!((tw - 64.0 * 0.36).abs() < 1e-4);
    assert!((th - 64.0).abs() < 1e-4);
    assert!((tw.max(th) - 64.0).abs() < 1e-4);
    // Wide strap/harness (aspect 2.5) preserves wide silhouette with max edge == 64.
    let (ww, wh) = fit_icon_dimensions(64.0, 2.5);
    assert!((ww - 64.0).abs() < 1e-4);
    assert!((wh - 64.0 / 2.5).abs() < 1e-4);
    assert!((ww.max(wh) - 64.0).abs() < 1e-4);
    // Extreme aspect ratios clamp cleanly to [MIN_ICON_ASPECT, MAX_ICON_ASPECT].
    assert_eq!(
        fit_icon_dimensions(64.0, 0.01),
        (64.0 * MIN_ICON_ASPECT, 64.0)
    );
    assert_eq!(
        fit_icon_dimensions(64.0, 100.0),
        (64.0, 64.0 / MAX_ICON_ASPECT)
    );
    // Degenerate inputs fall back safely without NaN/zero dimensions.
    assert_eq!(fit_icon_dimensions(64.0, f32::NAN), (64.0, 64.0));
    assert_eq!(fit_icon_dimensions(64.0, 0.0), (64.0, 64.0));
    assert_eq!(fit_icon_dimensions(64.0, -2.0), (64.0, 64.0));
}

#[test]
fn card_subtitle_shows_category_only_on_all_tab() {
    assert_eq!(
        format_card_subtitle(ItemCategory::Clothing, ItemCategory::All),
        Some("Clothing")
    );
    assert_eq!(
        format_card_subtitle(ItemCategory::Restraints, ItemCategory::All),
        Some("Restraints")
    );
    assert_eq!(
        format_card_subtitle(ItemCategory::Clothing, ItemCategory::Clothing),
        None
    );
    assert_eq!(
        format_card_subtitle(ItemCategory::Keys, ItemCategory::Keys),
        None
    );
}

#[test]
fn instantiate_prefab_hook_uses_hook_manager_and_cleans_up_on_drop() {
    use crate::spawn::{clear_instantiate_prefab_trampoline, install_instantiate_prefab_hook};
    use fots_modloader_sdk::prelude::HookManager;
    use fots_modloader_sdk::raw::fots_modloader_abi::HookApi;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static CREATED_RVA: AtomicUsize = AtomicUsize::new(0);
    static ENABLED: AtomicUsize = AtomicUsize::new(0);
    static DISABLED: AtomicUsize = AtomicUsize::new(0);
    static REMOVED: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn m_create_raw(
        _t: *mut c_void,
        _d: *mut c_void,
        _o: *mut *mut c_void,
    ) -> u64 {
        0
    }
    unsafe extern "C" fn m_create_rva(
        rva: usize,
        icf: u8,
        _d: *mut c_void,
        out_orig: *mut *mut c_void,
    ) -> u64 {
        assert_eq!(icf, 0);
        CREATED_RVA.store(rva, Ordering::SeqCst);
        unsafe { *out_orig = 0xCAFE_BABE as *mut c_void };
        42
    }
    unsafe extern "C" fn m_enable(h: u64) -> i32 {
        assert_eq!(h, 42);
        ENABLED.fetch_add(1, Ordering::SeqCst);
        1
    }
    unsafe extern "C" fn m_disable(h: u64) -> i32 {
        assert_eq!(h, 42);
        DISABLED.fetch_add(1, Ordering::SeqCst);
        1
    }
    unsafe extern "C" fn m_remove(h: u64) -> i32 {
        assert_eq!(h, 42);
        REMOVED.fetch_add(1, Ordering::SeqCst);
        1
    }

    let hooks = HookManager::from_host(HookApi {
        create_raw: m_create_raw,
        create_rva: m_create_rva,
        enable: m_enable,
        disable: m_disable,
        remove: m_remove,
    });
    {
        let handle = install_instantiate_prefab_hook(&hooks).expect("hook install");
        assert!(handle.is_enabled());
        assert_eq!(
            CREATED_RVA.load(Ordering::SeqCst),
            RVA_GAME_MANAGER_INSTANTIATE_PREFAB
        );
        assert_eq!(ENABLED.load(Ordering::SeqCst), 1);
    }
    clear_instantiate_prefab_trampoline();
    assert_eq!(DISABLED.load(Ordering::SeqCst), 1);
    assert_eq!(REMOVED.load(Ordering::SeqCst), 1);
}
