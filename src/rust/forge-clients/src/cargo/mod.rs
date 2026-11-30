//! Bounded `cargo` client facade over [`crate::process`].

mod helpers;
pub use helpers::{CargoFeatures, CargoPackageSelection};

forge_macros::render_template!(
    "forge-clients/resources/cargo.yaml",
    "forge-clients/templates/tool_family.tmpl",
    "forge-clients/resources/tool_family.schema.yaml"
);
