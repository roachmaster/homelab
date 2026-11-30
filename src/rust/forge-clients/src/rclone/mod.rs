//! Bounded `rclone` client facade over [`crate::process`].

mod helpers;
pub use helpers::RcloneLocation;

forge_macros::render_template!(
    "forge-clients/resources/rclone.yaml",
    "forge-clients/templates/tool_family.tmpl",
    "forge-clients/resources/tool_family.schema.yaml"
);
