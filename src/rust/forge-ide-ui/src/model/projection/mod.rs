//! Bounded report projections. All matching, hierarchy, selection and row-action
//! context lives here; generated DOM primitives only display these typed values.

mod format;
mod pages;
mod paging;
mod render;

#[cfg(test)]
mod tests;

pub use format::name_label;
pub(super) use paging::RowPage;
