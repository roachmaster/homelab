use super::{
    bridge::{bridge, Command, Output, AST_GRAPH_ROUTE, HELP_ROUTE, ROUTE},
    parse::{parse, AstFormat, Invocation},
};
use crate::{
    boot::{register_ast_graph, register_ide, AstGraphConfig, IdeConfig},
    io_client::NativeFiles,
    yaml,
};
use forge_core::bootstrap::Registry;
use forge_core::ingress::{Envelope, Header, RouteKey};
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::{
    ffi::OsString,
    io::{self, Write},
    path::PathBuf,
};

const MAX_OUTPUT: usize = 16 * 1024 * 1024;
const MAX_AST_OUTPUT: usize = 64 * 1024 * 1024;

enum ConsoleRequest {
    Output(Vec<u8>),
    Diagnostic(String),
}

struct Console;

impl IoClient for Console {
    type Request = ConsoleRequest;
    type Response = ();
    type Error = io::Error;
    fn execute(&self, request: ConsoleRequest) -> io::Result<()> {
        match request {
            ConsoleRequest::Output(bytes) => {
                let mut w = io::stdout().lock();
                w.write_all(&bytes)?;
                w.flush()
            }
            ConsoleRequest::Diagnostic(message) => {
                let mut w = io::stderr().lock();
                w.write_all(message.as_bytes())?;
                w.flush()
            }
        }
    }
}

fn resolve_root(root: PathBuf) -> Result<PathBuf, String> {
    if root.is_absolute() {
        Ok(root)
    } else {
        Ok(std::env::current_dir()
            .map_err(|e| e.to_string())?
            .join(root))
    }
}

fn execute(invocation: Invocation) -> Result<(Vec<u8>, u8), String> {
    let mut ast_format = AstFormat::Yaml;
    let (app, route, command) = match invocation {
        Invocation::Help => (
            bridge::<NativeFiles>(None, None)?,
            HELP_ROUTE,
            Command::Help,
        ),
        Invocation::Inspect(root) => {
            let root = resolve_root(root)?;
            let group =
                register_ide("ide.project", IdeConfig::project(root)).map_err(|e| e.to_string())?;
            let pending = Registry::new()
                .register(group)
                .map_err(|e| e.reason().to_string())?;
            let frozen = pending.freeze().map_err(|e| e.reason().to_string())?;
            let ((), factory) = frozen.into_factories();
            // Explicit startup authority acquisition only: walking/reading starts
            // inside the admitted task. No caller-provided remote authentication.
            let task = factory.create().map_err(|e| e.to_string())?;
            (bridge(Some(task), None)?, ROUTE, Command::Inspect)
        }
        Invocation::AstGraph { root, format } => {
            ast_format = format;
            let root = resolve_root(root)?;
            let group = register_ast_graph("ide.ast_graph", AstGraphConfig::project(root))
                .map_err(|e| e.to_string())?;
            let pending = Registry::new()
                .register(group)
                .map_err(|e| e.reason().to_string())?;
            let frozen = pending.freeze().map_err(|e| e.reason().to_string())?;
            let ((), factory) = frozen.into_factories();
            let task = factory.create().map_err(|e| e.to_string())?;
            (
                bridge(None, Some(task))?,
                AST_GRAPH_ROUTE,
                Command::AstGraph,
            )
        }
    };
    let header = Header::new(
        RouteKey::new(route, 1).map_err(|e| e.to_string())?,
        "ide-cli",
    )
    .map_err(|e| e.to_string())?;
    match app
        .dispatch(Envelope::new(header, command), &true)
        .map_err(|e| e.to_string())?
        .payload
    {
        Output::Help(text) => Ok((text.into_bytes(), 0)),
        Output::Report(report) => {
            let code = if report.complete { 0 } else { 3 };
            yaml::to_yaml(&report, MAX_OUTPUT)
                .map(|bytes| (bytes, code))
                .map_err(|e| e.to_string())
        }
        Output::AstGraph(report) => {
            let code = if report.complete { 0 } else { 3 };
            match ast_format {
                AstFormat::Yaml => yaml::to_ast_graph_yaml(&report, MAX_AST_OUTPUT)
                    .map(|bytes| (bytes, code))
                    .map_err(|e| e.to_string()),
                AstFormat::Json => {
                    yaml::to_ast_graph_json(&report, MAX_AST_OUTPUT).map(|bytes| (bytes, code))
                }
            }
        }
    }
}

/// Arguments exclude the executable name. Returns 0 success/help, 1 operational
/// failure, 2 usage, or 3 an emitted incomplete report. Broken stdout pipe is quiet.
pub fn run(args: impl IntoIterator<Item = OsString>) -> u8 {
    let invocation = match parse(args) {
        Ok(i) => i,
        Err(e) => {
            let _ = Console.execute(ConsoleRequest::Diagnostic(format!("error: {e}\n")));
            return 2;
        }
    };
    match execute(invocation) {
        Ok((bytes, code)) => match Console.execute(ConsoleRequest::Output(bytes)) {
            Ok(()) => code,
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => 0,
            Err(e) => {
                let _ = Console.execute(ConsoleRequest::Diagnostic(format!("output: {e}\n")));
                1
            }
        },
        Err(e) => {
            let _ = Console.execute(ConsoleRequest::Diagnostic(format!("error: {e}\n")));
            1
        }
    }
}
