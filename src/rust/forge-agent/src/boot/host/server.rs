//! Serving host. Registration finishes and the listener is published only
//! after node, project, writer, and gateway factories have been created.
use crate::{
    assembly,
    config::{self, ServerPlan},
    dispatch::{Codec, Service},
    AppError,
};
use forge_clients::boot::{register, CoreMode, FacadeConfig, FacadeProvider};
use forge_clients::node::NodeConfig;
use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use forge_core::task::Task;
#[cfg(unix)]
use forge_ide::{
    assembly::{register_managed_writers, ManagedWriterConfig},
    filesystem::managed_write::{ManagedWriter, WriteError},
    managed_edit::{ManagedCommand, ManagedResponse, ManagedWriteRequest},
};
use forge_ide::{
    assembly::{register_projects, ProjectAlias},
    filesystem::NativeFiles,
    model::ProjectReport,
    remote::ReportLimits,
    task::{InspectRequest, InspectTask},
};
use forge_remote::{NodeInfo, ReadNodeInfo, RemoteError};
use forge_remote_https::gateway::{register_gateway_server, ServeOutcome};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

struct Observation(FacadeProvider);
impl IoClient for Observation {
    type Request = ReadNodeInfo;
    type Response = NodeInfo;
    type Error = RemoteError;
    fn execute(&self, _: ReadNodeInfo) -> Result<NodeInfo, RemoteError> {
        let node = self.0.node().map_err(|_| RemoteError::Unavailable)?;
        let v = node.info().map_err(|_| RemoteError::Unavailable)?;
        Ok(NodeInfo {
            node: v.id,
            target_os: v.target_os.into(),
            target_arch: v.target_arch.into(),
        })
    }
}
struct Sources(BTreeMap<ProjectAlias, Singleton<forge_ide::source::SourceTask<NativeFiles>>>);
impl IoClient for Sources {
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
struct Projects(BTreeMap<ProjectAlias, Singleton<InspectTask<NativeFiles>>>);
impl IoClient for Projects {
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
pub(crate) fn serve<O, E>(
    path: &Path,
    stop: &AtomicBool,
    max: Option<usize>,
    out: &O,
    err: &E,
) -> Result<(), AppError>
where
    O: IoClient<Request = Vec<u8>, Response = (), Error = std::io::Error>,
    E: IoClient<Request = Vec<u8>, Response = (), Error = std::io::Error>,
{
    let ServerPlan {
        target,
        gateway,
        projects,
        managed_roots,
        grants,
    } = config::server(path)?;
    #[cfg(not(unix))]
    if !managed_roots.is_empty() {
        return Err(AppError::Configuration(
            "managed project writes require Unix",
        ));
    }
    let staged = Registry::new()
        .register(
            register(
                FacadeConfig::empty().with_node(CoreMode::production(NodeConfig::Local {
                    id: target.node().into(),
                })),
            )
            .map_err(assembly)?,
        )
        .map_err(assembly)?
        .register(register_projects("agent.projects", projects).map_err(assembly)?)
        .map_err(assembly)?;
    #[cfg(unix)]
    let staged = staged
        .register(
            register_managed_writers(
                "agent.project-writers",
                managed_roots
                    .into_iter()
                    .map(|(alias, root)| (alias, ManagedWriterConfig { root }))
                    .collect(),
            )
            .map_err(assembly)?,
        )
        .map_err(assembly)?;
    let (clients, server) = staged
        .register(register_gateway_server("agent.https", gateway).map_err(assembly)?)
        .map_err(assembly)?
        .freeze()
        .map_err(assembly)?
        .into_factories();
    #[cfg(unix)]
    let ((((), facade_factory), projects), writer_factories) = clients;
    #[cfg(not(unix))]
    let (((), facade_factory), projects) = clients;
    let observation = Observation(facade_factory.create().map_err(assembly)?);
    let mut handles = BTreeMap::new();
    let mut sources = BTreeMap::new();
    for (alias, factory) in projects.into_factories() {
        sources.insert(
            alias.clone(),
            Singleton::new(factory.create_source().map_err(assembly)?),
        );
        handles.insert(alias, Singleton::new(factory.create().map_err(assembly)?));
    }
    #[cfg(unix)]
    let write = {
        let writers = writer_factories
            .into_iter()
            .map(|(alias, factory)| {
                let writer = factory.create().map_err(|_| {
                    AppError::Configuration(
                        "managed project needs a private workspace owned by the agent",
                    )
                })?;
                Ok((alias, Singleton::new(writer)))
            })
            .collect::<Result<BTreeMap<_, _>, AppError>>()?;
        move |command| managed_write(&writers, command)
    };
    #[cfg(not(unix))]
    let write = |_| Err(RemoteError::Forbidden);
    let service = Service::new_with_write(
        target,
        observation,
        Projects(handles),
        Sources(sources),
        write,
        grants,
    )?;
    let codec = Codec::new(ReportLimits::default())?;
    let endpoint = Singleton::new(server.create().map_err(assembly)?);
    let endpoint = endpoint.acquire().unwrap_or_else(|n| match n {});
    if stop.load(Ordering::SeqCst) {
        return Ok(());
    }
    out.execute(format!("READY {}\n", endpoint.local_addr()?).into_bytes())
        .map_err(AppError::Output)?;
    let mut connections = 0usize;
    while !stop.load(Ordering::SeqCst) && max.is_none_or(|n| connections < n) {
        match endpoint.serve_next(&codec, |request, peer| {
            if stop.load(Ordering::SeqCst) {
                return Err(RemoteError::Unavailable);
            }
            service.dispatch(request, peer)
        }) {
            Ok(ServeOutcome::Idle) => continue,
            Ok(ServeOutcome::Handled) => {}
            Err(RemoteError::Unavailable) => return Err(RemoteError::Unavailable.into()),
            Err(e) => err
                .execute(format!("connection rejected: {e}\n").into_bytes())
                .map_err(AppError::Output)?,
        }
        connections = connections.saturating_add(1);
    }
    // A synchronous callback may finish only after the signal; no forced cancellation.
    err.execute(b"STOPPED: admission ended; owned listener released on return\n".to_vec())
        .map_err(AppError::Output)?;
    Ok(())
}

#[cfg(unix)]
fn managed_write(
    writers: &BTreeMap<ProjectAlias, Singleton<ManagedWriter>>,
    command: ManagedWriteRequest,
) -> Result<ManagedResponse, RemoteError> {
    let alias = ProjectAlias::new(command.project).map_err(|_| RemoteError::InvalidRequest)?;
    let writer = writers
        .get(&alias)
        .ok_or(RemoteError::Forbidden)?
        .acquire()
        .unwrap_or_else(|n| match n {});
    let result = match command.command {
        ManagedCommand::BaseRevision { path, digest } => writer
            .base_revision(&path, digest)
            .map(|revision| ManagedResponse::BaseRevision { revision }),
        ManagedCommand::Execute { request } => writer
            .execute(request)
            .map(|receipt| ManagedResponse::Receipt { receipt }),
        ManagedCommand::Status { owner, operation } => writer
            .status(&owner, &operation)
            .map(|receipt| ManagedResponse::Status { receipt }),
    };
    result.map_err(|error| match error {
        WriteError::Invalid => RemoteError::InvalidRequest,
        WriteError::Unmanaged => RemoteError::Forbidden,
        WriteError::JournalFull => RemoteError::Limit,
        WriteError::Busy => RemoteError::Unavailable,
        WriteError::Io(_) | WriteError::Indeterminate => RemoteError::Deadline {
            may_have_executed: true,
        },
    })
}
