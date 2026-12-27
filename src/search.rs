//! Pure-Rust catalog search, ranking, category filtering, and sibling related-item expansion.

#![forbid(unsafe_code)]

use crate::catalog::{CatalogEntry, ItemCategory};
use std::collections::{HashMap, HashSet};

/// Single visible result returned by [`query_catalog`].
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct SearchHit<'a> {
    pub entry: &'a CatalogEntry,
    /// `true` when emitted immediately after a matched item because of a bidirectional `related_ids` link.
    pub is_related_sibling: bool,
}

fn match_rank(entry: &CatalogEntry, query_lower: &str) -> Option<u8> {
    let id_lower = entry.id.to_ascii_lowercase();
    let name_lower = entry.display_name.to_ascii_lowercase();

    if id_lower == query_lower || name_lower == query_lower {
        return Some(0);
    }
    if name_lower.starts_with(query_lower) || id_lower.starts_with(query_lower) {
        return Some(1);
    }
    if name_lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|tok| tok.starts_with(query_lower))
        || id_lower
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|tok| tok.starts_with(query_lower))
    {
        return Some(2);
    }
    if name_lower.contains(query_lower) || id_lower.contains(query_lower) {
        return Some(3);
    }
    None
}

/// Filter and rank catalog entries by `query`, `category`, and `show_hidden`.
///
/// - When `query` is empty, filters by `category` and `show_hidden`, preserving catalog order.
/// - When `query` is non-empty, matches case-insensitively on both `id` and `display_name`
///   (ranked exact -> prefix -> token prefix -> substring) and immediately emits each matched
///   item's deduplicated `related_ids` right beside it as identical sibling item cards.
pub fn query_catalog<'a>(
    entries: &'a [CatalogEntry],
    query: &str,
    category: ItemCategory,
    show_hidden: bool,
) -> Vec<SearchHit<'a>> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return entries
            .iter()
            .filter(|e| show_hidden || e.displayed_on_screen)
            .filter(|e| category == ItemCategory::All || e.category == category)
            .map(|entry| SearchHit {
                entry,
                is_related_sibling: false,
            })
            .collect();
    }

    let query_lower = trimmed.to_ascii_lowercase();
    let mut id_to_entry: HashMap<&'a str, &'a CatalogEntry> = HashMap::with_capacity(entries.len());
    let mut direct_matches: Vec<(u8, &'a CatalogEntry)> = Vec::new();

    for entry in entries {
        id_to_entry.insert(entry.id.as_str(), entry);
        if !show_hidden && !entry.displayed_on_screen {
            continue;
        }
        if category != ItemCategory::All && entry.category != category {
            continue;
        }
        if let Some(rank) = match_rank(entry, &query_lower) {
            direct_matches.push((rank, entry));
        }
    }

    direct_matches.sort_by(|(ra, a), (rb, b)| {
        ra.cmp(rb)
            .then_with(|| {
                a.display_name
                    .to_ascii_lowercase()
                    .cmp(&b.display_name.to_ascii_lowercase())
            })
            .then_with(|| a.id.cmp(&b.id))
    });

    let mut out = Vec::with_capacity(direct_matches.len());
    let mut seen: HashSet<&'a str> = HashSet::with_capacity(direct_matches.len() * 2);

    for (_, matched) in direct_matches {
        if seen.insert(matched.id.as_str()) {
            out.push(SearchHit {
                entry: matched,
                is_related_sibling: false,
            });
        }
        for rel_id in &matched.related_ids {
            if let Some(&rel_entry) = id_to_entry.get(rel_id.as_str()) {
                if !show_hidden && !rel_entry.displayed_on_screen {
                    continue;
                }
                if seen.insert(rel_entry.id.as_str()) {
                    out.push(SearchHit {
                        entry: rel_entry,
                        is_related_sibling: true,
                    });
                }
            }
        }
    }

    out
}
