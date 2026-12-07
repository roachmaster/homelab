//! Local command sum, kind catalog, discovery metadata, and dispatch output.
#[cfg(feature = "disk")]
use crate::disk::DiskCommand;
#[cfg(feature = "disk")]
use forge_clients::disk::DiskResponse;
use forge_clients::node::{NodeCommand, NodeResponse};
use forge_core::command::CommandDescriptor;
use forge_core::ingress::{Payload, RouteKey};

forge_macros::render_template!(
    "control-plane/forge-local/resources/command_kinds.yaml",
    "control-plane/forge-local/templates/command_kinds.tmpl",
    "control-plane/forge-local/resources/command_kinds.schema.yaml",
);
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Commands,
    Node(NodeCommand),
    #[cfg(feature = "jenkins")]
    Jenkins(crate::jenkins::JenkinsCommand),
    #[cfg(feature = "jobs")]
    Jobs(crate::jobs::JobCommand),
    #[cfg(feature = "disk")]
    Disk(DiskCommand),
}
impl Payload for Command {
    type Kind = CommandKind;
    fn kind(&self) -> CommandKind {
        match self {
            Self::Commands => CommandKind::Commands,
            Self::Node(NodeCommand::Info) => CommandKind::NodeInfo,
            Self::Node(NodeCommand::Status) => CommandKind::NodeStatus,
            #[cfg(feature = "jenkins")]
            Self::Jenkins(command) => command.kind(),
            #[cfg(feature = "jobs")]
            Self::Jobs(command) => match command {
                crate::jobs::JobCommand::Submit { .. } => CommandKind::JobSubmit,
                crate::jobs::JobCommand::Inspect { .. } => CommandKind::JobInspect,
                crate::jobs::JobCommand::List => CommandKind::JobList,
                crate::jobs::JobCommand::Step { .. } => CommandKind::JobStep,
                crate::jobs::JobCommand::Cancel { .. } => CommandKind::JobCancel,
            },
            #[cfg(feature = "disk")]
            Self::Disk(command) => command.kind(),
        }
    }
}

/// Added by the same successful binding operation that registers its route.
/// This is presentation/codec metadata, never a permission or service lookup key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandInfo {
    pub route: RouteKey,
    pub kind: CommandKind,
    pub descriptor: &'static CommandDescriptor,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    Commands(Vec<CommandInfo>),
    Node(NodeResponse),
    #[cfg(feature = "jenkins")]
    Jenkins(forge_ci_common::Response),
    #[cfg(feature = "jobs")]
    Jobs(crate::jobs::JobOutput),
    #[cfg(feature = "disk")]
    Disk(DiskResponse),
}
