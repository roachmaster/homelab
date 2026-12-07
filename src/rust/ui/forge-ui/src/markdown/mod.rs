//! Sanitized Markdown rendering for bounded UI text and verified source previews.

mod render;

#[cfg(test)]
mod tests;

pub use render::{render_markdown, render_markdown_file};
