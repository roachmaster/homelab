//! Compile-time template expansion: macro argument parsing, workspace file reads, and rendering.

mod args;
mod pipeline;
mod workspace;

pub(crate) use pipeline::render_template;
