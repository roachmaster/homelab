//! Bounded, effect-free conversion from OS arguments to a finite command enum.
//! Only template-file paths may contain non-UTF-8 bytes. No file is opened here.

use super::{
    catalog::{HELP_ROUTE, METHODS_ROUTE, RENDER_ROUTE},
    error::CliError,
};
use forge_core::ingress::Payload;
use std::{ffi::OsString, path::PathBuf};

pub(super) const MAX_ARGUMENTS: usize = 256;
pub(super) const MAX_BINDINGS: usize = 128;
pub(super) const MAX_ARGUMENT_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, PartialEq)]
pub(super) enum Source {
    Inline(String),
    File(PathBuf),
}

#[derive(Debug, PartialEq)]
pub(super) enum Scalar {
    Text(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    Null,
}

#[derive(Debug, PartialEq)]
pub(super) struct Binding {
    pub name: String,
    pub value: Scalar,
}

#[derive(Debug, PartialEq)]
pub(super) struct RenderRequest {
    pub source: Source,
    pub bindings: Vec<Binding>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HelpTarget {
    Render,
    Methods,
}

#[derive(Debug, PartialEq)]
pub(super) enum Command {
    Render(RenderRequest),
    Methods,
    Help(Option<HelpTarget>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Render,
    Methods,
    Help,
}

impl Payload for Command {
    type Kind = Kind;

    fn kind(&self) -> Kind {
        match self {
            Self::Render(_) => Kind::Render,
            Self::Methods => Kind::Methods,
            Self::Help(_) => Kind::Help,
        }
    }
}

#[derive(Debug, PartialEq)]
pub(super) struct Invocation {
    pub route: &'static str,
    pub command: Command,
}

fn usage(message: &str) -> CliError {
    CliError::Usage(message.into())
}

fn utf8(argument: OsString) -> Result<String, CliError> {
    argument
        .into_string()
        .map_err(|_| usage("arguments other than --template-file paths must be UTF-8"))
}

fn is_help(argument: &str) -> bool {
    matches!(argument, "-h" | "--help")
}

fn help_invocation(target: Option<HelpTarget>) -> Invocation {
    Invocation {
        route: HELP_ROUTE,
        command: Command::Help(target),
    }
}

/// Arguments exclude the executable name. Check the entire input's count/byte
/// bounds before cloning names or values, even when a help token is present.
/// Option operands are literal data: a value equal to `--help` is not a flag.
pub(super) fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Invocation, CliError> {
    let mut bounded = Vec::new();
    let mut bytes = 0usize;
    for argument in args {
        if bounded.len() == MAX_ARGUMENTS {
            return Err(usage("at most 256 arguments are accepted"));
        }
        bytes = bytes
            .checked_add(argument.as_encoded_bytes().len())
            .ok_or_else(|| usage("total argument bytes exceed 2 MiB"))?;
        if bytes > MAX_ARGUMENT_BYTES {
            return Err(usage("total argument bytes exceed 2 MiB"));
        }
        bounded.push(argument);
    }
    let mut args = bounded.into_iter();
    let Some(verb) = args.next() else {
        return Ok(help_invocation(None));
    };
    match utf8(verb)?.as_str() {
        "render" => parse_render(args),
        "methods" => {
            if let Some(argument) = args.next() {
                if !is_help(&utf8(argument)?) || args.next().is_some() {
                    return Err(usage("methods accepts only an optional --help or -h"));
                }
                Ok(help_invocation(Some(HelpTarget::Methods)))
            } else {
                Ok(Invocation {
                    route: METHODS_ROUTE,
                    command: Command::Methods,
                })
            }
        }
        "help" => {
            let target = match args.next().map(utf8).transpose()?.as_deref() {
                None => None,
                Some("render") => Some(HelpTarget::Render),
                Some("methods") => Some(HelpTarget::Methods),
                _ => {
                    return Err(usage(
                        "help accepts only the optional target render or methods",
                    ))
                }
            };
            if args.next().is_some() {
                return Err(usage("help accepts at most one target"));
            }
            Ok(help_invocation(target))
        }
        "--help" | "-h" => {
            if args.next().is_some() {
                return Err(usage("global --help or -h accepts no additional arguments"));
            }
            Ok(help_invocation(None))
        }
        _ => Err(usage("expected render, methods or help")),
    }
}

fn operand(args: &mut std::vec::IntoIter<OsString>) -> Result<OsString, CliError> {
    args.next()
        .ok_or_else(|| usage("option is missing its value"))
}

fn parse_render(mut args: std::vec::IntoIter<OsString>) -> Result<Invocation, CliError> {
    let mut source = None;
    let mut bindings = Vec::new();
    let mut help = false;
    while let Some(argument) = args.next() {
        let option = utf8(argument)?;
        match option.as_str() {
            "--help" | "-h" => {
                if help {
                    return Err(usage("help may be requested only once"));
                }
                help = true;
            }
            "--template" | "--template-file" => {
                if source.is_some() {
                    return Err(usage(
                        "choose exactly one --template or --template-file source",
                    ));
                }
                let value = operand(&mut args)?;
                source = Some(if option == "--template" {
                    Source::Inline(utf8(value)?)
                } else {
                    if value.is_empty() {
                        return Err(usage("--template-file requires a nonempty path"));
                    }
                    Source::File(PathBuf::from(value))
                });
            }
            "--text" | "--int" | "--float" | "--bool" | "--null" => {
                let value = utf8(operand(&mut args)?)?;
                append_binding(&mut bindings, &option, &value)?;
            }
            _ => {
                return Err(usage(
                    "render received an unknown option or extra positional argument",
                ))
            }
        }
    }
    // Help does not suppress any earlier malformed/unknown option or value.
    // Only render's required source is waived for this separate help command.
    if help {
        return Ok(help_invocation(Some(HelpTarget::Render)));
    }
    let source =
        source.ok_or_else(|| usage("render requires exactly one --template or --template-file"))?;
    Ok(Invocation {
        route: RENDER_ROUTE,
        command: Command::Render(RenderRequest { source, bindings }),
    })
}

fn valid_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    matches!(bytes.next(), Some(b'a'..=b'z' | b'A'..=b'Z' | b'_'))
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn append_binding(bindings: &mut Vec<Binding>, option: &str, input: &str) -> Result<(), CliError> {
    if bindings.len() == MAX_BINDINGS {
        return Err(usage("at most 128 named bindings are accepted"));
    }
    let (name, value) = if option == "--null" {
        (input, "")
    } else {
        input
            .split_once('=')
            .ok_or_else(|| usage("typed bindings require NAME=VALUE"))?
    };
    if !valid_name(name) {
        return Err(usage("binding names must match [A-Za-z_][A-Za-z0-9_]*"));
    }
    if bindings.iter().any(|binding| binding.name == name) {
        return Err(usage(
            "binding names must be unique across all scalar types",
        ));
    }
    let value = match option {
        "--text" => Scalar::Text(value.into()),
        "--int" => Scalar::Int(
            value
                .parse()
                .map_err(|_| usage("--int requires a signed 64-bit integer"))?,
        ),
        "--float" => {
            let number: f64 = value
                .parse()
                .map_err(|_| usage("--float requires a finite floating-point number"))?;
            if !number.is_finite() {
                return Err(usage("--float requires a finite floating-point number"));
            }
            Scalar::Float(number)
        }
        "--bool" => Scalar::Bool(match value {
            "true" => true,
            "false" => false,
            _ => return Err(usage("--bool requires exactly true or false")),
        }),
        "--null" => Scalar::Null,
        _ => return Err(usage("unknown binding type")),
    };
    bindings.push(Binding {
        name: name.into(),
        value,
    });
    Ok(())
}

#[cfg(test)]
#[path = "input_test.rs"]
mod tests;
