//! Verified `GameAssembly.dll` RVAs, field offsets, spawner-specific `CachedRvaMethod` entries,
//! and `UnityEngine.Texture::GetNativeTexturePtr` icall resolver.

use core::ffi::c_void;
use fots_modloader_il2cpp::{Il2CppApi, Il2CppObject};
use fots_modloader_sdk::generated::{rvas, types};
use std::sync::OnceLock;

pub use crate::unity_ops::*;
pub use fots_modloader_sdk::il2cpp::invoke::{CachedMethod, CachedRvaMethod, invoke_raw};
pub use fots_modloader_sdk::unity::TYPE_UNITY_RESOURCES;

/// Verified `GameAssembly.dll` RVAs used by the Item Spawner.
pub const RVA_GAME_MANAGER_INSTANTIATE_ITEM: usize =
    rvas::proto::game_manager::INSTANTIATE_ITEM_A2.rva;
pub const RVA_GAME_MANAGER_INSTANTIATE_ITEM_GO: usize =
    rvas::proto::game_manager::INSTANTIATE_ITEM_A2_2.rva;
pub const RVA_GAME_MANAGER_INSTANTIATE_PREFAB: usize =
    rvas::proto::game_manager::INSTANTIATE_PREFAB.rva;
pub const RVA_ITEM_COPY: usize = rvas::proto::item::COPY.rva;
pub const RVA_ITEM_DROP_AT: usize = rvas::proto::item::DROP_AT.rva;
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
pub const RVA_GAME_OBJECT_GET_COMPONENT: usize =
    rvas::unity_engine::game_object::GET_COMPONENT_A2.rva;
pub const RVA_GAME_OBJECT_GET_COMPONENT_IN_CHILDREN: usize =
    rvas::unity_engine::game_object::GET_COMPONENT_IN_CHILDREN.rva;
pub const RVA_GAME_OBJECT_GET_SCENE: usize = rvas::unity_engine::game_object::GET_SCENE.rva;
pub const RVA_GAME_OBJECT_SET_ACTIVE: usize = rvas::unity_engine::game_object::SET_ACTIVE.rva;
pub const RVA_COMPONENT_GET_TRANSFORM: usize = rvas::unity_engine::component::GET_TRANSFORM.rva;
pub const RVA_COMPONENT_GET_GAME_OBJECT: usize = rvas::unity_engine::component::GET_GAME_OBJECT.rva;
pub const RVA_OBJECT_GET_NAME: usize = rvas::unity_engine::object::GET_NAME_A1.rva;
pub const RVA_TRANSFORM_GET_POSITION: usize = rvas::unity_engine::transform::GET_POSITION.rva;
pub const RVA_TRANSFORM_GET_FORWARD: usize = rvas::unity_engine::transform::GET_FORWARD.rva;
pub const RVA_TRANSFORM_SET_POSITION: usize = rvas::unity_engine::transform::SET_POSITION.rva;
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

/// Verified field offsets inside `SerializableDictionaryBase<string, GameObject>`.
pub const OFF_SERIALIZABLE_DICT_INNER: usize = 0x28;
pub const OFF_SERIALIZABLE_DICT_KEYS: usize = 0x38;
pub const OFF_SERIALIZABLE_DICT_VALUES: usize = 0x40;

/// `UnityEngine.Rect` 16-byte C layout (`m_XMin`, `m_YMin`, `m_Width`, `m_Height`).
#[repr(C)]
#[derive(Debug, Copy, Clone, Default)]
pub struct UnityRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// `UnityEngine.Vector4` 16-byte C layout (used by `Sprite::GetOuterUVs`: `(u_min, v_min, u_max, v_max)`).
#[repr(C)]
#[derive(Debug, Copy, Clone, Default)]
pub struct UnityVec4 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

pub type FnTextureGetNativePtr = unsafe extern "C" fn(texture: *mut Il2CppObject) -> *mut c_void;

static TEXTURE_NATIVE_PTR_ICALL: OnceLock<Option<FnTextureGetNativePtr>> = OnceLock::new();

/// Resolve and cache `UnityEngine.Texture::GetNativeTexturePtr` via `Il2CppApi::il2cpp_resolve_icall`.
///
/// # Safety
/// Must be called after `il2cpp_init` on the Unity main thread.
pub unsafe fn resolve_texture_native_ptr_icall() -> Option<FnTextureGetNativePtr> {
    unsafe {
        let api = Il2CppApi::get()?;
        *TEXTURE_NATIVE_PTR_ICALL.get_or_init(|| {
            let fn_ptr =
                (api.il2cpp_resolve_icall)(c"UnityEngine.Texture::GetNativeTexturePtr".as_ptr());
            (!fn_ptr.is_null())
                .then(|| core::mem::transmute::<*const c_void, FnTextureGetNativePtr>(fn_ptr))
        })
    }
}

pub static METHOD_GAME_MANAGER_INSTANTIATE_ITEM: CachedRvaMethod = CachedRvaMethod::new(
    types::proto::GAME_MANAGER,
    b"InstantiateItem\0",
    1,
    RVA_GAME_MANAGER_INSTANTIATE_ITEM,
    "Proto.GameManager::InstantiateItem(string)",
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
pub static METHOD_ITEM_DROP_AT: CachedRvaMethod = CachedRvaMethod::new(
    types::proto::ITEM,
    b"DropAt\0",
    3,
    RVA_ITEM_DROP_AT,
    "Proto.Item::DropAt(Vector3,Quaternion,float)",
);
pub static METHOD_ITEM_GET_CONTENTS: CachedRvaMethod = CachedRvaMethod::new(
    types::proto::ITEM,
    b"GetContents\0",
    1,
    RVA_ITEM_GET_CONTENTS,
    "Proto.Item::GetContents(bool)",
);
pub static METHOD_ITEM_IS_CONTAINER: CachedRvaMethod = CachedRvaMethod::new(
    types::proto::ITEM,
    b"IsContainer\0",
    0,
    RVA_ITEM_IS_CONTAINER,
    "Proto.Item::IsContainer()",
);
pub static METHOD_ITEM_FITS_INSIDE: CachedRvaMethod = CachedRvaMethod::new(
    types::proto::ITEM,
    b"FitsInside\0",
    1,
    RVA_ITEM_FITS_INSIDE,
    "Proto.Item::FitsInside(Item)",
);
pub static METHOD_ITEM_SET_OWNER: CachedRvaMethod = CachedRvaMethod::new(
    types::proto::ITEM,
    b"SetOwner\0",
    4,
    RVA_ITEM_SET_OWNER,
    "Proto.Item::SetOwner(Item,string[],int,Criterion)",
);
pub static METHOD_CHARACTER_GET_ITEMS_ON_OPERATOR: CachedRvaMethod = CachedRvaMethod::new(
    types::proto::CHARACTER,
    b"GetItemsOnOperator\0",
    1,
    RVA_CHARACTER_GET_ITEMS_ON_OPERATOR,
    "Proto.Character::GetItemsOnOperator(Operator)",
);
pub static METHOD_PERSISTENT_GET_PREFAB_NAME: CachedRvaMethod = CachedRvaMethod::new(
    types::proto::PERSISTENT,
    b"get_PrefabName\0",
    0,
    RVA_PERSISTENT_GET_PREFAB_NAME,
    "Proto.Persistent::get_PrefabName",
);
pub static METHOD_OPERABLE_GET_SHORT_NAME: CachedRvaMethod = CachedRvaMethod::new(
    types::proto::OPERABLE,
    b"get_ShortName\0",
    0,
    RVA_OPERABLE_GET_SHORT_NAME,
    "Proto.Operable::get_ShortName",
);
pub static METHOD_ITEM_GET_SPRITE: CachedRvaMethod = CachedRvaMethod::new(
    types::proto::ITEM,
    b"get_Sprite\0",
    0,
    RVA_ITEM_GET_SPRITE,
    "Proto.Item::get_Sprite",
);
pub static METHOD_OPERABLE_GET_SPRITE: CachedRvaMethod = CachedRvaMethod::new(
    types::proto::OPERABLE,
    b"get_Sprite\0",
    0,
    RVA_OPERABLE_GET_SPRITE,
    "Proto.Operable::get_Sprite",
);
pub static METHOD_ACTOR_GET_CATEGORY_SPRITE: CachedRvaMethod = CachedRvaMethod::new(
    types::proto::ACTOR,
    b"GetCategorySprite\0",
    0,
    RVA_ACTOR_GET_CATEGORY_SPRITE,
    "Proto.Actor::GetCategorySprite",
);
pub static METHOD_RIGIDBODY_SET_COLLISION_DETECTION_MODE: CachedRvaMethod = CachedRvaMethod::new(
    types::unity_engine::RIGIDBODY,
    b"set_collisionDetectionMode\0",
    1,
    RVA_RIGIDBODY_SET_COLLISION_DETECTION_MODE,
    "UnityEngine.Rigidbody::set_collisionDetectionMode(CollisionDetectionMode)",
);
pub static METHOD_RIGIDBODY_SET_IS_KINEMATIC: CachedRvaMethod = CachedRvaMethod::new(
    types::unity_engine::RIGIDBODY,
    b"set_isKinematic\0",
    1,
    RVA_RIGIDBODY_SET_IS_KINEMATIC,
    "UnityEngine.Rigidbody::set_isKinematic(bool)",
);
pub static METHOD_RIGIDBODY_SET_USE_GRAVITY: CachedRvaMethod = CachedRvaMethod::new(
    types::unity_engine::RIGIDBODY,
    b"set_useGravity\0",
    1,
    RVA_RIGIDBODY_SET_USE_GRAVITY,
    "UnityEngine.Rigidbody::set_useGravity(bool)",
);
pub static METHOD_RIGIDBODY_SET_VELOCITY: CachedRvaMethod = CachedRvaMethod::new(
    types::unity_engine::RIGIDBODY,
    b"set_velocity\0",
    1,
    RVA_RIGIDBODY_SET_VELOCITY,
    "UnityEngine.Rigidbody::set_velocity(Vector3)",
);
pub static METHOD_RIGIDBODY_SET_ANGULAR_VELOCITY: CachedRvaMethod = CachedRvaMethod::new(
    types::unity_engine::RIGIDBODY,
    b"set_angularVelocity\0",
    1,
    RVA_RIGIDBODY_SET_ANGULAR_VELOCITY,
    "UnityEngine.Rigidbody::set_angularVelocity(Vector3)",
);
