//! Sanitized Markdown rendering for Forge chat and verified source previews.

mod render;

#[cfg(test)]
mod tests;

pub use render::{render_markdown, render_markdown_file};
pub(crate) use render::MAX_RENDERED_HTML_BYTES;
