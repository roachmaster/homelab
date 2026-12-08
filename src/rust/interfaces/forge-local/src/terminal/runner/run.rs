//! One invocation: startup options, a command, or a bounded session.
use super::output::format_output;
use crate::terminal::console::{ConsoleRequest, ConsoleResponse, InputLine};
use crate::terminal::help::HELP_OPTION;
use crate::terminal::parser::{
    decode, decode_session, parse_options, safe_text, session_arguments, Mode,
};
use crate::{Application, CommandInfo};
use forge_core::io_client::IoClient;
use std::{ffi::OsString, io};

const STARTUP_HELP: &str = "Forge local system\n\
Usage: forge [--node-id ID] [--cwd PATH | --no-disk] [--no-jobs] COMMAND [ARGUMENTS]\n\
       forge [OPTIONS] --session\n\
       forge [OPTIONS] --help\n\
Options precede the command. --cwd requires the disk build feature.\n\
Session: one command per line; paths are literal remaining text, not shell syntax.\n\
Use help, help COMMAND or COMMAND --help; exit or quit ends a session.\n\
Jobs are volatile and only advance through jobs.step; no work runs while waiting for input.\n\
No remote-node, shell, create or delete commands are implemented.\n";

#[cfg(feature = "terminal-jenkins")]
const JENKINS_HELP: &str = "\nJenkins: --jenkins-config PATH selects private file configuration.\n\
Jenkins commands are optional and use the configured account; writes require explicit allow_mutations.\n\
Session Jenkins arguments use whitespace separation, without shell quoting or expansion.\n";
#[cfg(not(feature = "terminal-jenkins"))]
const JENKINS_HELP: &str = "";

pub(super) struct Failure {
    code: u8,
    message: String,
    stop_session: bool,
}
impl Failure {
    fn usage(message: impl Into<String>) -> Self {
        Self {
            code: 2,
            message: message.into(),
            stop_session: false,
        }
    }
    fn runtime(message: impl Into<String>) -> Self {
        Self {
            code: 1,
            message: message.into(),
            stop_session: false,
        }
    }
    fn console(message: impl Into<String>) -> Self {
        Self {
            code: 1,
            message: message.into(),
            stop_session: true,
        }
    }
}

/// Execute one invocation. Returns 0 success, 2 bad input/configuration, or 1
/// construction/application/console failure. A session continues after command
/// errors and returns the highest code encountered. No hidden retry occurs.
pub fn run<C>(args: Vec<OsString>, console: &C) -> u8
where
    C: IoClient<Request = ConsoleRequest, Response = ConsoleResponse, Error = io::Error>,
{
    match run_inner(args, console) {
        Ok(code) => code,
        Err(error) => report(console, error).unwrap_or(1),
    }
}

fn run_inner<C>(args: Vec<OsString>, console: &C) -> Result<u8, Failure>
where
    C: IoClient<Request = ConsoleRequest, Response = ConsoleResponse, Error = io::Error>,
{
    let options = parse_options(args).map_err(Failure::usage)?;
    #[cfg(feature = "terminal-jenkins")]
    let jenkins = options
        .jenkins_config
        .as_ref()
        .map(|path| crate::terminal::jenkins::configured(path.clone()))
        .transpose()
        .map_err(Failure::usage)?;
    #[cfg(feature = "jobs")]
    let enable_jobs = options.jobs;
    let (config, mode) = options
        .into_config()
        .map_err(|error| Failure::runtime(error.to_string()))?;
    #[cfg(feature = "jobs")]
    let assembled = if enable_jobs {
        let base = crate::terminal::jobs::fresh_base().map_err(Failure::runtime)?;
        let jobs = crate::jobs::JobsConfig::local(base);
        #[cfg(feature = "terminal-jenkins")]
        {
            if let Some(client) = jenkins {
                Application::bootstrap_with_jobs_and_jenkins(config, jobs, client)
            } else {
                Application::bootstrap_with_jobs(config, jobs)
            }
        }
        #[cfg(not(feature = "terminal-jenkins"))]
        Application::bootstrap_with_jobs(config, jobs)
    } else {
        #[cfg(feature = "terminal-jenkins")]
        {
            if let Some(client) = jenkins {
                Application::bootstrap_with_jenkins(config, client)
            } else {
                Application::bootstrap(config)
            }
        }
        #[cfg(not(feature = "terminal-jenkins"))]
        Application::bootstrap(config)
    };
    #[cfg(all(not(feature = "jobs"), feature = "terminal-jenkins"))]
    let assembled = if let Some(client) = jenkins {
        Application::bootstrap_with_jenkins(config, client)
    } else {
        Application::bootstrap(config)
    };
    #[cfg(all(not(feature = "jobs"), not(feature = "terminal-jenkins")))]
    let assembled = Application::bootstrap(config);
    let app = assembled.map_err(|error| {
        if error.is_configuration() {
            Failure::usage(error.to_string())
        } else {
            Failure::runtime(error.to_string())
        }
    })?;
    match mode {
        Mode::Help => {
            show_help(&app, console)?;
            Ok(0)
        }
        Mode::Command(args) => {
            run_command(&app, args, false, console)?;
            Ok(0)
        }
        Mode::Session => session(&app, console),
    }
}

fn write<C>(console: &C, request: ConsoleRequest) -> Result<(), Failure>
where
    C: IoClient<Request = ConsoleRequest, Response = ConsoleResponse, Error = io::Error>,
{
    match console
        .execute(request)
        .map_err(|error| Failure::console(error.to_string()))?
    {
        ConsoleResponse::Written => Ok(()),
        _ => Err(Failure::console(
            "console returned the wrong response variant",
        )),
    }
}
fn report<C>(console: &C, failure: Failure) -> Result<u8, ()>
where
    C: IoClient<Request = ConsoleRequest, Response = ConsoleResponse, Error = io::Error>,
{
    let message = format!("error: {}\n", safe_text(&failure.message));
    if write(console, ConsoleRequest::WriteErr(message)).is_err() {
        Err(())
    } else {
        Ok(failure.code)
    }
}

fn show_help<C>(app: &Application, console: &C) -> Result<(), Failure>
where
    C: IoClient<Request = ConsoleRequest, Response = ConsoleResponse, Error = io::Error>,
{
    // Discovery is itself an admitted typed application command.
    let commands = app
        .commands()
        .map_err(|error| Failure::runtime(error.to_string()))?;
    write(
        console,
        ConsoleRequest::WriteOut(format!(
            "{STARTUP_HELP}{JENKINS_HELP}\n{}",
            crate::terminal::help::catalog(&commands)
        )),
    )
}
fn find_command<'a>(commands: &'a [CommandInfo], name: &str) -> Result<&'a CommandInfo, Failure> {
    commands
        .iter()
        .find(|command| command.route.destination() == name)
        .ok_or_else(|| Failure::usage(format!("unknown or unavailable command {name:?}; use help")))
}
fn show_command_help<C>(app: &Application, name: &str, console: &C) -> Result<(), Failure>
where
    C: IoClient<Request = ConsoleRequest, Response = ConsoleResponse, Error = io::Error>,
{
    let commands = app
        .commands()
        .map_err(|error| Failure::runtime(error.to_string()))?;
    let info = find_command(&commands, name)?;
    write(
        console,
        ConsoleRequest::WriteOut(crate::terminal::help::command_help(info)),
    )
}
pub(super) fn run_command<C>(
    app: &Application,
    args: Vec<OsString>,
    literal_session: bool,
    console: &C,
) -> Result<(), Failure>
where
    C: IoClient<Request = ConsoleRequest, Response = ConsoleResponse, Error = io::Error>,
{
    let name = args
        .first()
        .ok_or_else(|| Failure::usage("missing command"))?
        .to_str()
        .ok_or_else(|| Failure::usage("command name must be UTF-8"))?;
    if name == "help" || HELP_OPTION.matches(args[0].as_os_str()) {
        return match args.len() {
            1 => show_help(app, console),
            2 if name == "help" => {
                let target = args[1]
                    .to_str()
                    .ok_or_else(|| Failure::usage("help target must be UTF-8"))?;
                show_command_help(app, target, console)
            }
            _ => Err(Failure::usage(
                "use help, help COMMAND, or COMMAND --help without other arguments",
            )),
        };
    }
    let commands = app
        .commands()
        .map_err(|error| Failure::runtime(error.to_string()))?;
    let info = find_command(&commands, name)?;
    if args.len() == 2 && HELP_OPTION.matches(args[1].as_os_str()) {
        return write(
            console,
            ConsoleRequest::WriteOut(crate::terminal::help::command_help(info)),
        );
    }
    let payload = if literal_session {
        decode_session(info, &args[1..])
    } else {
        decode(info, &args[1..])
    }
    .map_err(Failure::usage)?;
    let result = app
        .invoke(info.route.clone(), payload)
        .map_err(|error| Failure::runtime(error.to_string()))?;
    write(console, ConsoleRequest::WriteOut(format_output(result)))
}

pub(super) fn session<C>(app: &Application, console: &C) -> Result<u8, Failure>
where
    C: IoClient<Request = ConsoleRequest, Response = ConsoleResponse, Error = io::Error>,
{
    write(
        console,
        ConsoleRequest::WriteOut("Forge local session. Type help; exit ends the session.\n".into()),
    )?;
    let mut code = 0;
    loop {
        write(console, ConsoleRequest::WriteOut("forge> ".into()))?;
        let line = match console
            .execute(ConsoleRequest::ReadLine)
            .map_err(|error| Failure::runtime(error.to_string()))?
        {
            ConsoleResponse::Input(line) => line,
            _ => return Err(Failure::runtime("console returned the wrong input variant")),
        };
        match line {
            InputLine::End => {
                write(console, ConsoleRequest::WriteOut("\n".into()))?;
                break;
            }
            InputLine::Rejected(message) => match report(console, Failure::usage(message)) {
                Ok(result) => code = code.max(result),
                Err(()) => return Ok(1),
            },
            InputLine::Line(line) => {
                let args = session_arguments(&line);
                if args.is_empty() {
                    continue;
                }
                if args.len() == 1 && matches!(args[0].to_str(), Some("exit" | "quit")) {
                    break;
                }
                if let Err(error) = run_command(app, args, true, console) {
                    let stop = error.stop_session;
                    match report(console, error) {
                        Ok(result) => code = code.max(result),
                        Err(()) => return Ok(1),
                    }
                    if stop {
                        return Ok(1);
                    }
                }
            }
        }
    }
    Ok(code)
}
