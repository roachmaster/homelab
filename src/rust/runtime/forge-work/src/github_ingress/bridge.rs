//! Shared `forge_core::bridge::Bridge` registration for `git.github.event.ingest@1`.
//!
//! Binds the `git.github.event.ingest` destination (`Forge-Contract-Version: 1`)
//! into a frozen `forge_core::bridge::Bridge` behind `GitHubIngestAdmissionPolicy`
//! so the runner front door dispatches observer events through the same typed
//! Bridge contract as every other Forge capability.

use super::service::GitHubIngestDispatchPort;
use super::types::{
    GitHubEventIngestAccepted, GitHubEventIngestInput, GitHubIngestError,
    GITHUB_EVENT_INGEST_DESTINATION,
};
use forge_core::bridge::{Bridge, DispatchError, RegistryBuilder};
use forge_core::ingress::{AdmissionDenied, AdmissionPolicy, Envelope, Header, Payload, RouteKey};
use std::sync::Arc;

/// Bridge route kind for GitHub ingress destinations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitHubIngestKind {
    EventIngest,
}

impl GitHubIngestKind {
    pub const fn destination(self) -> &'static str {
        match self {
            Self::EventIngest => GITHUB_EVENT_INGEST_DESTINATION,
        }
    }
}

/// Typed payload carried across the frozen GitHub ingress `Bridge`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitHubIngestPayload {
    EventIngest(GitHubEventIngestInput),
}

impl Payload for GitHubIngestPayload {
    type Kind = GitHubIngestKind;

    fn kind(&self) -> Self::Kind {
        match self {
            Self::EventIngest(_) => GitHubIngestKind::EventIngest,
        }
    }
}

/// Per-dispatch context supplied by the host front door after transport/HMAC checks.
pub struct GitHubIngestContext {
    pub service: Arc<dyn GitHubIngestDispatchPort>,
    pub admission_open: bool,
    pub signature_verified: bool,
}

impl GitHubIngestContext {
    pub fn new(
        service: Arc<dyn GitHubIngestDispatchPort>,
        admission_open: bool,
        signature_verified: bool,
    ) -> Self {
        Self {
            service,
            admission_open,
            signature_verified,
        }
    }
}

/// Admission policy enforced by the frozen `GitHubIngestBridge` before any handler runs.
pub struct GitHubIngestAdmissionPolicy;

impl AdmissionPolicy<GitHubIngestContext> for GitHubIngestAdmissionPolicy {
    fn admit(
        &self,
        _header: &Header,
        context: &GitHubIngestContext,
    ) -> Result<(), AdmissionDenied> {
        if context.admission_open && context.signature_verified {
            Ok(())
        } else {
            Err(AdmissionDenied)
        }
    }
}

/// Frozen `forge_core::bridge::Bridge` for `git.github.event.ingest@1`.
pub type GitHubIngestBridge = Bridge<
    'static,
    GitHubIngestPayload,
    GitHubIngestContext,
    GitHubEventIngestAccepted,
    GitHubIngestError,
    GitHubIngestAdmissionPolicy,
>;

/// Build the canonical version-1 `RouteKey` for a GitHub ingress kind.
pub fn route_key(kind: GitHubIngestKind) -> Result<RouteKey, GitHubIngestError> {
    RouteKey::new(kind.destination(), 1)
        .map_err(|_| GitHubIngestError::invalid("invalid GitHub ingest route key"))
}

/// Register `git.github.event.ingest@1` on `RegistryBuilder` and freeze the `Bridge`.
pub fn github_ingress_bridge() -> Result<GitHubIngestBridge, GitHubIngestError> {
    let mut builder: RegistryBuilder<
        'static,
        GitHubIngestPayload,
        GitHubIngestContext,
        GitHubEventIngestAccepted,
        GitHubIngestError,
    > = RegistryBuilder::new();
    builder
        .register(
            route_key(GitHubIngestKind::EventIngest)?,
            GitHubIngestKind::EventIngest,
            |payload, ctx| match payload {
                GitHubIngestPayload::EventIngest(input) => ctx.service.ingest(input),
            },
        )
        .map_err(|_| GitHubIngestError::Unavailable("duplicate GitHub ingest route".into()))?;
    Ok(Bridge::new(builder.freeze(), GitHubIngestAdmissionPolicy))
}

/// Dispatch an admitted `git.github.event.ingest@1` command through the frozen `Bridge`.
pub fn dispatch_via_bridge(
    bridge: &GitHubIngestBridge,
    destination: &str,
    correlation: &str,
    input: GitHubEventIngestInput,
    context: &GitHubIngestContext,
) -> Result<GitHubEventIngestAccepted, GitHubIngestError> {
    let key = RouteKey::new(destination, 1)
        .map_err(|_| GitHubIngestError::invalid("invalid Forge-Destination"))?;
    let header = Header::new(key, correlation)
        .map_err(|_| GitHubIngestError::invalid("invalid Forge-Request-Id"))?;
    bridge
        .dispatch(
            Envelope::new(header, GitHubIngestPayload::EventIngest(input)),
            context,
        )
        .map(|response| response.payload)
        .map_err(|err| match err {
            DispatchError::Handler(err) => err,
            DispatchError::Admission(_) => {
                GitHubIngestError::rejected(403, "denied", "GitHub ingress admission denied")
            }
            DispatchError::UnknownRoute(_) => GitHubIngestError::rejected(
                404,
                "not_found",
                "unknown GitHub ingress destination",
            ),
            DispatchError::PayloadMismatch(_) => GitHubIngestError::invalid(
                "payload variant disagrees with registered GitHub ingress route",
            ),
        })
}
