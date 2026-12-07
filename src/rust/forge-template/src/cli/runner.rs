//! Single-shot CLI entry point and console dispatch.

use super::{
    application,
    error::CliError,
    input,
    io::{register_native_io, ConsoleRequest, ReadSource, SourceError},
};
use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use std::ffi::OsString;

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

pub(super) fn run_with<C, O>(args: impl IntoIterator<Item = OsString>, source: C, console: &O) -> u8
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
