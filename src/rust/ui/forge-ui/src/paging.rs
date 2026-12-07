//! Bounded filter queries, local pagination windows, JSON row-cost accounting,
//! and hierarchy-inclusion helpers for tree/list projections.

use crate::{
    frame::{FrameError, MAX_FILTER_BYTES},
    view::RowView,
};

pub const PAGE_ROWS: usize = 256;

// Five lists total at most 0.9375 MiB. JSON-escaped choices leave ample room
// under the 8 MiB ABI cap for details, controls, and effect/error envelopes.
// Each row is costed with a conservative fixed allowance covering numeric
// fields and repeated keys.
pub const LIST_BYTE_BUDGET: usize = 192 * 1024;
const ROW_FIXED_BYTES: usize = 1280;

/// Literal case-sensitive search query bounded by UTF-8 bytes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BoundedQuery(String);

impl BoundedQuery {
    pub fn new(value: String) -> Result<Self, FrameError> {
        Self::with_limit(value, MAX_FILTER_BYTES)
    }

    pub fn with_limit(value: String, max_bytes: usize) -> Result<Self, FrameError> {
        if value.len() > max_bytes {
            Err(FrameError::Limit)
        } else {
            Ok(Self(value))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn matches(&self, name: &str) -> bool {
        name.contains(&self.0)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Bounded local pagination cursor with reversible page history.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RowWindow {
    pub offset: usize,
    pub history: Vec<usize>,
}

impl RowWindow {
    pub fn more<A>(&mut self, page: &RowPage<A>, maximum: usize) {
        if !page.more() || page.rows.is_empty() {
            return;
        }
        self.history.push(self.offset);
        self.offset = (self.offset + page.rows.len()).min(maximum);
    }

    pub fn previous(&mut self) {
        if let Some(offset) = self.history.pop() {
            self.offset = offset;
        }
    }

    pub fn has_previous(&self) -> bool {
        !self.history.is_empty()
    }
}

/// One bounded page of [`RowView`] items produced by [`page_rows`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowPage<A = ()> {
    pub rows: Vec<RowView<A>>,
    pub total: usize,
    pub offset: usize,
    pub matches: usize,
}

impl<A> RowPage<A> {
    pub fn more(&self) -> bool {
        self.offset + self.rows.len() < self.total
    }

    pub fn range(&self) -> String {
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

/// Conservative UTF-8 JSON byte length of a string literal including quotes.
pub fn json_text_bytes(value: &str) -> usize {
    2 + value
        .bytes()
        .map(|b| match b {
            b'"' | b'\\' => 2,
            0..=31 => 6,
            _ => 1,
        })
        .sum::<usize>()
}

/// Conservative serialized JSON byte cost estimate for a single [`RowView`].
pub fn row_cost<A>(row: &RowView<A>) -> usize {
    ROW_FIXED_BYTES
        + json_text_bytes(&row.label)
        + json_text_bytes(&row.secondary)
        + json_text_bytes(&row.glyph)
        + json_text_bytes(row.kind_label)
}

/// Slices a row stream to one page capped by both [`PAGE_ROWS`] and
/// [`LIST_BYTE_BUDGET`].
pub fn page_rows<A>(
    rows: impl IntoIterator<Item = RowView<A>>,
    total: usize,
    matches: usize,
    window: &RowWindow,
) -> RowPage<A> {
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

/// Marks every matching node and all of its ancestors in a preorder hierarchy
/// where every parent index precedes its children.
pub fn included_ancestors(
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::RowIcon;

    #[test]
    fn bounded_query_enforces_utf8_byte_limit() {
        let q = BoundedQuery::new("alpha".into()).unwrap();
        assert!(q.matches("prefix-alpha-suffix"));
        assert!(!q.is_empty());
        assert_eq!(
            BoundedQuery::new("x".repeat(MAX_FILTER_BYTES + 1)).unwrap_err(),
            FrameError::Limit
        );
    }

    #[test]
    fn paging_and_ancestors_work_on_generic_rows() {
        let rows: Vec<RowView> = (0..3)
            .map(|i| RowView {
                id: format!("row-{i}"),
                label: format!("Item {i}"),
                glyph: "•".into(),
                icon: RowIcon::Symbol,
                kind_label: "item",
                parent: None,
                secondary: String::new(),
                depth: 0,
                selected: false,
                expanded: None,
                action: (),
                toggle: None,
                summary: None,
            })
            .collect();
        let mut window = RowWindow::default();
        let page = page_rows(rows, 3, 3, &window);
        assert_eq!(page.rows.len(), 3);
        assert!(!page.more());
        assert_eq!(page.range(), "Rows 1–3 of 3");
        window.previous();
        assert!(!window.has_previous());

        let keep = included_ancestors([None, Some(0), Some(1)], &[false, false, true]);
        assert_eq!(keep, vec![true, true, true]);
    }
}
