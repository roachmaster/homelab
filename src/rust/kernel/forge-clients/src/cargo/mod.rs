//! Bounded `cargo` client facade over [`crate::process`].

mod helpers;
pub use helpers::{CargoFeatures, CargoPackageSelection};

forge_macros::render_template!(
    "kernel/forge-clients/resources/cargo.yaml",
    "kernel/forge-clients/templates/tool_family.tmpl",
    "kernel/forge-clients/resources/tool_family.schema.yaml"
);
