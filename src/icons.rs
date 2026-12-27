//! Dynamic lazy 2D preview icon resolver (`Sprite` -> DX11 `NativeTexture`).
//!
//! Only visible item cards request icons; lookups are rate-limited on the Unity main thread
//! (`MAX_RESOLVES_PER_FRAME = 6`) via `fots_modloader_sdk::game` and cleared on scene transitions or
//! shutdown so stale native DX11 SRV handles are never rendered.

#![forbid(unsafe_code)]

use crate::rvas::{LiveItemTemplate, UnityRect, UnityVec4};
use fots_modloader_sdk::prelude::{Item, MainThread, NativeTexture};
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

/// Resolved native DX11 [`NativeTexture`] handle paired with its cropped aspect ratio
/// (`crop_w / crop_h`).
#[derive(Debug, Copy, Clone, PartialEq)]
pub struct CachedIcon {
    pub texture: NativeTexture,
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

/// In-memory lazy icon cache shared between the overlay render callback (enqueue/read) and the
/// Unity main thread (rate-limited resolution + clear on scene unload/shutdown).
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

    /// Clear all cached native textures and pending lookups (called on scene unload/shutdown).
    pub fn clear(&mut self) {
        self.slots.clear();
        self.queue.clear();
        self.queued.clear();
    }

    pub fn pending_count(&self) -> usize {
        self.queue.len()
    }

    /// Pop up to `max_count` queued item IDs for rate-limited main-thread resolution.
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

/// Resolve a single item's 2D preview icon on the Unity main thread using either its cached
/// [`LiveItemTemplate`] or a fallback `Repository.prefabs` lookup.
pub fn resolve_item_icon_live(
    game: &MainThread,
    prefab_id: &str,
    template: Option<&LiveItemTemplate>,
) -> Option<CachedIcon> {
    let item = if let Some(tmpl) = template {
        tmpl.resolve_item(game).or_else(|| {
            let go = tmpl.resolve_go(game)?;
            go.component::<Item<'static>>()
                .or_else(|| go.component_in_children::<Item<'static>>(true))
        })?
    } else {
        let prefab_go = game.game_manager()?.repository()?.find_prefab(prefab_id)?;
        prefab_go
            .component::<Item<'static>>()
            .or_else(|| prefab_go.component_in_children::<Item<'static>>(true))?
    };

    let sprite = item.sprite()?;
    if let Some(sprite_name) = sprite.name()
        && is_placeholder_icon_name(&sprite_name)
    {
        return None;
    }

    let (texture, aspect) = sprite.to_native_texture()?;
    Some(CachedIcon { texture, aspect })
}
