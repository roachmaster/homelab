//! Bounded `ssh` and `scp` client facade over [`crate::process`].

mod helpers;
pub use helpers::{ScpRemote, SshTransportOptions, StrictHostKeyChecking};

forge_macros::render_template!(
    "forge-clients/resources/ssh.yaml",
    "forge-clients/templates/tool_family.tmpl",
    "forge-clients/resources/tool_family.schema.yaml"
);
