//! Pure packet assembly, output parsing, mechanical hallucination tripwires,
//! and Cargo.toml rendering.

mod manifest;
mod packet;
mod parsing;
mod tripwire;

#[cfg(test)]
mod tests;

pub use manifest::{cargo_toml_content, CARGO_TOML_DEFAULT};
pub use packet::{build_lean_repair_packet, build_packet, ANSWER, SYSTEM_PROMPT};
pub use parsing::{split_needs, strip_fences};
pub use tripwire::{find_invented_modules, find_loop_line};

/// Approximate token count matching Python `round(len(text) / 4)` (round-half-to-even).
pub fn approx_tokens(text: &str) -> usize {
    let chars = text.chars().count();
    let q = chars / 4;
    let r = chars % 4;
    match r {
        0 | 1 => q,
        2 => {
            if q.is_multiple_of(2) {
                q
            } else {
                q + 1
            }
        }
        _ => q + 1,
    }
}

/// Truncate a string to at most `max_chars` Unicode scalar values.
pub(crate) fn truncate_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}
