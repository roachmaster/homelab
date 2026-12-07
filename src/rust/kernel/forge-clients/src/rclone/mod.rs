//! Bounded `rclone` client facade over [`crate::process`].

mod helpers;
pub use helpers::RcloneLocation;

forge_macros::render_template!(
    "kernel/forge-clients/resources/rclone.yaml",
    "kernel/forge-clients/templates/tool_family.tmpl",
    "kernel/forge-clients/resources/tool_family.schema.yaml"
);
