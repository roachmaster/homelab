//! Transport-independent `GitHubObserver` supporting LAN-safe ETag polling
//! (`If-None-Match` / `304 Not Modified`) and optional private-tunnel HMAC
//! webhook translation, emitting HMAC-signed `git.github.event.ingest@1` calls
//! strictly through `POST /forge/v1/dispatch`.

use super::hmac::{
    compute_hmac_sha256_header, verify_webhook_hmac_sha256_header, MAX_GITHUB_INGEST_BYTES,
    SIGNATURE_HEADER,
};
use super::types::{
    GitHubEventSource, GitHubIngestError, GITHUB_EVENT_INGEST_DESTINATION, GITHUB_EVENT_INGEST_KIND,
};
use forge_core::io_client::IoClient;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use uuid::Uuid;

pub const CANONICAL_FRONT_DOOR_PATH: &str = "/forge/v1/dispatch";

pub const WATCHED_REFS: [&str; 7] = [
    "refs/heads/main",
    "refs/heads/rc",
    "refs/heads/release",
    "refs/heads/feature/agy",
    "refs/heads/feature/codex",
    "refs/heads/feature/grok",
    "refs/heads/feature/muse",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitHubApiRequest {
    PollRefs {
        repository: String,
        etag: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitHubApiResponse {
    /// HTTP `304 Not Modified`: zero GitHub API quota consumed, zero dispatches emitted.
    NotModified,
    Refs {
        etag: Option<String>,
        refs: BTreeMap<String, String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrontDoorRequest {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrontDoorResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubObserverConfig {
    pub repository: String,
    pub project_alias: String,
    pub bearer_token: String,
    pub hmac_secret: Vec<u8>,
    pub emit_initial_baseline: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PollOutcome {
    pub not_modified: bool,
    pub observed_refs: usize,
    pub emitted: usize,
    pub etag: Option<String>,
}

pub struct GitHubObserver<G, D> {
    config: GitHubObserverConfig,
    github: G,
    dispatch: D,
    etag: Option<String>,
    observed: BTreeMap<String, String>,
    initialized: bool,
}

impl<G, D> GitHubObserver<G, D>
where
    G: IoClient<Request = GitHubApiRequest, Response = GitHubApiResponse, Error = String>,
    D: IoClient<Request = FrontDoorRequest, Response = FrontDoorResponse, Error = String>,
{
    pub fn new(
        config: GitHubObserverConfig,
        github: G,
        dispatch: D,
    ) -> Result<Self, GitHubIngestError> {
        if config.repository.trim().is_empty()
            || config.project_alias.trim().is_empty()
            || config.bearer_token.trim().is_empty()
            || config.hmac_secret.is_empty()
        {
            return Err(GitHubIngestError::invalid(
                "incomplete GitHubObserver configuration",
            ));
        }
        Ok(Self {
            config,
            github,
            dispatch,
            etag: None,
            observed: BTreeMap::new(),
            initialized: false,
        })
    }

    pub fn current_etag(&self) -> Option<&str> {
        self.etag.as_deref()
    }

    pub fn observed_refs(&self) -> &BTreeMap<String, String> {
        &self.observed
    }

    /// Execute one ETag-conditional poll cycle against GitHub's refs API.
    pub fn poll_once(&mut self) -> Result<PollOutcome, GitHubIngestError> {
        let reply = self
            .github
            .execute(GitHubApiRequest::PollRefs {
                repository: self.config.repository.clone(),
                etag: self.etag.clone(),
            })
            .map_err(GitHubIngestError::Unavailable)?;

        let (etag, refs) = match reply {
            GitHubApiResponse::NotModified => {
                return Ok(PollOutcome {
                    not_modified: true,
                    observed_refs: self.observed.len(),
                    emitted: 0,
                    etag: self.etag.clone(),
                });
            }
            GitHubApiResponse::Refs { etag, refs } => (etag, refs),
        };

        let mut emitted = 0usize;
        let should_emit = self.initialized || self.config.emit_initial_baseline;
        for (ref_name, after_oid) in refs {
            if !WATCHED_REFS.contains(&ref_name.as_str()) || !valid_non_zero_oid(&after_oid) {
                continue;
            }
            let previous = self.observed.get(&ref_name).cloned();
            if previous.as_deref() == Some(after_oid.as_str()) {
                continue;
            }
            if should_emit {
                let before_oid = previous.unwrap_or_else(|| "0".repeat(40));
                let delivery_id = format!("etag-{}-{}", sanitize_ref(&ref_name), &after_oid[..12]);
                let request_id =
                    format!("gh-etag-{}-{}", sanitize_ref(&ref_name), &after_oid[..12]);
                self.emit_front_door(
                    &request_id,
                    &delivery_id,
                    &ref_name,
                    &before_oid,
                    &after_oid,
                    GitHubEventSource::EtagPoll,
                    etag.as_deref(),
                )?;
                emitted += 1;
            }
            self.observed.insert(ref_name, after_oid);
        }
        self.etag = etag.clone();
        self.initialized = true;

        Ok(PollOutcome {
            not_modified: false,
            observed_refs: self.observed.len(),
            emitted,
            etag,
        })
    }

    /// Optional private-tunnel webhook translator: verifies GitHub's HMAC-SHA256
    /// (`X-Hub-Signature-256`) over up to 256 KiB, `X-GitHub-Delivery` UUID,
    /// branch-deletion no-ops, and watched ref before forwarding through
    /// `POST /forge/v1/dispatch`.
    pub fn translate_and_emit_webhook(
        &mut self,
        webhook_secret: &[u8],
        raw_body: &[u8],
        signature_header: Option<&str>,
        delivery_id: Option<&str>,
        event_type: Option<&str>,
    ) -> Result<bool, GitHubIngestError> {
        verify_webhook_hmac_sha256_header(webhook_secret, raw_body, signature_header)?;
        let delivery = delivery_id
            .filter(|id| Uuid::parse_str(id).is_ok())
            .ok_or_else(|| {
                GitHubIngestError::invalid("X-GitHub-Delivery must be a canonical UUID")
            })?;
        if event_type != Some("push") {
            return Ok(false);
        }
        let payload = forge_ci_common::strict_json::strict_parse(raw_body)
            .map_err(|_| GitHubIngestError::invalid("malformed JSON webhook payload"))?;

        let repo = payload
            .pointer("/repository/full_name")
            .and_then(Value::as_str)
            .ok_or_else(|| GitHubIngestError::invalid("missing repository.full_name"))?;
        if repo != self.config.repository {
            return Err(GitHubIngestError::rejected(
                403,
                "repository_not_allowed",
                "webhook repository does not match configured observer repository",
            ));
        }
        let ref_name = payload
            .get("ref")
            .and_then(Value::as_str)
            .ok_or_else(|| GitHubIngestError::invalid("missing push ref"))?;
        if !WATCHED_REFS.contains(&ref_name) {
            return Ok(false);
        }
        let deleted = match payload.get("deleted") {
            None => false,
            Some(Value::Bool(flag)) => *flag,
            Some(_) => return Err(GitHubIngestError::invalid("deleted must be boolean")),
        };
        let before_oid = payload
            .get("before")
            .and_then(Value::as_str)
            .filter(|s| valid_oid(s))
            .ok_or_else(|| GitHubIngestError::invalid("invalid before OID"))?;
        let after_oid = payload
            .get("after")
            .and_then(Value::as_str)
            .filter(|s| valid_oid(s))
            .ok_or_else(|| GitHubIngestError::invalid("invalid after OID"))?;
        let after_is_zero = !valid_non_zero_oid(after_oid);
        if deleted && !after_is_zero {
            return Err(GitHubIngestError::invalid(
                "deleted push event carried a non-zero after OID",
            ));
        }
        if deleted || after_is_zero {
            return Ok(false);
        }

        let request_id = format!("gh-wh-{delivery}");
        self.emit_front_door(
            &request_id,
            delivery,
            ref_name,
            before_oid,
            after_oid,
            GitHubEventSource::TunnelWebhook,
            None,
        )?;
        self.observed
            .insert(ref_name.to_owned(), after_oid.to_owned());
        Ok(true)
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_front_door(
        &self,
        request_id: &str,
        delivery_id: &str,
        ref_name: &str,
        before_oid: &str,
        after_oid: &str,
        source: GitHubEventSource,
        etag: Option<&str>,
    ) -> Result<(), GitHubIngestError> {
        let body_value = json!({
            "kind": GITHUB_EVENT_INGEST_KIND,
            "request_id": request_id,
            "delivery_id": delivery_id,
            "project_alias": self.config.project_alias,
            "repository": self.config.repository,
            "ref_name": ref_name,
            "before_oid": before_oid,
            "after_oid": after_oid,
            "source": source.as_str(),
            "etag": etag,
        });
        let body = serde_json::to_vec(&body_value)
            .map_err(|_| GitHubIngestError::invalid("cannot serialize dispatch body"))?;
        if body.len() > MAX_GITHUB_INGEST_BYTES {
            return Err(GitHubIngestError::rejected(
                413,
                "payload_too_large",
                "encoded ingest body exceeds 16 KiB limit",
            ));
        }
        let signature = compute_hmac_sha256_header(&self.config.hmac_secret, &body)?;
        let request = FrontDoorRequest {
            method: "POST".into(),
            path: CANONICAL_FRONT_DOOR_PATH.into(),
            headers: vec![
                (
                    "Authorization".into(),
                    format!("Bearer {}", self.config.bearer_token),
                ),
                ("Content-Type".into(), "application/json".into()),
                ("Forge-Envelope-Version".into(), "1".into()),
                ("Forge-Contract-Version".into(), "1".into()),
                (
                    "Forge-Destination".into(),
                    GITHUB_EVENT_INGEST_DESTINATION.into(),
                ),
                ("Forge-Request-Id".into(), request_id.into()),
                (SIGNATURE_HEADER.into(), signature),
            ],
            body,
        };
        let response = self
            .dispatch
            .execute(request)
            .map_err(GitHubIngestError::Unavailable)?;
        if response.status != 202 {
            return Err(GitHubIngestError::rejected(
                response.status,
                "dispatch_rejected",
                format!("front door returned HTTP {}", response.status),
            ));
        }
        Ok(())
    }
}

pub(super) fn valid_oid(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(super) fn valid_non_zero_oid(value: &str) -> bool {
    valid_oid(value) && !value.bytes().all(|b| b == b'0')
}

fn sanitize_ref(ref_name: &str) -> String {
    ref_name.trim_start_matches("refs/heads/").replace('/', "-")
}
