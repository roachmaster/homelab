#[cfg(feature = "disk")]
use crate::DiskCommand;
use crate::{Command, CommandInfo, CommandKind, NodeCommand};
use std::ffi::OsString;
#[cfg(feature = "disk")]
use std::path::PathBuf;

/// Decode only the operation selected by registered header metadata. This pure
/// mapping does not execute a task/client; the application bridge checks again.
pub fn decode(info: &CommandInfo, args: &[OsString]) -> Result<Command, String> {
    match info.kind {
        #[cfg(feature = "jenkins")]
        CommandKind::JenkinsStatus
        | CommandKind::JenkinsJobs
        | CommandKind::JenkinsQueueList
        | CommandKind::JenkinsRecentBuilds
        | CommandKind::JenkinsBuildPage
        | CommandKind::JenkinsStopBuild
        | CommandKind::JenkinsBuild
        | CommandKind::JenkinsQueue
        | CommandKind::JenkinsBuildStatus
        | CommandKind::JenkinsCancel => crate::terminal::jenkins::decode(info.kind, args),
        #[cfg(feature = "jobs")]
        CommandKind::JobSubmit
        | CommandKind::JobInspect
        | CommandKind::JobList
        | CommandKind::JobStep
        | CommandKind::JobCancel => crate::terminal::jobs::decode(info.kind, args),
        CommandKind::Commands => {
            no_arguments(args)?;
            Ok(Command::Commands)
        }
        CommandKind::NodeInfo => {
            no_arguments(args)?;
            Ok(Command::Node(NodeCommand::Info))
        }
        CommandKind::NodeStatus => {
            no_arguments(args)?;
            Ok(Command::Node(NodeCommand::Status))
        }
        #[cfg(feature = "disk")]
        CommandKind::DiskPwd => {
            no_arguments(args)?;
            Ok(Command::Disk(DiskCommand::Pwd))
        }
        #[cfg(feature = "disk")]
        CommandKind::DiskList => {
            if args.len() > 1 {
                return Err("disk.list takes zero or one path".into());
            }
            let path = args
                .first()
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."));
            nonempty_path(&path)?;
            Ok(Command::Disk(DiskCommand::List { path }))
        }
        #[cfg(feature = "disk")]
        CommandKind::DiskCd => Ok(Command::Disk(DiskCommand::ChangeDirectory {
            path: one_path(args)?,
        })),
        #[cfg(feature = "disk")]
        CommandKind::DiskPermissions => {
            let (follow_symlinks, paths) = if args.first().is_some_and(|arg| arg == "--no-follow") {
                (false, &args[1..])
            } else {
                (true, args)
            };
            Ok(Command::Disk(DiskCommand::Permissions {
                path: one_path(paths)?,
                follow_symlinks,
            }))
        }
    }
}
fn no_arguments(args: &[OsString]) -> Result<(), String> {
    if args.is_empty() {
        Ok(())
    } else {
        Err("this command takes no arguments".into())
    }
}
#[cfg(feature = "disk")]
fn one_path(args: &[OsString]) -> Result<PathBuf, String> {
    if args.len() != 1 {
        return Err("this command needs exactly one path".into());
    }
    let path = PathBuf::from(&args[0]);
    nonempty_path(&path)?;
    Ok(path)
}
#[cfg(feature = "disk")]
fn nonempty_path(path: &std::path::Path) -> Result<(), String> {
    if path.as_os_str().is_empty() {
        Err("path must not be empty".into())
    } else if path.as_os_str().as_encoded_bytes().first() == Some(&b'-') {
        Err("unknown option or flag-looking path; prefix a literal path with ./".into())
    } else {
        Ok(())
    }
}
