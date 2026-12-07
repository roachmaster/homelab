//! Bounded `ssh` and `scp` client facade over [`crate::process`].

mod helpers;
pub use helpers::{ScpRemote, SshTransportOptions, StrictHostKeyChecking};

forge_macros::render_template!(
    "kernel/forge-clients/resources/ssh.yaml",
    "kernel/forge-clients/templates/tool_family.tmpl",
    "kernel/forge-clients/resources/tool_family.schema.yaml"
);
