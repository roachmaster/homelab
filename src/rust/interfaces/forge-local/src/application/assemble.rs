//! Finish registrar groups and assemble a local application from ready clients.
use super::{
    descriptor_for, Application, Bindings, BootstrapError, Command, CommandKind, Output, RunError,
};
#[cfg(feature = "disk")]
use forge_clients::disk::{DiskError, DiskRequest, DiskResponse};
use forge_clients::node::{NodeCommand, NodeError, NodeRequest, NodeResponse, NodeTask};
use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
#[cfg(feature = "jobs")]
use forge_core::provider::Factory;
use forge_core::provider::{InstanceProvider, Singleton};
use forge_core::task::Task;
use std::rc::Rc;

/// An explicitly shared, per-application singleton handle. No global registry.
struct Ready<C>(Rc<Singleton<C>>);
impl<C> Clone for Ready<C> {
    fn clone(&self) -> Self {
        Self(Rc::clone(&self.0))
    }
}
impl<C: IoClient> IoClient for Ready<C> {
    type Request = C::Request;
    type Response = C::Response;
    type Error = C::Error;
    fn execute(&self, request: C::Request) -> Result<C::Response, C::Error> {
        let lease = self.0.acquire().unwrap_or_else(|never| match never {});
        lease.execute(request)
    }
}

#[cfg(feature = "disk")]
pub(super) trait DiskIoBound:
    IoClient<Request = DiskRequest, Response = DiskResponse, Error = DiskError> + 'static
{
}
#[cfg(feature = "disk")]
impl<T> DiskIoBound for T where
    T: IoClient<Request = DiskRequest, Response = DiskResponse, Error = DiskError> + 'static
{
}
#[cfg(not(feature = "disk"))]
pub(super) trait DiskIoBound {}
#[cfg(not(feature = "disk"))]
impl DiskIoBound for () {}

pub(super) struct Resources<C, D> {
    pub(super) node: C,
    #[cfg(feature = "disk")]
    pub(super) disk: Option<D>,
    #[cfg(not(feature = "disk"))]
    pub(super) _no_disk: std::marker::PhantomData<D>,
}
pub(super) fn finish_registration<G, C, D>(
    pending: Registry<G>,
    #[cfg(feature = "jobs")] jobs: Option<crate::jobs::JobsConfig>,
    #[cfg(feature = "jenkins")] jenkins: Option<crate::jenkins::JenkinsHandle>,
    create: impl FnOnce(G) -> Result<Resources<C, D>, BootstrapError>,
) -> Result<Application, BootstrapError>
where
    C: IoClient<Request = NodeRequest, Response = NodeResponse, Error = NodeError> + 'static,
    D: DiskIoBound,
{
    #[cfg(feature = "jobs")]
    if let Some(config) = jobs {
        let group = crate::jobs::register(config).map_err(BootstrapError::Jobs)?;
        let frozen = pending
            .register(group)
            .map_err(|e| BootstrapError::Registration(e.reason().clone()))?
            .freeze()
            .map_err(|e| BootstrapError::Validation(e.reason().clone()))?;
        let (groups, jobs) = frozen.into_factories();
        let resources = create(groups)?;
        let jobs = jobs.service.create().map_err(BootstrapError::Jobs)?;
        return assemble(
            resources,
            Some(jobs),
            #[cfg(feature = "jenkins")]
            jenkins,
        );
    }
    let frozen = pending
        .freeze()
        .map_err(|e| BootstrapError::Validation(e.reason().clone()))?;
    assemble(
        create(frozen.into_factories())?,
        #[cfg(feature = "jobs")]
        None,
        #[cfg(feature = "jenkins")]
        jenkins,
    )
}

fn assemble<C, D>(
    resources: Resources<C, D>,
    #[cfg(feature = "jobs")] jobs: Option<crate::jobs::JobsHandle>,
    #[cfg(feature = "jenkins")] jenkins: Option<crate::jenkins::JenkinsHandle>,
) -> Result<Application, BootstrapError>
where
    C: IoClient<Request = NodeRequest, Response = NodeResponse, Error = NodeError> + 'static,
    D: DiskIoBound,
{
    let handle = Ready(Rc::new(Singleton::new(resources.node)));
    let info = NodeTask::new(handle.clone());
    let status = NodeTask::new(handle);
    let mut bindings = Bindings::new();
    bindings.register(
        descriptor_for(&info, "node.info")?,
        CommandKind::NodeInfo,
        move |command, _| match command {
            Command::Node(NodeCommand::Info) => info
                .run(NodeCommand::Info)
                .map(Output::Node)
                .map_err(RunError::Node),
            _ => Err(RunError::UnexpectedCommand),
        },
    )?;
    bindings.register(
        descriptor_for(&status, "node.status")?,
        CommandKind::NodeStatus,
        move |command, _| match command {
            Command::Node(NodeCommand::Status) => status
                .run(NodeCommand::Status)
                .map(Output::Node)
                .map_err(RunError::Node),
            _ => Err(RunError::UnexpectedCommand),
        },
    )?;
    #[cfg(feature = "disk")]
    if let Some(client) = resources.disk {
        crate::disk::bind(&mut bindings, Ready(Rc::new(Singleton::new(client))))?;
    }
    #[cfg(feature = "jobs")]
    if let Some(jobs) = jobs {
        bind_jobs(&mut bindings, jobs)?;
    }
    #[cfg(feature = "jenkins")]
    if let Some(client) = jenkins {
        crate::jenkins::bind(&mut bindings, Ready(Rc::new(Singleton::new(client))))?;
    }
    bindings.finish()
}

#[cfg(feature = "jobs")]
fn bind_jobs(bindings: &mut Bindings, jobs: crate::jobs::JobsHandle) -> Result<(), BootstrapError> {
    let provider = Rc::new(Singleton::new(jobs));
    for (name, kind) in [
        ("jobs.submit", CommandKind::JobSubmit),
        ("jobs.inspect", CommandKind::JobInspect),
        ("jobs.list", CommandKind::JobList),
        ("jobs.step", CommandKind::JobStep),
        ("jobs.cancel", CommandKind::JobCancel),
    ] {
        let handle = Rc::clone(&provider);
        let lease = provider.acquire().unwrap_or_else(|never| match never {});
        let descriptor = descriptor_for(lease, name)?;
        bindings.register(descriptor, kind, move |command, context| match command {
            Command::Jobs(command) => {
                let lease = handle.acquire().unwrap_or_else(|never| match never {});
                lease
                    .execute(&context.principal, command)
                    .map(Output::Jobs)
                    .map_err(RunError::Jobs)
            }
            _ => Err(RunError::UnexpectedCommand),
        })?;
    }
    Ok(())
}
