use crate::{
    ast_graph::{AstGraphReport, AstGraphRequest, AstGraphTask},
    io_client::{FsError, FsRequest, FsResponse},
    model::ProjectReport,
    task::{InspectError, InspectRequest, InspectTask},
};
use forge_core::bridge::{Bridge, RegistryBuilder};
use forge_core::command::DescribeCommand;
use forge_core::ingress::{AdmissionDenied, Header, Payload, RouteKey};
use forge_core::io_client::IoClient;
use forge_core::provider::{InstanceProvider, Singleton};
use forge_core::task::Task;

pub(super) const ROUTE: &str = "ide.inspect";
pub(super) const AST_GRAPH_ROUTE: &str = "ide.ast_graph";
pub(super) const HELP_ROUTE: &str = "ide.help";

forge_macros::render_template!(
    "portal/forge-ide/resources/cli_commands.yaml",
    "kernel/forge-core/templates/command_catalog.tmpl",
    "kernel/forge-core/resources/command_catalog.schema.yaml",
);

fn help() -> String {
    let inspect = &Catalog.descriptors()[0];
    let ast = &Catalog.descriptors()[1];
    format!(
        "Forge IDE — local project inspector\n\nUsage: forge-ide inspect ROOT\n       forge-ide ast-graph ROOT\n       forge-ide --help\n\n{} [{}]\n  {}: {} (required) — {}\n{} [{}]\n  {}: {} (required) — {}\n  {} — {}\n\nYAML to stdout; no writes, macro expansion or type checking.\n",
        inspect.help,
        inspect.name,
        inspect.arguments[0].name,
        inspect.arguments[0].data_type,
        inspect.arguments[0].help,
        ast.help,
        ast.name,
        ast.arguments[0].name,
        ast.arguments[0].data_type,
        ast.arguments[0].help,
        HELP_OPTION.name,
        HELP_OPTION.help,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Inspect,
    AstGraph,
    Help,
}

pub(super) enum Command {
    Inspect,
    AstGraph,
    Help,
}

impl Payload for Command {
    type Kind = Kind;
    fn kind(&self) -> Kind {
        match self {
            Self::Inspect => Kind::Inspect,
            Self::AstGraph => Kind::AstGraph,
            Self::Help => Kind::Help,
        }
    }
}

pub(super) enum Output {
    Report(Box<ProjectReport>),
    AstGraph(Box<AstGraphReport>),
    Help(String),
}

fn admit(_: &Header, allowed: &bool) -> Result<(), AdmissionDenied> {
    if *allowed {
        Ok(())
    } else {
        Err(AdmissionDenied)
    }
}

type Policy = fn(&Header, &bool) -> Result<(), AdmissionDenied>;
pub(super) type AppBridge = Bridge<'static, Command, bool, Output, InspectError, Policy>;

pub(super) fn bridge<
    C: IoClient<Request = FsRequest, Response = FsResponse, Error = FsError> + 'static,
>(
    task: Option<InspectTask<C>>,
    ast_task: Option<AstGraphTask<C>>,
) -> Result<AppBridge, String> {
    forge_core::command::validate_descriptors(Catalog.descriptors()).map_err(|e| e.to_string())?;
    let mut routes = RegistryBuilder::new();
    if let Some(task) = task {
        let provider = Singleton::new(task);
        routes
            .register(
                RouteKey::new(Catalog.descriptors()[0].name, 1).map_err(|e| e.to_string())?,
                Kind::Inspect,
                move |command, _: &bool| {
                    if !matches!(command, Command::Inspect) {
                        return Err(InspectError::Protocol("inspect binding mismatch"));
                    }
                    let lease = provider.acquire().unwrap_or_else(|never| match never {});
                    lease
                        .run(InspectRequest::Project)
                        .map(|report| Output::Report(Box::new(report)))
                },
            )
            .map_err(|e| e.to_string())?;
    }
    if let Some(ast_task) = ast_task {
        let provider = Singleton::new(ast_task);
        routes
            .register(
                RouteKey::new(Catalog.descriptors()[1].name, 1).map_err(|e| e.to_string())?,
                Kind::AstGraph,
                move |command, _: &bool| {
                    if !matches!(command, Command::AstGraph) {
                        return Err(InspectError::Protocol("ast-graph binding mismatch"));
                    }
                    let lease = provider.acquire().unwrap_or_else(|never| match never {});
                    lease
                        .run(AstGraphRequest::Workspace)
                        .map(|report| Output::AstGraph(Box::new(report)))
                },
            )
            .map_err(|e| e.to_string())?;
    }
    routes
        .register(
            RouteKey::new(Catalog.descriptors()[2].name, 1).map_err(|e| e.to_string())?,
            Kind::Help,
            |command, _: &bool| {
                if !matches!(command, Command::Help) {
                    return Err(InspectError::Protocol("help binding mismatch"));
                }
                Ok(Output::Help(help()))
            },
        )
        .map_err(|e| e.to_string())?;
    Ok(Bridge::new(routes.freeze(), admit as Policy))
}
