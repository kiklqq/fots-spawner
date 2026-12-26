//! Minimalist `"Spawner"` overlay tab backed exclusively by `fots_modloader_abi::UiApi`.
//!
//! Renders items as a crisp 4-column grid of uniform cards with pagination (`ITEMS_PER_PAGE = 12`,
//! 3 rows x 4 columns) so all rows fit cleanly without bottom clipping, only visible cards request
//! lazy DX11 preview icons, and sprites preserve their true aspect ratio inside uniform tiles.

use crate::catalog::{CatalogEntry, ItemCategory};
use crate::icons::{CachedIcon, fit_icon_dimensions};
use crate::search::{SearchHit, query_catalog};
use core::ffi::{c_char, c_void};
use fots_modloader_abi::UiApi;
use fots_modloader_sdk::win_str::to_cstring;
use std::ffi::CString;

/// Number of item cards rendered per grid row.
pub const GRID_COLUMNS: usize = 4;
/// Number of item cards displayed per page (multiple of [`GRID_COLUMNS`]: 3 rows x 4 columns).
pub const ITEMS_PER_PAGE: usize = 12;
/// Uniform preview icon tile side length (points) centered inside each grid cell card.
pub const ICON_SIZE: f32 = 64.0;
/// Maximum character length for a grid card title before ellipsis truncation.
const MAX_CARD_TITLE_CHARS: usize = 20;

/// Persistent UI interaction state for the `"Spawner"` overlay tab.
pub struct SpawnerUiState {
    pub search_buf: [u8; 128],
    pub search_len: usize,
    pub selected_category: ItemCategory,
    pub show_hidden: u8,
    pub page: usize,
    last_query_key: (String, ItemCategory, u8),
    pub status_text: String,
    pub status_is_error: bool,
}

impl Default for SpawnerUiState {
    fn default() -> Self {
        Self {
            search_buf: [0u8; 128],
            search_len: 0,
            selected_category: ItemCategory::All,
            show_hidden: 0,
            page: 0,
            last_query_key: (String::new(), ItemCategory::All, 0),
            status_text: String::new(),
            status_is_error: false,
        }
    }
}

impl SpawnerUiState {
    pub fn search_query(&self) -> String {
        let len = self.search_len.min(self.search_buf.len());
        let nul_pos = self.search_buf[..len]
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(len);
        String::from_utf8_lossy(&self.search_buf[..nul_pos]).into_owned()
    }

    pub fn set_search_query(&mut self, query: &str) {
        let max_bytes = self.search_buf.len().saturating_sub(1);
        let mut copy_len = query.len().min(max_bytes);
        while copy_len > 0 && !query.is_char_boundary(copy_len) {
            copy_len -= 1;
        }
        self.search_buf.fill(0);
        self.search_buf[..copy_len].copy_from_slice(&query.as_bytes()[..copy_len]);
        self.search_len = copy_len;
    }

    pub fn set_status(&mut self, text: String, is_error: bool) {
        self.status_text = text;
        self.status_is_error = is_error;
    }
}

/// Actions emitted by a single frame of the Spawner UI for the plugin runtime to execute.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct UiFrameActions {
    pub request_refresh: bool,
    pub spawn_ids: Vec<String>,
}

/// Truncate `text` to at most `max_chars` Unicode scalar values, appending `"..."` when shortened.
pub fn truncate_cell_text(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if max_chars == 0 {
        return String::new();
    }
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    if max_chars <= 3 {
        return ".".repeat(max_chars);
    }
    let prefix: String = trimmed.chars().take(max_chars - 3).collect();
    format!("{}...", prefix.trim_end())
}

/// Return a compact category subtitle for an item card only when viewing the unfiltered `"All"`
/// tab; omit the subtitle when already filtered to a single category to avoid visual clutter.
pub const fn format_card_subtitle(
    item_category: ItemCategory,
    selected_category: ItemCategory,
) -> Option<&'static str> {
    match selected_category {
        ItemCategory::All => Some(item_category.label()),
        _ => None,
    }
}

struct TopBarCtx<'a> {
    state: &'a mut SpawnerUiState,
    request_refresh: &'a mut bool,
}

unsafe extern "C" fn draw_top_bar_cb(ui: *mut c_void, api: *const UiApi, user_data: *mut c_void) {
    unsafe {
        let ctx = &mut *(user_data as *mut TopBarCtx<'_>);
        let api = &*api;

        let search_lbl = c"Search";
        let _ = (api.text_input)(
            ui,
            search_lbl.as_ptr(),
            ctx.state.search_buf.as_mut_ptr(),
            ctx.state.search_buf.len(),
            &mut ctx.state.search_len,
        );
        if (api.button)(ui, c"Refresh".as_ptr()) != 0 {
            *ctx.request_refresh = true;
        }
        let _ = (api.checkbox)(ui, c"Show Hidden".as_ptr(), &mut ctx.state.show_hidden);
    }
}

struct CategoryBarCtx<'a> {
    selected: &'a mut ItemCategory,
}

unsafe extern "C" fn draw_category_bar_cb(
    ui: *mut c_void,
    api: *const UiApi,
    user_data: *mut c_void,
) {
    unsafe {
        let ctx = &mut *(user_data as *mut CategoryBarCtx<'_>);
        let api = &*api;

        for cat in ItemCategory::ALL_TABS {
            let lbl = to_cstring(cat.label());
            let is_selected = u8::from(*ctx.selected == cat);
            if (api.selectable_tab)(ui, lbl.as_ptr(), is_selected) != 0 {
                *ctx.selected = cat;
            }
        }
    }
}

struct PagerBarCtx<'a> {
    summary: CString,
    page: &'a mut usize,
    total_pages: usize,
}

unsafe extern "C" fn draw_pager_bar_cb(ui: *mut c_void, api: *const UiApi, user_data: *mut c_void) {
    unsafe {
        let ctx = &mut *(user_data as *mut PagerBarCtx<'_>);
        let api = &*api;

        (api.colored_label)(ui, 152, 160, 178, ctx.summary.as_ptr());
        if ctx.total_pages > 1 {
            if (api.button)(ui, c"Prev".as_ptr()) != 0 && *ctx.page > 0 {
                *ctx.page -= 1;
            }
            let page_lbl = to_cstring(&format!("Page {} / {}", *ctx.page + 1, ctx.total_pages));
            (api.colored_label)(ui, 180, 188, 204, page_lbl.as_ptr());
            if (api.button)(ui, c"Next".as_ptr()) != 0 && *ctx.page + 1 < ctx.total_pages {
                *ctx.page += 1;
            }
        }
    }
}

struct ItemCardCtx {
    id: String,
    icon: Option<CachedIcon>,
    display_name: CString,
    subtitle: Option<CString>,
    spawn_clicked: bool,
}

unsafe extern "C" fn draw_item_card_cb(ui: *mut c_void, api: *const UiApi, user_data: *mut c_void) {
    unsafe {
        let ctx = &mut *(user_data as *mut ItemCardCtx);
        let api = &*api;

        let (srv_ptr, draw_w, draw_h, [u0, v0, u1, v1]) = match ctx.icon {
            Some(ic) => {
                let (w, h) = fit_icon_dimensions(ICON_SIZE, ic.aspect);
                (ic.srv_ptr as *mut c_void, w, h, ic.uv)
            }
            None => (
                core::ptr::null_mut(),
                ICON_SIZE,
                ICON_SIZE,
                [0.0, 0.0, 1.0, 1.0],
            ),
        };
        (api.draw_native_texture)(ui, srv_ptr, draw_w, draw_h, u0, v0, u1, v1);
        (api.colored_label)(ui, 232, 236, 244, ctx.display_name.as_ptr());
        if let Some(subtitle) = &ctx.subtitle {
            (api.colored_label)(ui, 134, 142, 162, subtitle.as_ptr());
        }

        if (api.button)(ui, c"Spawn".as_ptr()) != 0 {
            ctx.spawn_clicked = true;
        }
    }
}

struct GridRowCtx {
    cells: [Option<ItemCardCtx>; GRID_COLUMNS],
}

unsafe extern "C" fn draw_grid_row_cb(
    ui: *mut c_void,
    api: *const UiApi,
    col_idx: usize,
    user_data: *mut c_void,
) {
    unsafe {
        let ctx = &mut *(user_data as *mut GridRowCtx);
        let api = &*api;

        if let Some(Some(card_ctx)) = ctx.cells.get_mut(col_idx) {
            (api.card_begin)(
                ui,
                draw_item_card_cb,
                (card_ctx as *mut ItemCardCtx).cast::<c_void>(),
            );
        }
    }
}

/// Render the `"Spawner"` overlay tab via `api`, returning any user-triggered actions.
///
/// `icon_resolver` is invoked ONLY for the currently visible paginated cards (`<= ITEMS_PER_PAGE`).
///
/// # Safety
/// `ui` and `api` must be valid overlay callback pointers for the current frame.
pub unsafe fn draw_spawner_tab_inner<F>(
    ui: *mut c_void,
    api: &UiApi,
    state: &mut SpawnerUiState,
    entries: &[CatalogEntry],
    catalog_indexed: bool,
    mut icon_resolver: F,
) -> UiFrameActions
where
    F: FnMut(&str) -> Option<CachedIcon>,
{
    unsafe {
        let mut actions = UiFrameActions::default();

        // 1. Top search / Refresh / Show Hidden bar.
        let mut top_ctx = TopBarCtx {
            state,
            request_refresh: &mut actions.request_refresh,
        };
        (api.horizontal_begin)(
            ui,
            draw_top_bar_cb,
            (&mut top_ctx as *mut TopBarCtx<'_>) as *mut c_void,
        );

        // 2. Category tab bar.
        let mut cat_ctx = CategoryBarCtx {
            selected: &mut state.selected_category,
        };
        (api.horizontal_begin)(
            ui,
            draw_category_bar_cb,
            (&mut cat_ctx as *mut CategoryBarCtx<'_>) as *mut c_void,
        );

        let query = state.search_query();
        let query_key = (query.clone(), state.selected_category, state.show_hidden);
        if state.last_query_key != query_key {
            state.page = 0;
            state.last_query_key = query_key;
        }

        let hits: Vec<SearchHit<'_>> = query_catalog(
            entries,
            &query,
            state.selected_category,
            state.show_hidden != 0,
        );
        let total_pages = hits.len().div_ceil(ITEMS_PER_PAGE).max(1);
        if state.page >= total_pages {
            state.page = total_pages - 1;
        }

        // 3. Summary & pagination bar.
        let summary_text = if entries.is_empty() && !catalog_indexed {
            "Catalog not indexed yet — enter a world or click Refresh.".to_string()
        } else if query.trim().is_empty() {
            format!("{} items ({} total in catalog)", hits.len(), entries.len())
        } else {
            format!("{} matches for \"{}\"", hits.len(), query.trim())
        };
        let mut pager_ctx = PagerBarCtx {
            summary: to_cstring(&summary_text),
            page: &mut state.page,
            total_pages,
        };
        (api.horizontal_begin)(
            ui,
            draw_pager_bar_cb,
            (&mut pager_ctx as *mut PagerBarCtx<'_>) as *mut c_void,
        );

        if !state.status_text.is_empty() {
            let status_c = to_cstring(&state.status_text);
            let (r, g, b) = if state.status_is_error {
                (238, 108, 108)
            } else {
                (116, 214, 146)
            };
            (api.colored_label)(ui, r, g, b, status_c.as_ptr());
        }

        (api.separator)(ui);

        if hits.is_empty() {
            let empty_msg = if entries.is_empty() {
                c"No items indexed yet."
            } else {
                c"No matching items."
            };
            (api.colored_label)(ui, 142, 150, 168, empty_msg.as_ptr() as *const c_char);
            return actions;
        }

        // 4. Visible page rendered as a 4-column grid of uniform item cards
        //    (lazy icon resolution ONLY for visible cards).
        let start = state.page * ITEMS_PER_PAGE;
        let end = (start + ITEMS_PER_PAGE).min(hits.len());
        for row_hits in hits[start..end].chunks(GRID_COLUMNS) {
            let mut cells: [Option<ItemCardCtx>; GRID_COLUMNS] = [None, None, None, None];
            for (col, hit) in row_hits.iter().enumerate() {
                let entry = hit.entry;
                let icon = icon_resolver(&entry.id);
                let title = truncate_cell_text(&entry.display_name, MAX_CARD_TITLE_CHARS);
                let subtitle =
                    format_card_subtitle(entry.category, state.selected_category).map(to_cstring);
                cells[col] = Some(ItemCardCtx {
                    id: entry.id.clone(),
                    icon,
                    display_name: to_cstring(&title),
                    subtitle,
                    spawn_clicked: false,
                });
            }
            let mut row_ctx = GridRowCtx { cells };
            (api.columns)(
                ui,
                GRID_COLUMNS,
                draw_grid_row_cb,
                (&mut row_ctx as *mut GridRowCtx).cast::<c_void>(),
            );
            for card in row_ctx.cells.into_iter().flatten() {
                if card.spawn_clicked {
                    actions.spawn_ids.push(card.id);
                }
            }
        }

        actions
    }
}
