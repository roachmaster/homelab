//! Header-routed IDE command, reply, rejection, admission, and bridge types.

use forge_core::bridge::Bridge;
use forge_core::ingress::{AdmissionDenied, Header, Payload};
use forge_ide_ui::protocol::{PreparedEditWrite, PreparedInspection, PreparedSource, UiEvent};
use serde::{Deserialize, Serialize};
use std::time::Instant;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Command {
    Pair { request_id: String, code: String },
    Resume { request_id: String },
    Inspect { request: PreparedInspection },
    Source { request: PreparedSource },
    EditWrite { request: PreparedEditWrite },
}

#[derive(PartialEq, Eq)]
pub(crate) enum Kind {
    Pair,
    Resume,
    Inspect,
    Source,
    EditWrite,
}

impl Payload for Command {
    type Kind = Kind;
    fn kind(&self) -> Kind {
        match self {
            Self::Pair { .. } => Kind::Pair,
            Self::Resume { .. } => Kind::Resume,
            Self::Inspect { .. } => Kind::Inspect,
            Self::Source { .. } => Kind::Source,
            Self::EditWrite { .. } => Kind::EditWrite,
        }
    }
}

#[derive(Serialize)]
pub(crate) struct Reply {
    pub protocol_version: u16,
    pub event: UiEvent,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub csrf: Option<String>,
    #[serde(skip)]
    pub cookie: Option<String>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Rejection {
    Invalid,
    Denied,
    Limit,
    Unavailable,
}

impl Rejection {
    pub fn status(self) -> u16 {
        match self {
            Self::Invalid => 400,
            Self::Denied => 401,
            Self::Limit => 413,
            Self::Unavailable => 503,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Invalid => "invalid_request",
            Self::Denied => "denied",
            Self::Limit => "limit",
            Self::Unavailable => "unavailable",
        }
    }
}

pub(crate) struct Context {
    pub authenticated: bool,
    pub trusted_proxy: bool,
    pub csrf_valid: bool,
    pub request_id: String,
    pub target: Option<(String, String)>,
    pub expiry: Option<u64>,
    pub deadline: Instant,
}

pub(super) fn admit(header: &Header, c: &Context) -> Result<(), AdmissionDenied> {
    match header.route().destination() {
        "ui.session.open" if !c.trusted_proxy => Ok(()),
        "ui.session.resume" if c.authenticated || c.trusted_proxy => Ok(()),
        "ide.inspect" | "ide.source" | "ide.edit_write" if c.authenticated && c.csrf_valid => {
            Ok(())
        }
        destination
            if (crate::relays::work::handles(destination)
                || crate::relays::usage::handles(destination))
                && c.authenticated
                && c.csrf_valid =>
        {
            Ok(())
        }
        _ => Err(AdmissionDenied),
    }
}

pub(super) type AppBridge = Bridge<
    'static,
    Command,
    Context,
    Reply,
    Rejection,
    fn(&Header, &Context) -> Result<(), AdmissionDenied>,
>;
