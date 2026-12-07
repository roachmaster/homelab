//! Portal-specific `/forge/v1/dispatch` command sum and admission shim over
//! `forge_web_host::dispatch`.

use forge_core::ingress::{AdmissionDenied, Header, Payload};
use forge_ide_ui::protocol::{PreparedEditWrite, PreparedInspection, PreparedSource, UiEvent};
use serde::Deserialize;

pub(crate) use forge_web_host::dispatch::{
    admit_with, Bridge, BridgeBuilder, DispatchContext as Context, DispatchReply,
    SESSION_OPEN_DESTINATION, SESSION_RESUME_DESTINATION,
};
pub(crate) use forge_web_host::http::Rejection;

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

pub(crate) type Reply = DispatchReply<UiEvent>;

pub(super) fn admit(header: &Header, c: &Context) -> Result<(), AdmissionDenied> {
    admit_with(header, c, |destination| {
        matches!(destination, "ide.inspect" | "ide.source" | "ide.edit_write")
            || crate::relays::work::handles(destination)
            || crate::relays::usage::handles(destination)
    })
}

pub(super) type AppBridge = Bridge<Command, UiEvent>;
