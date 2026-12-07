use forge_clients::boot::{register as register_facade, CoreMode, FacadeConfig, FacadeError};
#[cfg(feature = "disk")]
use forge_clients::disk::{DiskClient, DiskConfig, DiskError, DiskRequest, DiskResponse, DynDiskIo};
use forge_clients::node::{
    DynNodeIo, NodeCommand, NodeConfig, NodeConfigError, NodeError, NodeFactories, NodeRequest,
    NodeResponse,
};
use forge_core::bootstrap::{PreparedGroup, Registry};
use forge_core::bridge::{Bridge, DispatchError};
use forge_core::ingress::{
    AdmissionDenied, AdmissionPolicy, Envelope, Header, Response, RouteKey,
};
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::{cell::Cell, fmt, sync::Arc};

mod assemble;
mod bindings;
mod command;
mod error;
pub use command::{Command, CommandInfo, CommandKind, Output};
pub use error::{AppError, BootstrapError, RunError};
pub(crate) use bindings::{descriptor_for, Bindings};
use assemble::{finish_registration, Resources};

pub struct LocalConfig {
    pub node_id: String,
    #[cfg(feature = "disk")]
    pub disk_directory: Option<std::path::PathBuf>,
}
impl Default for LocalConfig {
    fn default() -> Self {
        Self {
            node_id: "local".into(),
            #[cfg(feature = "disk")]
            disk_directory: None,
        }
    }
}

pub(crate) struct Context {
    commands: Vec<CommandInfo>,
    #[cfg(feature = "jobs")]
    principal: crate::jobs::LocalPrincipal,
}
struct LocalAdmission;
impl AdmissionPolicy<Context> for LocalAdmission {
    fn admit(&self, _: &Header, _: &Context) -> Result<(), AdmissionDenied> {
        Ok(())
    }
}
type LocalBridge = Bridge<'static, Command, Context, Output, RunError, LocalAdmission>;

/// A synchronous local host. It exposes only checked dispatch, not clients/handlers.
pub struct Application {
    bridge: LocalBridge,
    context: Context,
    request_number: Cell<u64>,
}
impl fmt::Debug for Application {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Application")
            .field("commands", &self.context.commands)
            .finish_non_exhaustive()
    }
}
struct FacadeNodeIo(Arc<DynNodeIo>);
impl IoClient for FacadeNodeIo {
    type Request = NodeRequest;
    type Response = NodeResponse;
    type Error = NodeError;
    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.0.execute(request)
    }
}

#[cfg(feature = "disk")]
struct FacadeDiskIo(Arc<DynDiskIo>);
#[cfg(feature = "disk")]
impl IoClient for FacadeDiskIo {
    type Request = DiskRequest;
    type Response = DiskResponse;
    type Error = DiskError;
    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.0.execute(request)
    }
}

fn facade_err(err: FacadeError) -> BootstrapError {
    match err {
        FacadeError::Registration(e) => BootstrapError::Registration(e),
        FacadeError::Configuration(msg) | FacadeError::Construction(msg) => {
            BootstrapError::NodeFactory(NodeError::Unavailable(msg))
        }
        FacadeError::DisabledClient { client, .. } => {
            BootstrapError::NodeFactory(NodeError::Unavailable(client.to_string()))
        }
    }
}

impl Application {
    pub fn bootstrap(config: LocalConfig) -> Result<Self, BootstrapError> {
        Self::bootstrap_facade(
            config,
            #[cfg(feature = "jobs")]
            None,
            #[cfg(feature = "jenkins")]
            None,
        )
    }

    /// Select a replacement typed node registrar, suppressing the native default.
    /// Registrars/factories are trusted code, not a security/effect sandbox. The
    /// replacement owns config validation and must honor the same node contract.
    pub fn bootstrap_with_node_registrar<F, C, R>(
        config: LocalConfig,
        registrar: R,
    ) -> Result<Self, BootstrapError>
    where
        F: Factory<C, Error = NodeError>,
        C: IoClient<Request = NodeRequest, Response = NodeResponse, Error = NodeError> + 'static,
        R: FnOnce(NodeConfig) -> Result<PreparedGroup<NodeFactories<F>>, NodeConfigError>,
    {
        Self::bootstrap_selected(
            config,
            registrar,
            #[cfg(feature = "jobs")]
            None,
            #[cfg(feature = "jenkins")]
            None,
        )
    }

    /// Opt into volatile cooperative jobs. Supply a fresh incarnation base for
    /// every independently configured factory; this is not durable identity or auth.
    #[cfg(feature = "jobs")]
    pub fn bootstrap_with_jobs(
        config: LocalConfig,
        jobs: crate::jobs::JobsConfig,
    ) -> Result<Self, BootstrapError> {
        Self::bootstrap_facade(
            config,
            Some(jobs),
            #[cfg(feature = "jenkins")]
            None,
        )
    }

    /// Select the node implementation and the local jobs configuration explicitly.
    #[cfg(feature = "jobs")]
    pub fn bootstrap_with_node_registrar_and_jobs<F, C, R>(
        config: LocalConfig,
        registrar: R,
        jobs: crate::jobs::JobsConfig,
    ) -> Result<Self, BootstrapError>
    where
        F: Factory<C, Error = NodeError>,
        C: IoClient<Request = NodeRequest, Response = NodeResponse, Error = NodeError> + 'static,
        R: FnOnce(NodeConfig) -> Result<PreparedGroup<NodeFactories<F>>, NodeConfigError>,
    {
        Self::bootstrap_selected(
            config,
            registrar,
            Some(jobs),
            #[cfg(feature = "jenkins")]
            None,
        )
    }

    /// Inject an explicitly selected Jenkins port shared by this application's
    /// admitted Jenkins commands. No transport or credentials are selected here.
    #[cfg(feature = "jenkins")]
    pub fn bootstrap_with_jenkins<C>(config: LocalConfig, client: C) -> Result<Self, BootstrapError>
    where
        C: IoClient<
                Request = forge_ci_common::Request,
                Response = forge_ci_common::Response,
                Error = forge_ci_common::Error,
            > + 'static,
    {
        Self::bootstrap_facade(
            config,
            #[cfg(feature = "jobs")]
            None,
            Some(crate::jenkins::JenkinsHandle::new(client)),
        )
    }

    /// Select local cooperative jobs and a ready Jenkins port independently.
    #[cfg(all(feature = "jenkins", feature = "jobs"))]
    pub fn bootstrap_with_jobs_and_jenkins<C>(
        config: LocalConfig,
        jobs: crate::jobs::JobsConfig,
        client: C,
    ) -> Result<Self, BootstrapError>
    where
        C: IoClient<
                Request = forge_ci_common::Request,
                Response = forge_ci_common::Response,
                Error = forge_ci_common::Error,
            > + 'static,
    {
        Self::bootstrap_facade(
            config,
            Some(jobs),
            Some(crate::jenkins::JenkinsHandle::new(client)),
        )
    }

    fn bootstrap_facade(
        config: LocalConfig,
        #[cfg(feature = "jobs")] jobs: Option<crate::jobs::JobsConfig>,
        #[cfg(feature = "jenkins")] jenkins: Option<crate::jenkins::JenkinsHandle>,
    ) -> Result<Self, BootstrapError> {
        let node_cfg = NodeConfig::Local { id: config.node_id };
        node_cfg.validate().map_err(BootstrapError::NodeConfig)?;
        #[cfg_attr(not(feature = "disk"), allow(unused_mut))]
        let mut facade_cfg = FacadeConfig::empty().with_node(CoreMode::production(node_cfg));

        #[cfg(feature = "disk")]
        let has_disk = if let Some(initial_directory) = config.disk_directory {
            let disk_cfg = DiskConfig::Native { initial_directory };
            disk_cfg.validate().map_err(BootstrapError::DiskConfig)?;
            facade_cfg = facade_cfg.with_disk(CoreMode::production(disk_cfg));
            true
        } else {
            false
        };

        let facade_group = register_facade(facade_cfg).map_err(facade_err)?;
        let pending = Registry::new()
            .register(facade_group)
            .map_err(|e| BootstrapError::Registration(e.reason().clone()))?;

        #[cfg(feature = "disk")]
        type DiskSlot = FacadeDiskIo;
        #[cfg(not(feature = "disk"))]
        type DiskSlot = ();

        finish_registration::<_, FacadeNodeIo, DiskSlot>(
            pending,
            #[cfg(feature = "jobs")]
            jobs,
            #[cfg(feature = "jenkins")]
            jenkins,
            |((), facade_factory)| {
                let provider = facade_factory.create().map_err(facade_err)?;
                let node = FacadeNodeIo(Arc::clone(provider.node().map_err(facade_err)?.raw()));
                #[cfg(feature = "disk")]
                let disk = if has_disk {
                    Some(FacadeDiskIo(Arc::clone(
                        provider.disk().map_err(facade_err)?.raw(),
                    )))
                } else {
                    None
                };
                Ok(Resources {
                    node,
                    #[cfg(feature = "disk")]
                    disk,
                    #[cfg(not(feature = "disk"))]
                    _no_disk: std::marker::PhantomData,
                })
            },
        )
    }

    fn bootstrap_selected<F, C, R>(
        config: LocalConfig,
        registrar: R,
        #[cfg(feature = "jobs")] jobs: Option<crate::jobs::JobsConfig>,
        #[cfg(feature = "jenkins")] jenkins: Option<crate::jenkins::JenkinsHandle>,
    ) -> Result<Self, BootstrapError>
    where
        F: Factory<C, Error = NodeError>,
        C: IoClient<Request = NodeRequest, Response = NodeResponse, Error = NodeError> + 'static,
        R: FnOnce(NodeConfig) -> Result<PreparedGroup<NodeFactories<F>>, NodeConfigError>,
    {
        let group = registrar(NodeConfig::Local { id: config.node_id })
            .map_err(BootstrapError::NodeConfig)?;
        let pending = Registry::new()
            .register(group)
            .map_err(|e| BootstrapError::Registration(e.reason().clone()))?;
        #[cfg(feature = "disk")]
        if let Some(initial_directory) = config.disk_directory {
            let disk = forge_clients::disk::register(DiskConfig::Native { initial_directory })
                .map_err(BootstrapError::DiskConfig)?;
            let pending = pending
                .register(disk)
                .map_err(|e| BootstrapError::Registration(e.reason().clone()))?;
            return finish_registration::<_, C, DiskClient>(
                pending,
                #[cfg(feature = "jobs")]
                jobs,
                #[cfg(feature = "jenkins")]
                jenkins,
                |(((), node), disk)| {
                    let node = node.client.create().map_err(BootstrapError::NodeFactory)?;
                    let disk = disk.client.create().map_err(BootstrapError::DiskFactory)?;
                    Ok(Resources {
                        node,
                        disk: Some(disk),
                    })
                },
            );
        }
        #[cfg(feature = "disk")]
        type DiskSlot = DiskClient;
        #[cfg(not(feature = "disk"))]
        type DiskSlot = ();

        finish_registration::<_, C, DiskSlot>(
            pending,
            #[cfg(feature = "jobs")]
            jobs,
            #[cfg(feature = "jenkins")]
            jenkins,
            |((), node)| {
                Ok(Resources {
                    node: node.client.create().map_err(BootstrapError::NodeFactory)?,
                    #[cfg(feature = "disk")]
                    disk: None,
                    #[cfg(not(feature = "disk"))]
                    _no_disk: std::marker::PhantomData,
                })
            },
        )
    }

    /// Direct typed callers receive the same header/variant checks as the terminal.
    pub fn dispatch(
        &self,
        request: Envelope<Command>,
    ) -> Result<Response<Output>, DispatchError<RunError>> {
        self.bridge.dispatch(request, &self.context)
    }
    pub fn invoke(&self, route: RouteKey, command: Command) -> Result<Output, AppError> {
        let next = self
            .request_number
            .get()
            .checked_add(1)
            .ok_or(AppError::RequestIdsExhausted)?;
        self.request_number.set(next);
        let header = Header::new(route, format!("local-{next}")).map_err(AppError::Header)?;
        self.dispatch(Envelope::new(header, command))
            .map(|response| response.payload)
            .map_err(AppError::Dispatch)
    }
    /// Trusted in-process owner selection, NOT authentication. In-process callers
    /// can choose any label. Never expose this unchanged as a network boundary.
    #[cfg(feature = "jobs")]
    pub fn dispatch_as_local(
        &self,
        principal: &crate::jobs::LocalPrincipal,
        request: Envelope<Command>,
    ) -> Result<Response<Output>, DispatchError<RunError>> {
        let context = Context {
            commands: self.context.commands.clone(),
            principal: principal.clone(),
        };
        self.bridge.dispatch(request, &context)
    }

    /// Invoke through the same checked bridge with a host-selected local owner.
    #[cfg(feature = "jobs")]
    pub fn invoke_as_local(
        &self,
        principal: &crate::jobs::LocalPrincipal,
        route: RouteKey,
        command: Command,
    ) -> Result<Output, AppError> {
        let next = self
            .request_number
            .get()
            .checked_add(1)
            .ok_or(AppError::RequestIdsExhausted)?;
        self.request_number.set(next);
        let header = Header::new(route, format!("local-{next}")).map_err(AppError::Header)?;
        self.dispatch_as_local(principal, Envelope::new(header, command))
            .map(|response| response.payload)
            .map_err(AppError::Dispatch)
    }

    /// Discovery itself is an admitted command; metadata is built with bindings.
    pub fn commands(&self) -> Result<Vec<CommandInfo>, AppError> {
        let route = RouteKey::new("system.commands", 1).expect("constant route is valid");
        match self.invoke(route, Command::Commands)? {
            Output::Commands(commands) => Ok(commands),
            _ => Err(AppError::Dispatch(DispatchError::Handler(
                RunError::UnexpectedResponse,
            ))),
        }
    }
}

#[cfg(test)]
mod tests;
