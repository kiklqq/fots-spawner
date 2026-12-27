//! Verified `GameAssembly.dll` RVAs, UV math structs, and spawner-specific `CachedRvaMethod`
//! entries not yet wrapped by `fots_modloader_sdk::game::proto`.

#![forbid(unsafe_code)]

use fots_modloader_sdk::raw::generated::{rvas, types};

pub use crate::unity_ops::*;
pub use fots_modloader_sdk::raw::il2cpp::invoke::CachedRvaMethod;

/// Verified `GameAssembly.dll` RVAs referenced by `spawner-rs` and verified by unit tests.
pub const RVA_GAME_MANAGER_INSTANTIATE_ITEM: usize =
    rvas::proto::game_manager::INSTANTIATE_ITEM_A2.rva;
pub const RVA_GAME_MANAGER_INSTANTIATE_ITEM_GO: usize =
    rvas::proto::game_manager::INSTANTIATE_ITEM_A2_2.rva;
pub const RVA_GAME_MANAGER_INSTANTIATE_PREFAB: usize =
    rvas::proto::game_manager::INSTANTIATE_PREFAB.rva;
pub const RVA_ITEM_COPY: usize = rvas::proto::item::COPY.rva;
pub const RVA_ITEM_DROP_AT: usize = rvas::proto::item::DROP_AT.rva;
/// Verified `Proto.Item::FindAttachmentTemplate(string[], int, Criterion)` (`dump.cs`, invoke-only).
pub const RVA_ITEM_FIND_ATTACHMENT_TEMPLATE: usize = 0x7E37A0;
/// Verified `Proto.Item::IsHeld(Character)` (`dump.cs`, invoke-only).
pub const RVA_ITEM_IS_HELD: usize = 0x7E8DB0;
pub const RVA_ITEM_GET_CONTENTS: usize = rvas::proto::item::GET_CONTENTS.rva;
pub const RVA_ITEM_IS_CONTAINER: usize = rvas::proto::item::IS_CONTAINER.rva;
pub const RVA_ITEM_FITS_INSIDE: usize = rvas::proto::item::FITS_INSIDE.rva;
pub const RVA_ITEM_SET_OWNER: usize = rvas::proto::item::SET_OWNER.rva;
pub const RVA_ITEM_IS_CHARACTER: usize = rvas::proto::item::IS_CHARACTER.rva;
pub const RVA_CHARACTER_GET_ITEMS_ON_OPERATOR: usize =
    rvas::proto::character::GET_ITEMS_ON_OPERATOR.rva;
pub const RVA_PERSISTENT_GET_PREFAB_NAME: usize = rvas::proto::persistent::GET_PREFAB_NAME.rva;
pub const RVA_OPERABLE_GET_SHORT_NAME: usize = rvas::proto::operable::GET_SHORT_NAME.rva;
pub const RVA_ITEM_GET_SPRITE: usize = rvas::proto::item::GET_SPRITE.rva;
pub const RVA_OPERABLE_GET_SPRITE: usize = rvas::proto::operable::GET_SPRITE.rva;
pub const RVA_ACTOR_GET_CATEGORY_SPRITE: usize = rvas::proto::actor::GET_CATEGORY_SPRITE.rva;
pub const RVA_GAME_OBJECT_GET_SCENE: usize = rvas::unity_engine::game_object::GET_SCENE.rva;
pub const RVA_GAME_OBJECT_SET_ACTIVE: usize = rvas::unity_engine::game_object::SET_ACTIVE.rva;
pub const RVA_COMPONENT_GET_GAME_OBJECT: usize = rvas::unity_engine::component::GET_GAME_OBJECT.rva;
pub const RVA_RIGIDBODY_SET_COLLISION_DETECTION_MODE: usize =
    rvas::unity_engine::rigidbody::SET_COLLISION_DETECTION_MODE.rva;
pub const RVA_RIGIDBODY_SET_IS_KINEMATIC: usize =
    rvas::unity_engine::rigidbody::SET_IS_KINEMATIC.rva;
pub const RVA_RIGIDBODY_SET_USE_GRAVITY: usize = rvas::unity_engine::rigidbody::SET_USE_GRAVITY.rva;
pub const RVA_RIGIDBODY_SET_VELOCITY: usize = rvas::unity_engine::rigidbody::SET_VELOCITY.rva;
pub const RVA_RIGIDBODY_SET_ANGULAR_VELOCITY: usize =
    rvas::unity_engine::rigidbody::SET_ANGULAR_VELOCITY.rva;
/// Verified `UnityEngine.Resources::FindObjectsOfTypeAll(Type)` (`dump.cs` TypeDefIndex 9951).
pub const RVA_RESOURCES_FIND_OBJECTS_OF_TYPE_ALL: usize = 0x2B2B1A0;
/// Verified Unity Sprite & Texture RVAs (`GameAssembly.dll` base `0x180000000`).
pub const RVA_SPRITE_GET_TEXTURE: usize = 0x2B2F210;
pub const RVA_SPRITE_GET_OUTER_UVS: usize = 0x2B2EB50;
pub const RVA_SPRITE_GET_TEXTURE_RECT_INTERNAL: usize = 0x2B2ED50;
pub const RVA_SPRITE_GET_TEXTURE_RECT: usize = 0x2B2F140;
pub const RVA_SPRITE_GET_RECT: usize = 0x2B2F0F0;
/// ICF-shared with private getters; safe to invoke directly, never hook.
pub const RVA_TEXTURE_GET_WIDTH: usize = 0x2B08820;
/// ICF-shared with private getters; safe to invoke directly, never hook.
pub const RVA_TEXTURE_GET_HEIGHT: usize = 0x2B087E0;

/// `UnityEngine.Rect` 16-byte C layout (`m_XMin`, `m_YMin`, `m_Width`, `m_Height`).
#[repr(C)]
#[derive(Debug, Copy, Clone, Default)]
pub struct UnityRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// `UnityEngine.Vector4` 16-byte C layout (`(u_min, v_min, u_max, v_max)`).
#[repr(C)]
#[derive(Debug, Copy, Clone, Default)]
pub struct UnityVec4 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

pub static METHOD_OPERABLE_GET_SHORT_NAME: CachedRvaMethod = CachedRvaMethod::new(
    types::proto::OPERABLE,
    b"get_ShortName\0",
    0,
    RVA_OPERABLE_GET_SHORT_NAME,
    "Proto.Operable::get_ShortName",
);
pub static METHOD_GAME_MANAGER_INSTANTIATE_ITEM_GO: CachedRvaMethod = CachedRvaMethod::new(
    types::proto::GAME_MANAGER,
    b"InstantiateItem\0",
    1,
    RVA_GAME_MANAGER_INSTANTIATE_ITEM_GO,
    "Proto.GameManager::InstantiateItem(GameObject)",
);
pub static METHOD_ITEM_COPY: CachedRvaMethod = CachedRvaMethod::new(
    types::proto::ITEM,
    b"Copy\0",
    1,
    RVA_ITEM_COPY,
    "Proto.Item::Copy(bool)",
);
pub static METHOD_ITEM_FIND_ATTACHMENT_TEMPLATE: CachedRvaMethod = CachedRvaMethod::new(
    types::proto::ITEM,
    b"FindAttachmentTemplate\0",
    3,
    RVA_ITEM_FIND_ATTACHMENT_TEMPLATE,
    "Proto.Item::FindAttachmentTemplate(string[],int,Criterion)",
);
pub static METHOD_ITEM_IS_HELD: CachedRvaMethod = CachedRvaMethod::new(
    types::proto::ITEM,
    b"IsHeld\0",
    1,
    RVA_ITEM_IS_HELD,
    "Proto.Item::IsHeld(Character)",
);
