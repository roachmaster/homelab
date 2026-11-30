//! Opt-in single-shot terminal adapter. Rendering/public assembly do not require
//! this feature. No JSON fallback, shell execution, output-file writing or plugins.
mod application;
mod catalog;
mod input;
mod io;
mod task;

use self::io::{register_native_io, ConsoleRequest, ReadSource, SourceError};
use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use std::{error::Error, ffi::OsString, fmt};

#[derive(Debug)]
enum CliError {
    Usage(String),
    Source(SourceError),
    Template(crate::TemplateError),
    Assembly(crate::assembly::AssemblyError),
    Registration(forge_core::bootstrap::RegistrationError),
    Validation(forge_core::bootstrap::ValidationError),
    Header(forge_core::ingress::HeaderError),
    Descriptor(forge_core::command::DescriptorError),
    Duplicate(forge_core::bridge::DuplicateRoute),
    Invariant(&'static str),
}
impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Usage(e) => f.write_str(e),
            Self::Source(e) => e.fmt(f),
            Self::Template(e) => e.fmt(f),
            Self::Assembly(e) => e.fmt(f),
            Self::Registration(e) => e.fmt(f),
            Self::Validation(e) => e.fmt(f),
            Self::Header(e) => e.fmt(f),
            Self::Descriptor(e) => e.fmt(f),
            Self::Duplicate(e) => e.fmt(f),
            Self::Invariant(e) => f.write_str(e),
        }
    }
}
impl Error for CliError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Source(e) => Some(e),
            Self::Template(e) => Some(e),
            Self::Assembly(e) => Some(e),
            Self::Registration(e) => Some(e),
            Self::Validation(e) => Some(e),
            Self::Header(e) => Some(e),
            Self::Descriptor(e) => Some(e),
            Self::Duplicate(e) => Some(e),
            _ => None,
        }
    }
}

/// Run the single-shot CLI with arguments excluding `argv[0]`. Exit codes: 0 for
/// success (including a downstream closed stdout pipe), 2 for usage, 1 for work or
/// other console failures. Errors never emit a partial rendered document; an OS
/// write failure can still follow partial byte delivery. No task/client executes
/// for help beyond the console operation that presents it.
pub fn run(args: impl IntoIterator<Item = OsString>) -> u8 {
    let result = register_native_io()
        .map_err(CliError::Registration)
        .and_then(|group| {
            Registry::new()
                .register(group)
                .map_err(|error| CliError::Registration(error.into_parts().2))?
                .freeze()
                .map_err(|error| CliError::Validation(error.into_parts().1))
        });
    let frozen = match result {
        Ok(registry) => registry,
        Err(error) => {
            eprintln!("I/O setup failed: {error}");
            return 1;
        }
    };
    let ((), factory) = frozen.into_factories();
    let (source, console) = factory.create().unwrap_or_else(|never| match never {});
    let console = Singleton::new(console);
    run_with(
        args,
        source,
        console.acquire().unwrap_or_else(|never| match never {}),
    )
}
fn run_with<C, O>(args: impl IntoIterator<Item = OsString>, source: C, console: &O) -> u8
where
    C: IoClient<Request = ReadSource, Response = String, Error = SourceError> + 'static,
    O: IoClient<Request = ConsoleRequest, Response = (), Error = std::io::Error>,
{
    let invocation = match input::parse(args) {
        Ok(value) => value,
        Err(error) => {
            return diagnostic(
                console,
                format!("error: {error}\nUse --help for usage.\n"),
                2,
            )
        }
    };
    let result = application::Application::bootstrap(source).and_then(|app| app.invoke(invocation));
    match result {
        Ok(text) => match console.execute(ConsoleRequest::Output(text)) {
            Ok(()) => 0,
            Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => 0,
            Err(error) => diagnostic(console, format!("output error: {error}\n"), 1),
        },
        Err(error) => diagnostic(console, format!("error: {error}\n"), 1),
    }
}

fn diagnostic<O>(console: &O, text: String, code: u8) -> u8
where
    O: IoClient<Request = ConsoleRequest, Response = (), Error = std::io::Error>,
{
    if console.execute(ConsoleRequest::Diagnostic(text)).is_ok() {
        code
    } else {
        1
    }
}

#[cfg(test)]
mod tests;
