//! Application output presentation at the terminal boundary.
#[cfg(feature = "disk")]
use crate::terminal::parser::quote_os;
use crate::terminal::parser::safe_text;
#[cfg(feature = "disk")]
use crate::DiskResponse;
use crate::{NodeResponse, NodeState, Output};

/// Presentation stays at this adapter boundary. Native paths are quoted encoded
/// bytes (non-ASCII/control bytes escaped), never lossy-converted or executed.
pub fn format_output(output: Output) -> String {
    match output {
        #[cfg(feature = "jenkins")]
        Output::Jenkins(output) => crate::terminal::jenkins::format_output(output),
        #[cfg(feature = "jobs")]
        Output::Jobs(output) => crate::terminal::jobs::format_output(output),
        Output::Commands(commands) => crate::terminal::help::catalog(&commands),
        Output::Node(NodeResponse::Info(info)) => format!(
            "node_id={}\ntarget_os={}\ntarget_arch={}\n",
            safe_text(&info.id), safe_text(info.target_os), safe_text(info.target_arch)),
        Output::Node(NodeResponse::Status(status)) => {
            let observation = match status.state { NodeState::Responding => "responding" };
            format!(
            "node_id={}\nobservation={observation}\ninstance_uptime_ms={}\nscope=this node client answered; not OS uptime or overall health\n",
            safe_text(&status.id), status.instance_uptime.as_millis())
        },
        #[cfg(feature = "disk")]
        Output::Disk(DiskResponse::WorkingDirectory(path)) => format!("cwd={}\n", quote_os(path.as_os_str())),
        #[cfg(feature = "disk")]
        Output::Disk(DiskResponse::DirectoryChanged(path)) => format!("cwd={}\n", quote_os(path.as_os_str())),
        #[cfg(feature = "disk")]
        Output::Disk(DiskResponse::Listed(listing)) => {
            let mut output = format!("directory={}\n", quote_os(listing.directory.as_os_str()));
            for entry in listing.entries {
                output.push_str(&format!("{:?}\t{}\treadonly={}\tmode={}\t{}\n",
                    entry.kind, entry.size_bytes, entry.permissions.readonly,
                    mode_text(entry.permissions.unix_mode), quote_os(&entry.name)));
            }
            output
        }
        #[cfg(feature = "disk")]
        Output::Disk(DiskResponse::Permissions(inspection)) => format!(
            "path={}\nkind={:?}\nreadonly={}\nunix_mode={}\nmetadata_only=true; not effective access authorization\n",
            quote_os(inspection.path.as_os_str()), inspection.kind,
            inspection.permissions.readonly, mode_text(inspection.permissions.unix_mode)),
    }
}
#[cfg(feature = "disk")]
fn mode_text(mode: Option<u32>) -> String {
    mode.map_or_else(|| "unavailable".into(), |value| format!("{value:04o}"))
}
