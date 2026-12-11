//! Typed domain contracts for `git.github.event.ingest@1`.

use crate::event_delivery::BranchPublishedEvent;
use std::fmt;
use uuid::Uuid;

pub const GITHUB_EVENT_INGEST_DESTINATION: &str = "git.github.event.ingest";
pub const GITHUB_EVENT_INGEST_PRINCIPAL: &str = "forge_github_observer";
pub const GITHUB_EVENT_INGEST_KIND: &str = "git_github_event_ingest";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitHubEventSource {
    EtagPoll,
    TunnelWebhook,
}

impl GitHubEventSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::EtagPoll => "etag_poll",
            Self::TunnelWebhook => "tunnel_webhook",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, GitHubIngestError> {
        match raw {
            "etag_poll" => Ok(Self::EtagPoll),
            "tunnel_webhook" => Ok(Self::TunnelWebhook),
            _ => Err(GitHubIngestError::invalid(
                "unsupported GitHub observer source kind",
            )),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubEventIngestInput {
    pub request_id: String,
    pub delivery_id: String,
    pub project_alias: String,
    pub repository: String,
    pub ref_name: String,
    pub before_oid: String,
    pub after_oid: String,
    pub source: GitHubEventSource,
    pub etag: Option<String>,
}

impl GitHubEventIngestInput {
    pub fn validate(&self) -> Result<Option<String>, GitHubIngestError> {
        if !bounded_token(&self.request_id, 256) {
            return Err(GitHubIngestError::invalid("invalid request_id"));
        }
        if !bounded_token(&self.delivery_id, 128) {
            return Err(GitHubIngestError::invalid("invalid delivery_id"));
        }
        if self.project_alias.is_empty()
            || self.project_alias.len() > 64
            || !self
                .project_alias
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
        {
            return Err(GitHubIngestError::invalid("invalid project_alias"));
        }
        if let Some(etag) = &self.etag {
            if etag.is_empty()
                || etag.len() > 256
                || etag.bytes().any(|b| b.is_ascii_control())
            {
                return Err(GitHubIngestError::invalid("invalid etag"));
            }
        }
        let agent = self
            .ref_name
            .strip_prefix("refs/heads/feature/")
            .map(str::to_owned);
        let probe = BranchPublishedEvent {
            repository: self.repository.clone(),
            ref_name: self.ref_name.clone(),
            before_oid: self.before_oid.clone(),
            after_oid: self.after_oid.clone(),
            source: crate::branch_publish::SOURCE_GITHUB_OBSERVER.into(),
            agent: agent.clone(),
        };
        probe
            .validate()
            .map_err(|e| GitHubIngestError::invalid(e.to_string()))?;
        Ok(agent)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubEventIngestAccepted {
    pub request_id: String,
    pub correlation_id: Uuid,
    pub sub_event_id: Uuid,
    pub repository: String,
    pub ref_name: String,
    pub before_oid: String,
    pub after_oid: String,
    pub stream_name: String,
    pub subject: String,
    pub replayed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitHubIngestError {
    Rejected {
        status: u16,
        code: &'static str,
        reason: String,
    },
    Unavailable(String),
}

impl GitHubIngestError {
    pub fn rejected(status: u16, code: &'static str, reason: impl Into<String>) -> Self {
        Self::Rejected {
            status,
            code,
            reason: reason.into(),
        }
    }

    pub fn invalid(reason: impl Into<String>) -> Self {
        Self::rejected(400, "invalid_request", reason)
    }
}

impl fmt::Display for GitHubIngestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rejected {
                status,
                code,
                reason,
            } => write!(f, "github ingest rejected ({status} {code}): {reason}"),
            Self::Unavailable(reason) => write!(f, "github ingest unavailable: {reason}"),
        }
    }
}

impl std::error::Error for GitHubIngestError {}

fn bounded_token(value: &str, max_len: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_len
        && value
            .bytes()
            .all(|b| !b.is_ascii_whitespace() && !b.is_ascii_control() && b != b',')
}
