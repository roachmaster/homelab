//! Bounded report projections. All matching, hierarchy, selection and row-action
//! context lives here; generated DOM primitives only display these typed values.
use super::*;

// Five lists total at most 0.9375 MiB. JSON-escaped catalog choices occupy < 4 MiB
// at existing bounds, leaving room under the 8 MiB ABI cap for selected details,
// text/input/button bindings and effect/error envelopes. A complete selected
// ancestor path can itself occupy up to 65 * 4096 * 7 JSON bytes. Each row is costed with
// a conservative fixed allowance covering every numeric field and repeated key.
const LIST_BYTE_BUDGET: usize = 192 * 1024;
const ROW_FIXED_BYTES: usize = 1280;

pub(super) struct RowPage {
    pub rows: Vec<RowView>,
    pub(super) total: usize,
    offset: usize,
    matches: usize,
}
impl RowPage {
    pub fn more(&self) -> bool {
        self.offset + self.rows.len() < self.total
    }
    pub(super) fn range(&self) -> String {
        if self.total == 0 {
            "0 rows".into()
        } else {
            format!(
                "Rows {}–{} of {}",
                self.offset + 1,
                self.offset + self.rows.len(),
                self.total
            )
        }
    }
}
fn json_text_bytes(value: &str) -> usize {
    2 + value
        .bytes()
        .map(|b| match b {
            b'"' | b'\\' => 2,
            0..=31 => 6,
            _ => 1,
        })
        .sum::<usize>()
}
fn row_cost(row: &RowView) -> usize {
    ROW_FIXED_BYTES
        + json_text_bytes(&row.label)
        + json_text_bytes(&row.secondary)
        + json_text_bytes(&row.glyph)
        + json_text_bytes(row.kind_label)
}
pub(super) fn page(
    rows: impl IntoIterator<Item = RowView>,
    total: usize,
    matches: usize,
    window: &RowWindow,
) -> RowPage {
    let mut budget = LIST_BYTE_BUDGET;
    let rows = rows
        .into_iter()
        .skip(window.offset)
        .take(PAGE_ROWS)
        .take_while(|row| {
            let cost = row_cost(row);
            if cost > budget {
                false
            } else {
                budget -= cost;
                true
            }
        })
        .collect();
    RowPage {
        rows,
        total,
        offset: window.offset,
        matches,
    }
}
/// Match names across the full accepted hierarchy first; include each match's
/// ancestors, not its unrelated siblings. Empty filters preserve normal browsing.
pub(super) fn included(
    parents: impl IntoIterator<Item = Option<u32>>,
    matches: &[bool],
) -> Vec<bool> {
    let parents: Vec<_> = parents.into_iter().collect();
    let mut keep = matches.to_vec();
    for i in (0..keep.len()).rev() {
        if keep[i] {
            if let Some(parent) = parents[i] {
                keep[parent as usize] = true;
            }
        }
    }
    keep
}

mod format;
mod pages;
mod render;

pub use format::name_label;
use format::*;

#[cfg(test)]
mod tests;
