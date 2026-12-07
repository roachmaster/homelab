//! One-shot local client. Help and node or inspect commands bind a private
//! bridge; they do not accept network requests.
use crate::{
    assembly,
    config::{self, ClientPlan},
    AppError,
};
use forge_core::bootstrap::Registry;
use forge_core::bridge::{Bridge, DispatchError, RegistryBuilder};
use forge_core::ingress::{AdmissionDenied, Envelope, Header, Payload, RouteKey};
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use forge_core::task::Task;
use forge_ide::{
    assembly::ProjectAlias,
    remote::{RemoteInspectInput, RemoteInspectTask, ReportLimits, IDE_INSPECT},
};
use forge_remote::{now_unix_ms, ReadNodeInput, ReadNodeTask, RemoteError, NODE_INFO};
use forge_remote_https::{
    ide::{register_ide_client, IdeClientConfig},
    register_client,
};
use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

struct Handle<C>(Singleton<C>);
impl<C: IoClient> IoClient for Handle<C> {
    type Request = C::Request;
    type Response = C::Response;
    type Error = C::Error;
    fn execute(&self, input: C::Request) -> Result<C::Response, C::Error> {
        self.0
            .acquire()
            .unwrap_or_else(|n| match n {})
            .execute(input)
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Node,
    Inspect,
    Help,
}
enum Command {
    Node,
    Inspect(ProjectAlias),
    Help,
}
impl Payload for Command {
    type Kind = Kind;
    fn kind(&self) -> Kind {
        match self {
            Self::Node => Kind::Node,
            Self::Inspect(_) => Kind::Inspect,
            Self::Help => Kind::Help,
        }
    }
}
fn admission(_: &Header, allowed: &bool) -> Result<(), AdmissionDenied> {
    if *allowed {
        Ok(())
    } else {
        Err(AdmissionDenied)
    }
}
fn map_error(e: DispatchError<AppError>) -> AppError {
    match e {
        DispatchError::Handler(e) => e,
        _ => RemoteError::InvalidRequest.into(),
    }
}
pub(crate) fn help() -> Result<Vec<u8>, AppError> {
    let mut routes = RegistryBuilder::new();
    routes
        .register(
            RouteKey::new("agent.help", 1).expect("static"),
            Kind::Help,
            |_: Command, _: &bool| Ok::<_, AppError>(crate::cli::help_text().into_bytes()),
        )
        .map_err(assembly)?;
    let bridge = Bridge::new(routes.freeze(), admission);
    let header =
        Header::new(RouteKey::new("agent.help", 1).expect("static"), "help").expect("static");
    Ok(bridge
        .dispatch(Envelope::new(header, Command::Help), &true)
        .map_err(map_error)?
        .payload)
}
pub(crate) fn client(
    path: &Path,
    name: &str,
    project: Option<ProjectAlias>,
) -> Result<Vec<u8>, AppError> {
    let ClientPlan {
        transport,
        target,
        budget,
    } = config::client(path, name)?;
    let expires = now_unix_ms()?
        .checked_add(budget.timeout_ms)
        .ok_or(AppError::Configuration("expiry overflow"))?;
    let id = format!(
        "cli-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| RemoteError::Unavailable)?
            .as_nanos()
    );
    let mut routes = RegistryBuilder::new();
    let (route, command) = if let Some(project) = project {
        let group = register_ide_client(
            "agent.client",
            IdeClientConfig {
                transport,
                report_limits: ReportLimits::default(),
                max_response_bytes: budget.response_bytes,
            },
        )
        .map_err(assembly)?;
        let ((), factory) = Registry::new()
            .register(group)
            .map_err(assembly)?
            .freeze()
            .map_err(assembly)?
            .into_factories();
        let task = RemoteInspectTask::new(
            Handle(Singleton::new(factory.create().map_err(assembly)?)),
            ReportLimits::default(),
        )?;
        routes
            .register(
                RouteKey::new(IDE_INSPECT, 1).expect("static"),
                Kind::Inspect,
                move |command: Command, _: &bool| {
                    let Command::Inspect(project) = command else {
                        return Err(RemoteError::InvalidRequest.into());
                    };
                    let report = task.run(RemoteInspectInput {
                        target: target.clone(),
                        project,
                        request_id: id.clone(),
                        correlation_id: None,
                        expires_unix_ms: expires,
                    })?;
                    forge_ide::yaml::to_yaml(&report.response.payload, budget.response_bytes)
                        .map_err(assembly)
                },
            )
            .map_err(assembly)?;
        (IDE_INSPECT, Command::Inspect(project))
    } else {
        let group = register_client("agent.client", transport).map_err(assembly)?;
        let ((), factory) = Registry::new()
            .register(group)
            .map_err(assembly)?
            .freeze()
            .map_err(assembly)?
            .into_factories();
        let task = ReadNodeTask::new(Handle(Singleton::new(factory.create().map_err(assembly)?)));
        routes.register(RouteKey::new(NODE_INFO,1).expect("static"),Kind::Node,move |_:Command,_:&bool|{
            let reply=task.run(ReadNodeInput{target:target.clone(),request_id:id.clone(),correlation_id:None,expires_unix_ms:expires})?;
            // All fields were checked as restricted ASCII tokens by ReadNodeTask.
            Ok(format!("node: \"{}\"\nincarnation: \"{}\"\ntarget_os: \"{}\"\ntarget_arch: \"{}\"\n",reply.responder.node(),reply.responder.incarnation(),reply.response.payload.target_os,reply.response.payload.target_arch).into_bytes())
        }).map_err(assembly)?;
        (NODE_INFO, Command::Node)
    };
    let bridge = Bridge::new(routes.freeze(), admission);
    let header =
        Header::new(RouteKey::new(route, 1).expect("static"), "local-client").expect("static");
    Ok(bridge
        .dispatch(Envelope::new(header, command), &true)
        .map_err(map_error)?
        .payload)
}
