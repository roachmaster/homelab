#[cfg(feature = "disk")]
use crate::disk::DiskCommand;
use forge_clients::boot::{register as register_facade, CoreMode, FacadeConfig, FacadeError};
#[cfg(feature = "disk")]
use forge_clients::disk::{
    ConfigError as DiskConfigError, DiskClient, DiskConfig, DiskError, DiskRequest, DiskResponse,
    DynDiskIo,
};
use forge_clients::node::{
    DynNodeIo, NodeCommand, NodeConfig, NodeConfigError, NodeError, NodeFactories, NodeRequest,
    NodeResponse, NodeTask,
};
use forge_core::bootstrap::{PreparedGroup, RegistrationError, Registry, ValidationError};
use forge_core::bridge::{Bridge, DispatchError, DuplicateRoute, RegistryBuilder};
use forge_core::command::{
    validate_descriptors, CommandDescriptor, DescribeCommand, DescriptorError,
};
use forge_core::ingress::{
    AdmissionDenied, AdmissionPolicy, Envelope, Header, HeaderError, Payload, Response, RouteKey,
};
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use forge_core::task::Task;
use std::{cell::Cell, error::Error, fmt, rc::Rc, sync::Arc};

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

forge_macros::render_template!(
    "forge-local/resources/command_kinds.yaml",
    "forge-local/templates/command_kinds.tmpl",
    "forge-local/resources/command_kinds.schema.yaml",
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

#[derive(Debug)]
pub enum RunError {
    Node(NodeError),
    #[cfg(feature = "jenkins")]
    Jenkins(forge_ci_common::Error),
    #[cfg(feature = "jobs")]
    Jobs(crate::jobs::JobError),
    #[cfg(feature = "disk")]
    Disk(DiskError),
    UnexpectedCommand,
    UnexpectedResponse,
}
impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Node(e) => e.fmt(f),
            #[cfg(feature = "jenkins")]
            Self::Jenkins(e) => e.fmt(f),
            #[cfg(feature = "jobs")]
            Self::Jobs(e) => e.fmt(f),
            #[cfg(feature = "disk")]
            Self::Disk(e) => e.fmt(f),
            Self::UnexpectedCommand => f.write_str("unexpected command at admitted binding"),
            Self::UnexpectedResponse => {
                f.write_str("client returned an unexpected response variant")
            }
        }
    }
}
impl Error for RunError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Node(e) => Some(e),
            #[cfg(feature = "jenkins")]
            Self::Jenkins(e) => Some(e),
            #[cfg(feature = "jobs")]
            Self::Jobs(e) => Some(e),
            #[cfg(feature = "disk")]
            Self::Disk(e) => Some(e),
            _ => None,
        }
    }
}
#[derive(Debug)]
pub enum AppError {
    Header(HeaderError),
    Dispatch(DispatchError<RunError>),
    RequestIdsExhausted,
}
impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Header(e) => e.fmt(f),
            Self::Dispatch(e) => e.fmt(f),
            Self::RequestIdsExhausted => f.write_str("local request identifier space exhausted"),
        }
    }
}
impl Error for AppError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Header(e) => Some(e),
            Self::Dispatch(e) => Some(e),
            _ => None,
        }
    }
}
#[derive(Debug)]
pub enum BootstrapError {
    NodeConfig(NodeConfigError),
    NodeFactory(NodeError),
    #[cfg(feature = "jobs")]
    Jobs(crate::jobs::JobsConfigError),
    #[cfg(feature = "disk")]
    DiskConfig(DiskConfigError),
    #[cfg(feature = "disk")]
    DiskFactory(DiskError),
    Registration(RegistrationError),
    Validation(ValidationError),
    Routes(DuplicateRoute),
    Descriptor(DescriptorError),
    MissingDescriptor(&'static str),
    Header(HeaderError),
}
impl BootstrapError {
    /// Invalid user startup values are usage errors; creation/assembly failures are runtime errors.
    pub fn is_configuration(&self) -> bool {
        match self {
            Self::NodeConfig(_) => true,
            #[cfg(feature = "jobs")]
            Self::Jobs(_) => true,
            #[cfg(feature = "disk")]
            Self::DiskConfig(_) => true,
            _ => false,
        }
    }
}
impl fmt::Display for BootstrapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NodeConfig(e) => e.fmt(f),
            Self::NodeFactory(e) => e.fmt(f),
            #[cfg(feature = "jobs")]
            Self::Jobs(e) => e.fmt(f),
            #[cfg(feature = "disk")]
            Self::DiskConfig(e) => e.fmt(f),
            #[cfg(feature = "disk")]
            Self::DiskFactory(e) => e.fmt(f),
            Self::Registration(e) => e.fmt(f),
            Self::Validation(e) => e.fmt(f),
            Self::Routes(e) => e.fmt(f),
            Self::Descriptor(e) => e.fmt(f),
            Self::MissingDescriptor(name) => write!(f, "missing command descriptor: {name}"),
            Self::Header(e) => e.fmt(f),
        }
    }
}
impl Error for BootstrapError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(match self {
            Self::NodeConfig(e) => e,
            Self::NodeFactory(e) => e,
            #[cfg(feature = "jobs")]
            Self::Jobs(e) => e,
            #[cfg(feature = "disk")]
            Self::DiskConfig(e) => e,
            #[cfg(feature = "disk")]
            Self::DiskFactory(e) => e,
            Self::Registration(e) => e,
            Self::Validation(e) => e,
            Self::Routes(e) => e,
            Self::Descriptor(e) => e,
            Self::MissingDescriptor(_) => return None,
            Self::Header(e) => e,
        })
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
type Routes = RegistryBuilder<'static, Command, Context, Output, RunError>;
type LocalBridge = Bridge<'static, Command, Context, Output, RunError, LocalAdmission>;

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

forge_macros::render_template!(
    "forge-local/resources/discover_commands.yaml",
    "forge-core/templates/command_catalog.tmpl",
    "forge-core/resources/command_catalog.schema.yaml",
);

pub(crate) fn descriptor_for(
    source: &impl DescribeCommand,
    name: &'static str,
) -> Result<&'static CommandDescriptor, BootstrapError> {
    let descriptors = source.descriptors();
    validate_descriptors(descriptors).map_err(BootstrapError::Descriptor)?;
    descriptors
        .iter()
        .find(|d| d.name == name)
        .ok_or(BootstrapError::MissingDescriptor(name))
}

pub(crate) struct Bindings {
    routes: Routes,
    commands: Vec<CommandInfo>,
}
impl Bindings {
    fn new() -> Self {
        Self {
            routes: Routes::new(),
            commands: Vec::new(),
        }
    }
    pub(crate) fn register<F>(
        &mut self,
        descriptor: &'static CommandDescriptor,
        kind: CommandKind,
        handler: F,
    ) -> Result<(), BootstrapError>
    where
        F: Fn(Command, &Context) -> Result<Output, RunError> + 'static,
    {
        descriptor.validate().map_err(BootstrapError::Descriptor)?;
        let route = RouteKey::new(descriptor.name, 1).map_err(BootstrapError::Header)?;
        self.routes
            .register(route.clone(), kind, handler)
            .map_err(BootstrapError::Routes)?;
        // There is no second independent menu-registration path; failed routes add no metadata.
        self.commands.push(CommandInfo {
            route,
            kind,
            descriptor,
        });
        Ok(())
    }
    fn finish(mut self) -> Result<Application, BootstrapError> {
        self.register(
            descriptor_for(&DiscoverCommands, "system.commands")?,
            CommandKind::Commands,
            |command, context| match command {
                Command::Commands => Ok(Output::Commands(context.commands.clone())),
                _ => Err(RunError::UnexpectedCommand),
            },
        )?;
        self.commands.sort_by(|a, b| a.route.cmp(&b.route));
        Ok(Application {
            bridge: Bridge::new(self.routes.freeze(), LocalAdmission),
            context: Context {
                commands: self.commands,
                #[cfg(feature = "jobs")]
                principal: crate::jobs::LocalPrincipal::new("local-process")
                    .expect("valid local principal"),
            },
            request_number: Cell::new(0),
        })
    }
}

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

#[cfg(feature = "disk")]
trait DiskIoBound:
    IoClient<Request = DiskRequest, Response = DiskResponse, Error = DiskError> + 'static
{
}
#[cfg(feature = "disk")]
impl<T> DiskIoBound for T where
    T: IoClient<Request = DiskRequest, Response = DiskResponse, Error = DiskError> + 'static
{
}
#[cfg(not(feature = "disk"))]
trait DiskIoBound {}
#[cfg(not(feature = "disk"))]
impl DiskIoBound for () {}

struct Resources<C, D> {
    node: C,
    #[cfg(feature = "disk")]
    disk: Option<D>,
    #[cfg(not(feature = "disk"))]
    _no_disk: std::marker::PhantomData<D>,
}
fn finish_registration<G, C, D>(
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

#[cfg(test)]
#[path = "application_test.rs"]
mod tests;
