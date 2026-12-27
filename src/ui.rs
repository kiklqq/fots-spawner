//! Minimalist `"Spawner"` overlay tab built with `fots_modloader_sdk::ui::Ui` (`#![forbid(unsafe_code)]`).
//!
//! Renders items as a crisp 4-column grid of uniform cards with pagination (`ITEMS_PER_PAGE = 12`,
//! 3 rows x 4 columns) so all rows fit cleanly without bottom clipping, only visible cards request
//! lazy DX11 preview icons, and sprites preserve their true aspect ratio inside uniform tiles.

#![forbid(unsafe_code)]

use crate::catalog::{CatalogEntry, ItemCategory};
use crate::icons::{CachedIcon, fit_icon_dimensions};
use crate::search::{SearchHit, query_catalog};
use fots_modloader_sdk::prelude::{Color32, Ui};

/// Number of item cards rendered per grid row.
pub const GRID_COLUMNS: usize = 4;
/// Number of item cards displayed per page (multiple of [`GRID_COLUMNS`]: 3 rows x 4 columns).
pub const ITEMS_PER_PAGE: usize = 12;
/// Uniform preview icon tile side length (points) centered inside each grid cell card.
pub const ICON_SIZE: f32 = 64.0;
/// Maximum character length for a grid card title before ellipsis truncation.
const MAX_CARD_TITLE_CHARS: usize = 20;

const COLOR_SUMMARY: Color32 = Color32::rgb(152, 160, 178);
const COLOR_PAGE: Color32 = Color32::rgb(180, 188, 204);
const COLOR_TITLE: Color32 = Color32::rgb(232, 236, 244);
const COLOR_SUBTITLE: Color32 = Color32::rgb(134, 142, 162);
const COLOR_EMPTY: Color32 = Color32::rgb(142, 150, 168);
const COLOR_STATUS_OK: Color32 = Color32::rgb(116, 214, 146);
const COLOR_STATUS_ERR: Color32 = Color32::rgb(238, 108, 108);

/// Persistent UI interaction state for the `"Spawner"` overlay tab.
pub struct SpawnerUiState {
    pub search_query: String,
    pub selected_category: ItemCategory,
    pub show_hidden: bool,
    pub page: usize,
    last_query_key: (String, ItemCategory, bool),
    pub status_text: String,
    pub status_is_error: bool,
}

impl Default for SpawnerUiState {
    fn default() -> Self {
        Self {
            search_query: String::new(),
            selected_category: ItemCategory::All,
            show_hidden: false,
            page: 0,
            last_query_key: (String::new(), ItemCategory::All, false),
            status_text: String::new(),
            status_is_error: false,
        }
    }
}

impl SpawnerUiState {
    pub fn search_query(&self) -> &str {
        &self.search_query
    }

    pub fn set_search_query(&mut self, query: &str) {
        self.search_query.clear();
        self.search_query.push_str(query);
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

struct ItemCardView {
    id: String,
    icon: Option<CachedIcon>,
    title: String,
    subtitle: Option<&'static str>,
}

/// Render the `"Spawner"` overlay tab via [`Ui`], returning any user-triggered actions.
///
/// `icon_resolver` is invoked ONLY for the currently visible paginated cards (`<= ITEMS_PER_PAGE`).
pub fn draw_spawner_tab_inner<F>(
    ui: &mut Ui<'_>,
    state: &mut SpawnerUiState,
    entries: &[CatalogEntry],
    catalog_indexed: bool,
    mut icon_resolver: F,
) -> UiFrameActions
where
    F: FnMut(&str) -> Option<CachedIcon>,
{
    let mut actions = UiFrameActions::default();

    // 1. Top search / Refresh / Show Hidden bar.
    ui.horizontal(|ui| {
        ui.text_edit("Search", &mut state.search_query);
        if ui.button("Refresh") {
            actions.request_refresh = true;
        }
        ui.checkbox("Show Hidden", &mut state.show_hidden);
    });

    // 2. Category tab bar.
    ui.horizontal(|ui| {
        for cat in ItemCategory::ALL_TABS {
            if ui.selectable_tab(cat.label(), state.selected_category == cat) {
                state.selected_category = cat;
            }
        }
    });

    let query_key = (
        state.search_query.clone(),
        state.selected_category,
        state.show_hidden,
    );
    if state.last_query_key != query_key {
        state.page = 0;
        state.last_query_key = query_key;
    }

    let hits: Vec<SearchHit<'_>> = query_catalog(
        entries,
        &state.search_query,
        state.selected_category,
        state.show_hidden,
    );
    let total_pages = hits.len().div_ceil(ITEMS_PER_PAGE).max(1);
    if state.page >= total_pages {
        state.page = total_pages - 1;
    }

    // 3. Summary & pagination bar.
    let summary_text = if entries.is_empty() && !catalog_indexed {
        "Catalog not indexed yet — enter a world or click Refresh.".to_string()
    } else if state.search_query.trim().is_empty() {
        format!("{} items ({} total in catalog)", hits.len(), entries.len())
    } else {
        format!(
            "{} matches for \"{}\"",
            hits.len(),
            state.search_query.trim()
        )
    };
    ui.horizontal(|ui| {
        ui.colored_label(COLOR_SUMMARY, &summary_text);
        if total_pages > 1 {
            if ui.button("Prev") && state.page > 0 {
                state.page -= 1;
            }
            ui.colored_label(
                COLOR_PAGE,
                &format!("Page {} / {}", state.page + 1, total_pages),
            );
            if ui.button("Next") && state.page + 1 < total_pages {
                state.page += 1;
            }
        }
    });

    ui.separator();

    if hits.is_empty() {
        let empty_msg = if entries.is_empty() {
            "No items indexed yet."
        } else {
            "No matching items."
        };
        ui.colored_label(COLOR_EMPTY, empty_msg);
    } else {
        // 4. Visible page rendered as a 4-column grid of uniform item cards
        //    (lazy icon resolution ONLY for visible cards).
        let start = state.page * ITEMS_PER_PAGE;
        let end = (start + ITEMS_PER_PAGE).min(hits.len());
        for row_hits in hits[start..end].chunks(GRID_COLUMNS) {
            let mut cells: [Option<ItemCardView>; GRID_COLUMNS] = [None, None, None, None];
            for (col, hit) in row_hits.iter().enumerate() {
                let entry = hit.entry;
                cells[col] = Some(ItemCardView {
                    id: entry.id.clone(),
                    icon: icon_resolver(&entry.id),
                    title: truncate_cell_text(&entry.display_name, MAX_CARD_TITLE_CHARS),
                    subtitle: format_card_subtitle(entry.category, state.selected_category),
                });
            }

            ui.columns(GRID_COLUMNS, |col, ui| {
                if let Some(card) = cells.get(col).and_then(|c| c.as_ref()) {
                    ui.card(|ui| {
                        let (tex, draw_size) = match card.icon {
                            Some(ic) => {
                                (Some(ic.texture), fit_icon_dimensions(ICON_SIZE, ic.aspect))
                            }
                            None => (None, (ICON_SIZE, ICON_SIZE)),
                        };
                        ui.native_texture(tex, draw_size);
                        ui.colored_label(COLOR_TITLE, &card.title);
                        if let Some(subtitle) = card.subtitle {
                            ui.colored_label(COLOR_SUBTITLE, subtitle);
                        }
                        // Stable per-item egui ID prevents first-click / layout-shift drops.
                        if ui.button_id("Spawn", &card.id) {
                            actions.spawn_ids.push(card.id.clone());
                        }
                    });
                }
            });
        }
    }

    // Render status footer below the grid so appearing/updating status text never shifts buttons
    // downward under the user's cursor between clicks.
    if !state.status_text.is_empty() {
        let color = if state.status_is_error {
            COLOR_STATUS_ERR
        } else {
            COLOR_STATUS_OK
        };
        ui.colored_label(color, &state.status_text);
    }

    actions
}
