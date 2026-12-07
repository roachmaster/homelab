//! Bounded row-page cost accounting and hierarchy inclusion helpers.
//! Generic pagination primitives live in [`forge_ui::paging`] and are re-exported
//! here with `forge-ide-ui`'s concrete [`crate::view::RowAction`].

use crate::view::RowAction;

pub(super) use forge_ui::paging::{included_ancestors as included, page_rows as page};
#[cfg(test)]
pub(super) use forge_ui::paging::{row_cost, LIST_BYTE_BUDGET};

pub(in crate::model) type RowPage = forge_ui::paging::RowPage<RowAction>;
