//! Pure packet assembly, output parsing, and mechanical hallucination tripwires.

mod packet;
mod parsing;
mod tripwire;

#[cfg(test)]
mod tests;

pub use packet::{build_lean_repair_packet, build_packet, ANSWER, SYSTEM_PROMPT};
pub use parsing::{split_needs, strip_fences};
pub use tripwire::{find_invented_modules, find_loop_line};

use crate::model::CrateSpec;

/// Default `Cargo.toml` emitted when no `crate.json` exists in the design store.
pub const CARGO_TOML_DEFAULT: &str = "[package]\n\
name = \"house-animals\"\n\
version = \"0.1.0\"\n\
edition = \"2021\"\n";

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

/// Render `Cargo.toml` for the generated output crate.
pub fn cargo_toml_content(spec: Option<&CrateSpec>) -> String {
    match spec {
        None => CARGO_TOML_DEFAULT.to_string(),
        Some(spec) => {
            let mut lines = vec![
                "[package]".to_string(),
                format!("name = \"{}\"", spec.package),
                "version = \"0.1.0\"".to_string(),
                format!("edition = \"{}\"", spec.edition),
                String::new(),
                "[dependencies]".to_string(),
            ];
            lines.extend(spec.dependencies.iter().cloned());
            let mut out = lines.join("\n");
            out.push('\n');
            out
        }
    }
}

/// Truncate a string to at most `max_chars` Unicode scalar values.
pub(crate) fn truncate_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}
