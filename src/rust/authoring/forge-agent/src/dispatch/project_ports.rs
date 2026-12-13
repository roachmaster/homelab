//! Dispatch adapters for rooted project inspection and source reads.

use forge_core::io_client::IoClient;
use forge_core::provider::{InstanceProvider, Singleton};
use forge_core::task::Task;
use forge_ide::{
    assembly::ProjectAlias,
    io_client::{FsError, FsRequest, FsResponse},
    model::ProjectReport,
    source::SourceTask,
    task::{InspectRequest, InspectTask},
};
use forge_remote::RemoteError;
use std::collections::BTreeMap;

pub(crate) struct Sources<C>(pub(crate) BTreeMap<ProjectAlias, Singleton<SourceTask<C>>>);
impl<C> IoClient for Sources<C>
where
    C: IoClient<Request = FsRequest, Response = FsResponse, Error = FsError>,
{
    type Request = forge_ide::remote_source::SourceSelection;
    type Response = forge_ide::source::SourceDocument;
    type Error = RemoteError;
    fn execute(&self, selection: Self::Request) -> Result<Self::Response, RemoteError> {
        forge_ide::remote_source::validate_selection(&selection)?;
        let task = self
            .0
            .get(&selection.project)
            .ok_or(RemoteError::Forbidden)?
            .acquire()
            .unwrap_or_else(|n| match n {});
        task.run(forge_ide::source::SourceRequest {
            path: forge_ide::remote_source::native_path(&selection.path)?,
            sha256: selection.sha256,
        })
        .map_err(|e| match e {
            forge_ide::source::SourceError::InvalidPath => RemoteError::Forbidden,
            forge_ide::source::SourceError::Limit => RemoteError::Limit,
            forge_ide::source::SourceError::Changed => RemoteError::InvalidResponse,
            _ => RemoteError::Unavailable,
        })
    }
}
pub(crate) struct Projects<C>(pub(crate) BTreeMap<ProjectAlias, Singleton<InspectTask<C>>>);
impl<C> IoClient for Projects<C>
where
    C: IoClient<Request = FsRequest, Response = FsResponse, Error = FsError>,
{
    type Request = ProjectAlias;
    type Response = ProjectReport;
    type Error = RemoteError;
    fn execute(&self, alias: ProjectAlias) -> Result<ProjectReport, RemoteError> {
        let task = self
            .0
            .get(&alias)
            .ok_or(RemoteError::Forbidden)?
            .acquire()
            .unwrap_or_else(|n| match n {});
        task.run(InspectRequest::Project)
            .map_err(|_| RemoteError::Unavailable)
    }
}
