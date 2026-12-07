//! Disk use-case preparation is outside the concrete filesystem client.
use super::{BootstrapError, Command, CommandKind, Output, RunError};
use crate::application::{descriptor_for, Bindings};
use forge_clients::disk::{DiskError, DiskRequest, DiskResponse};
use forge_core::io_client::IoClient;
use forge_core::task::Task;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiskCommand {
    Pwd,
    List {
        path: PathBuf,
    },
    ChangeDirectory {
        path: PathBuf,
    },
    Permissions {
        path: PathBuf,
        follow_symlinks: bool,
    },
}
impl DiskCommand {
    pub(super) fn kind(&self) -> CommandKind {
        match self {
            Self::Pwd => CommandKind::DiskPwd,
            Self::List { .. } => CommandKind::DiskList,
            Self::ChangeDirectory { .. } => CommandKind::DiskCd,
            Self::Permissions { .. } => CommandKind::DiskPermissions,
        }
    }
}
struct DiskTask<C> {
    client: C,
}

forge_macros::render_template!(
    "control-plane/forge-local/resources/disk_commands.yaml",
    "kernel/forge-core/templates/command_catalog.tmpl",
    "kernel/forge-core/resources/command_catalog.schema.yaml",
);

impl<C: IoClient<Request = DiskRequest, Response = DiskResponse, Error = DiskError>> Task
    for DiskTask<C>
{
    type Input = DiskCommand;
    type Output = DiskResponse;
    type Error = RunError;
    fn run(&self, command: DiskCommand) -> Result<DiskResponse, RunError> {
        let expected = command.kind();
        let request = match command {
            DiskCommand::Pwd => DiskRequest::Pwd,
            DiskCommand::List { path } => DiskRequest::List { path },
            DiskCommand::ChangeDirectory { path } => DiskRequest::ChangeDirectory { path },
            DiskCommand::Permissions {
                path,
                follow_symlinks,
            } => DiskRequest::Permissions {
                path,
                follow_symlinks,
            },
        };
        let response = self.client.execute(request).map_err(RunError::Disk)?;
        let matches = matches!(
            (&response, expected),
            (DiskResponse::WorkingDirectory(_), CommandKind::DiskPwd)
                | (DiskResponse::Listed(_), CommandKind::DiskList)
                | (DiskResponse::DirectoryChanged(_), CommandKind::DiskCd)
                | (DiskResponse::Permissions(_), CommandKind::DiskPermissions)
        );
        if matches {
            Ok(response)
        } else {
            Err(RunError::UnexpectedResponse)
        }
    }
}
pub(super) fn bind<C>(bindings: &mut Bindings, client: C) -> Result<(), BootstrapError>
where
    C: IoClient<Request = DiskRequest, Response = DiskResponse, Error = DiskError>
        + Clone
        + 'static,
{
    for (name, kind) in [
        ("disk.pwd", CommandKind::DiskPwd),
        ("disk.list", CommandKind::DiskList),
        ("disk.cd", CommandKind::DiskCd),
        ("disk.permissions", CommandKind::DiskPermissions),
    ] {
        let task = DiskTask {
            client: client.clone(),
        };
        bindings.register(
            descriptor_for(&task, name)?,
            kind,
            move |command, _| match command {
                Command::Disk(command) => task.run(command).map(Output::Disk),
                _ => Err(RunError::UnexpectedCommand),
            },
        )?;
    }
    Ok(())
}
