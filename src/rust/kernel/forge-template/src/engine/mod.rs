//! Template syntax parsing, conservative static typing, and bounded rendering.

mod expression;
mod parser;
mod render;
mod template;
mod typing;

pub use template::{render, render_with_methods, Template};
