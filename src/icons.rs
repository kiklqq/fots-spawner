//! Dynamic lazy 2D preview icon resolver (`Sprite` / `Texture2D` -> DX11 `ID3D11ShaderResourceView*`).
//!
//! Only visible item cards request icons; lookups are rate-limited on the Unity main thread
//! (`MAX_RESOLVES_PER_FRAME = 6`) and cleared on scene transitions or shutdown so stale native
//! DX11 SRV pointers are never dereferenced.

use crate::rvas::{
    LiveItemTemplate, RVA_SPRITE_GET_OUTER_UVS, RVA_SPRITE_GET_RECT, RVA_SPRITE_GET_TEXTURE,
    RVA_SPRITE_GET_TEXTURE_RECT, RVA_SPRITE_GET_TEXTURE_RECT_INTERNAL, RVA_TEXTURE_GET_HEIGHT,
    RVA_TEXTURE_GET_WIDTH, UnityRect, UnityVec4, find_repository_prefab,
    resolve_texture_native_ptr_icall,
};
use fots_modloader_il2cpp::{Il2CppApi, Il2CppObject, MethodInfo};
use fots_modloader_sdk::generated::{offsets, types};
use fots_modloader_sdk::il2cpp::{read_field, read_object_collection};
use fots_modloader_sdk::unity::{GameObject, is_unity_object_alive, read_unity_object_name};
use std::collections::{HashMap, HashSet, VecDeque};

/// Maximum number of lazy Unity sprite -> SRV resolves performed per main-thread frame.
pub const MAX_RESOLVES_PER_FRAME: usize = 6;
/// Minimum texture width/height (pixels) accepted as a real item preview icon.
/// Rejects Unity's built-in 4x4 `UnityWhite` / solid fallback textures.
pub const MIN_ICON_TEXTURE_DIM: i32 = 16;
/// Minimum cropped sprite sub-rect size (pixels) accepted as a real icon.
pub const MIN_ICON_CROP_PIXELS: f32 = 8.0;
/// Minimum width/height aspect ratio allowed when preserving sprite proportions.
pub const MIN_ICON_ASPECT: f32 = 0.25;
/// Maximum width/height aspect ratio allowed when preserving sprite proportions.
pub const MAX_ICON_ASPECT: f32 = 4.0;

/// Resolved native DX11 SRV pointer, quad UV rect `[u0, v0, u1, v1]`, and cropped aspect ratio
/// (`crop_w / crop_h`).
#[derive(Debug, Copy, Clone, PartialEq)]
pub struct CachedIcon {
    pub srv_ptr: usize,
    pub uv: [f32; 4],
    pub aspect: f32,
}

/// Compute display `(width, height)` fitting a sprite of `aspect = crop_w / crop_h` inside a
/// `max_box x max_box` preview tile without squishing or stretching.
///
/// The longer edge always equals `max_box` so the host's square `max(w, h)` tile backing keeps
/// every card in a grid row at identical height.
pub fn fit_icon_dimensions(max_box: f32, aspect: f32) -> (f32, f32) {
    let box_dim = if max_box.is_finite() && max_box >= 1.0 {
        max_box
    } else {
        1.0
    };
    let ratio = if aspect.is_finite() && aspect > 0.0 {
        aspect.clamp(MIN_ICON_ASPECT, MAX_ICON_ASPECT)
    } else {
        1.0
    };
    if ratio >= 1.0 {
        (box_dim, (box_dim / ratio).max(1.0))
    } else {
        ((box_dim * ratio).max(1.0), box_dim)
    }
}

#[derive(Debug, Copy, Clone, PartialEq)]
enum IconSlot {
    Pending,
    Ready(CachedIcon),
    Missing,
}

/// Convert Unity's bottom-up `Sprite.GetOuterUVs()` `(u_min, v_min, u_max, v_max)` to `egui`
/// quad UV coordinates `[u0, v0, u1, v1]` for a Unity D3D11 bottom-up `ID3D11Texture2D`.
///
/// In Unity D3D11, texture row `v = 0.0` is the **bottom** of the sprite and `v = 1.0` is the
/// **top**. `egui` maps `v0` to the quad's top edge and `v1` to the quad's bottom edge, so we
/// emit `[u_min, v_max, u_max, v_min]` (`v0 > v1`) to crop the exact SpriteAtlas sub-rect and
/// display it right-side up.
pub fn unity_outer_uv_to_dx11_uv(outer: UnityVec4) -> Option<[f32; 4]> {
    if !outer.x.is_finite() || !outer.y.is_finite() || !outer.z.is_finite() || !outer.w.is_finite()
    {
        return None;
    }
    let u_min = outer.x.clamp(0.0, 1.0);
    let v_min = outer.y.clamp(0.0, 1.0);
    let u_max = outer.z.clamp(0.0, 1.0);
    let v_max = outer.w.clamp(0.0, 1.0);
    if u_max <= u_min + 1e-5 || v_max <= v_min + 1e-5 {
        return None;
    }
    Some([u_min, v_max, u_max, v_min])
}

/// Convert a Unity bottom-left pixel rect `(x, y, width, height)` inside a `(tex_width, tex_height)`
/// bottom-up D3D11 `Texture2D` to `egui` quad UV coordinates `[u0, v0, u1, v1]`.
///
/// Emits `[u_min, v_max, u_max, v_min]` so the sprite crops the true bottom-up atlas region and
/// renders right-side up in `egui`.
pub fn unity_rect_to_dx11_uv(rect: UnityRect, tex_width: i32, tex_height: i32) -> [f32; 4] {
    if tex_width <= 0
        || tex_height <= 0
        || !rect.x.is_finite()
        || !rect.y.is_finite()
        || !rect.width.is_finite()
        || !rect.height.is_finite()
        || rect.width <= 0.0
        || rect.height <= 0.0
    {
        return [0.0, 1.0, 1.0, 0.0];
    }

    let tw = tex_width as f32;
    let th = tex_height as f32;
    let u_min = (rect.x / tw).clamp(0.0, 1.0);
    let v_min = (rect.y / th).clamp(0.0, 1.0);
    let u_max = ((rect.x + rect.width) / tw).clamp(0.0, 1.0);
    let v_max = ((rect.y + rect.height) / th).clamp(0.0, 1.0);

    if u_max <= u_min + 1e-5 || v_max <= v_min + 1e-5 {
        [0.0, 1.0, 1.0, 0.0]
    } else {
        [u_min, v_max, u_max, v_min]
    }
}

/// Returns `true` if a Unity sprite or texture name is a known solid-white/built-in UI placeholder
/// rather than a real item icon.
pub fn is_placeholder_icon_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "" | "unitywhite"
            | "white"
            | "whitetexture"
            | "uisprite"
            | "background"
            | "knob"
            | "inputfieldbackground"
            | "default-particle"
            | "unityblack"
            | "square"
            | "filled square"
            | "square filled"
            | "blank"
            | "placeholder"
    )
}

/// In-memory lazy icon cache shared between the overlay render thread (enqueue/read) and the
/// Unity main thread (rate-limited IL2CPP resolution + clear on scene unload/shutdown).
#[derive(Default)]
pub struct IconCache {
    slots: HashMap<String, IconSlot>,
    queue: VecDeque<String>,
    queued: HashSet<String>,
}

impl IconCache {
    /// Return a resolved icon if cached, or enqueue `id` once for lazy main-thread resolution.
    pub fn request_or_get(&mut self, id: &str) -> Option<CachedIcon> {
        if let Some(slot) = self.slots.get(id) {
            return match *slot {
                IconSlot::Ready(icon) => Some(icon),
                IconSlot::Pending | IconSlot::Missing => None,
            };
        }
        let owned = id.to_string();
        self.slots.insert(owned.clone(), IconSlot::Pending);
        if self.queued.insert(owned.clone()) {
            self.queue.push_back(owned);
        }
        None
    }

    /// Clear all cached SRV pointers and pending lookups (must be called on scene unload/shutdown).
    pub fn clear(&mut self) {
        self.slots.clear();
        self.queue.clear();
        self.queued.clear();
    }

    pub fn pending_count(&self) -> usize {
        self.queue.len()
    }

    /// Pop up to `max_count` queued item IDs so the caller can perform Unity/IL2CPP icon
    /// resolution on the main thread WITHOUT holding the runtime mutex across `GetNativeTexturePtr`.
    pub fn take_pending_batch(&mut self, max_count: usize) -> Vec<String> {
        let count = max_count.min(self.queue.len());
        let mut batch = Vec::with_capacity(count);
        for _ in 0..count {
            let Some(id) = self.queue.pop_front() else {
                break;
            };
            self.queued.remove(&id);
            batch.push(id);
        }
        batch
    }

    /// Record a completed batch of resolved icons back into the cache.
    pub fn apply_resolved_batch(&mut self, results: Vec<(String, Option<CachedIcon>)>) {
        for (id, resolved) in results {
            let slot = match resolved {
                Some(icon) => IconSlot::Ready(icon),
                None => IconSlot::Missing,
            };
            self.slots.insert(id, slot);
        }
    }

    #[cfg(test)]
    pub(crate) fn insert_ready_for_test(&mut self, id: &str, icon: CachedIcon) {
        self.slots.insert(id.to_string(), IconSlot::Ready(icon));
    }

    #[cfg(test)]
    pub(crate) fn insert_missing_for_test(&mut self, id: &str) {
        self.slots.insert(id.to_string(), IconSlot::Missing);
    }
}

/// Recursively read an `Operable`'s own `spriteOverride` (`+0x318`) -> `sprite` (`+0x310`) ->
/// `slaveOperables` (`+0x378`) fields directly, without ever invoking `Operable::get_Sprite()` or
/// `Actor::GetCategorySprite()`.
///
/// `Operable::get_Sprite()` (`0x87BA50`) itself tail-calls `Actor::GetCategorySprite()` (`0x6C6BB0`)
/// when an item has no serialized icon (e.g. `boxers_dave_shl`), returning an untinted solid-white
/// category square. Reading the serialized fields directly returns `None` for those items so the UI
/// draws a clean empty placeholder tile instead.
unsafe fn resolve_item_sprite_depth(
    operable: *mut Il2CppObject,
    depth: usize,
) -> Option<*mut Il2CppObject> {
    unsafe {
        if !is_unity_object_alive(operable) {
            return None;
        }
        let sp_override = read_field::<*mut Il2CppObject>(
            operable,
            offsets::proto::operable::instance::SPRITE_OVERRIDE,
        );
        if is_unity_object_alive(sp_override) {
            return Some(sp_override);
        }
        let sp =
            read_field::<*mut Il2CppObject>(operable, offsets::proto::operable::instance::SPRITE);
        if is_unity_object_alive(sp) {
            return Some(sp);
        }
        if depth == 0 {
            return None;
        }
        let slaves_obj = read_field::<*mut Il2CppObject>(
            operable,
            offsets::proto::operable::instance::SLAVE_OPERABLES,
        );
        if slaves_obj.is_null() {
            return None;
        }
        for slave in read_object_collection(slaves_obj) {
            if slave != operable
                && let Some(sp) = resolve_item_sprite_depth(slave, depth - 1)
            {
                return Some(sp);
            }
        }
        None
    }
}

unsafe fn resolve_item_sprite(item: *mut Il2CppObject) -> Option<*mut Il2CppObject> {
    unsafe { resolve_item_sprite_depth(item, 2) }
}

/// Resolve a single item's 2D preview icon on the Unity main thread using either its cached
/// [`LiveItemTemplate`] or a fallback `Repository.prefabs` lookup.
///
/// # Safety
/// Must be called on the Unity main thread while `is_playing && !loading_scenes`.
pub unsafe fn resolve_item_icon_live(
    prefab_id: &str,
    template: Option<&LiveItemTemplate>,
) -> Option<CachedIcon> {
    unsafe {
        let api = Il2CppApi::get()?;
        let get_native_ptr = resolve_texture_native_ptr_icall()?;
        let item = if let Some(tmpl) = template {
            let item_ptr = tmpl.item_ptr as *mut Il2CppObject;
            if is_unity_object_alive(item_ptr) {
                item_ptr
            } else {
                let go_ptr = tmpl.go_ptr as *mut Il2CppObject;
                GameObject::get_component_meta(go_ptr, types::proto::ITEM).or_else(|| {
                    GameObject::get_component_in_children_meta(go_ptr, types::proto::ITEM, true)
                })?
            }
        } else {
            let prefab_go = find_repository_prefab(prefab_id)?;
            GameObject::get_component_meta(prefab_go, types::proto::ITEM).or_else(|| {
                GameObject::get_component_in_children_meta(prefab_go, types::proto::ITEM, true)
            })?
        };
        let sprite = resolve_item_sprite(item)?;

        if let Some(sprite_name) = read_unity_object_name(sprite)
            && is_placeholder_icon_name(&sprite_name)
        {
            return None;
        }

        type FnSpriteGetTexture =
            unsafe extern "C" fn(*mut Il2CppObject, *const MethodInfo) -> *mut Il2CppObject;
        type FnSpriteGetOuterUvs =
            unsafe extern "C" fn(*mut Il2CppObject, *const MethodInfo) -> UnityVec4;
        type FnSpriteGetRect =
            unsafe extern "C" fn(*mut Il2CppObject, *const MethodInfo) -> UnityRect;
        type FnTexDim = unsafe extern "C" fn(*mut Il2CppObject, *const MethodInfo) -> i32;

        let fn_get_tex: FnSpriteGetTexture =
            core::mem::transmute(api.rva_ptr(RVA_SPRITE_GET_TEXTURE));
        let tex = fn_get_tex(sprite, core::ptr::null());
        if !is_unity_object_alive(tex) {
            return None;
        }
        if let Some(tex_name) = read_unity_object_name(tex)
            && is_placeholder_icon_name(&tex_name)
        {
            return None;
        }

        let fn_get_width: FnTexDim = core::mem::transmute(api.rva_ptr(RVA_TEXTURE_GET_WIDTH));
        let fn_get_height: FnTexDim = core::mem::transmute(api.rva_ptr(RVA_TEXTURE_GET_HEIGHT));
        let tex_w = fn_get_width(tex, core::ptr::null());
        let tex_h = fn_get_height(tex, core::ptr::null());
        if tex_w < MIN_ICON_TEXTURE_DIM || tex_h < MIN_ICON_TEXTURE_DIM {
            return None;
        }

        // Prefer Sprite::GetOuterUVs() (exact normalized SpriteAtlas bounds even for tight-packed sprites),
        // falling back to internal GetTextureRect() -> get_textureRect() -> get_rect().
        let fn_get_outer_uvs: FnSpriteGetOuterUvs =
            core::mem::transmute(api.rva_ptr(RVA_SPRITE_GET_OUTER_UVS));
        let outer_uvs = fn_get_outer_uvs(sprite, core::ptr::null());
        let uv = if let Some(uv) = unity_outer_uv_to_dx11_uv(outer_uvs) {
            uv
        } else {
            let fn_get_tex_rect_int: FnSpriteGetRect =
                core::mem::transmute(api.rva_ptr(RVA_SPRITE_GET_TEXTURE_RECT_INTERNAL));
            let mut rect = fn_get_tex_rect_int(sprite, core::ptr::null());
            if !rect.width.is_finite()
                || !rect.height.is_finite()
                || rect.width <= 0.0
                || rect.height <= 0.0
            {
                let fn_get_tex_rect: FnSpriteGetRect =
                    core::mem::transmute(api.rva_ptr(RVA_SPRITE_GET_TEXTURE_RECT));
                rect = fn_get_tex_rect(sprite, core::ptr::null());
            }
            if !rect.width.is_finite()
                || !rect.height.is_finite()
                || rect.width <= 0.0
                || rect.height <= 0.0
            {
                let fn_get_rect: FnSpriteGetRect =
                    core::mem::transmute(api.rva_ptr(RVA_SPRITE_GET_RECT));
                rect = fn_get_rect(sprite, core::ptr::null());
            }
            unity_rect_to_dx11_uv(rect, tex_w, tex_h)
        };

        let crop_w = (uv[2] - uv[0]).abs() * (tex_w as f32);
        let crop_h = (uv[1] - uv[3]).abs() * (tex_h as f32);
        if crop_w < MIN_ICON_CROP_PIXELS || crop_h < MIN_ICON_CROP_PIXELS {
            return None;
        }
        let aspect = (crop_w / crop_h).clamp(MIN_ICON_ASPECT, MAX_ICON_ASPECT);

        let native_ptr = get_native_ptr(tex);
        if native_ptr.is_null() {
            return None;
        }

        Some(CachedIcon {
            srv_ptr: native_ptr as usize,
            uv,
            aspect,
        })
    }
}
