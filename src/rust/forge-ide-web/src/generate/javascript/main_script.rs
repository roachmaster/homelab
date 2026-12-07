//! Assembles the generated browser `main.js` script from DOM and runtime parts.

use super::{main_dom, main_runtime};

pub(crate) fn main_js() -> String {
    let mut out = String::with_capacity(main_dom::PART.len() + main_runtime::PART.len());
    out.push_str(main_dom::PART);
    out.push_str(main_runtime::PART);
    out
}
