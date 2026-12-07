//! Cargo.toml rendering for the generated output crate.

use crate::design_forge::model::CrateSpec;

/// Default `Cargo.toml` emitted when no `crate.json` exists in the design store.
pub const CARGO_TOML_DEFAULT: &str = "[package]\n\
name = \"house-animals\"\n\
version = \"0.1.0\"\n\
edition = \"2021\"\n";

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
