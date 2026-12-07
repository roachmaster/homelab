//! Pin a Pod's process and its child CLIs to one verified, immutable local directory.
use super::{AgentBundle, SelectedBundle};
use crate::{error::K8sError, mcp_release::invalid};
use forge_clients::{
    fs::{FsOps, FsRequest, FsResponse},
    process::ProcessOps,
};
use std::{path::Path, sync::Arc};

/// Roots mounted by the chart. The per-Pod selection directory must be separate
/// from both PVCs, and is writable only by the init container.
pub struct Mounts<'a> {
    pub distribution: &'a Path,
    pub binaries: &'a Path,
    pub selection: &'a Path,
}

pub fn stage_for_pod(
    fs: Arc<dyn FsOps>,
    process: Arc<dyn ProcessOps>,
    agent: &str,
    branch: &str,
    mounts: Mounts<'_>,
) -> Result<SelectedBundle, K8sError> {
    if branch != format!("feature/{agent}")
        || !mounts.selection.is_absolute()
        || [mounts.binaries, mounts.distribution]
            .iter()
            .any(|root| root.starts_with(mounts.selection) || mounts.selection.starts_with(root))
    {
        return Err(invalid("invalid proxy assignment or pod selection mount"));
    }
    let bundle = AgentBundle::new(
        fs.clone(),
        process,
        mounts.distribution.into(),
        mounts.binaries.into(),
        agent,
    )?;
    let selected = bundle.refresh()?;
    let pending = mounts.selection.join("next");
    if fs.execute(FsRequest::IsSymlink(pending.clone()))? == FsResponse::Bool(true) {
        fs.execute(FsRequest::RemoveFile(pending.clone()))?;
    }
    fs.execute(FsRequest::SymlinkDir {
        target: selected.root.clone(),
        link: pending.clone(),
    })?;
    fs.execute(FsRequest::Rename {
        from: pending,
        to: mounts.selection.join("current"),
    })?;
    Ok(selected)
}
