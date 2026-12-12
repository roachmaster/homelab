//! Stateless concurrent GitHub webhook ingress adapter with bounded edge
//! `X-GitHub-Delivery` UUID replay rejection.
//!
//! Verifies GitHub's outer `X-Hub-Signature-256` HMAC-SHA256 over up to 256 KiB
//! of raw bytes before parsing JSON, short-circuits settled delivery UUIDs via
//! [`DeliveryReplayRing`], returns authenticated `204`-equivalent
//! [`WebhookDisposition::Ignored`]
//! outcomes for `ping`, unwatched refs, and branch deletions (`deleted: true` /
//! `after == 0{40}`), and forwards qualifying watched `push` events strictly
//! through `POST /forge/v1/dispatch` (`Forge-Destination: git.github.event.ingest`).

use super::hmac::{
    compute_hmac_sha256_header, verify_webhook_hmac_sha256_header, MAX_GITHUB_INGEST_BYTES,
    SIGNATURE_HEADER,
};
use super::observer::{
    valid_non_zero_oid, valid_oid, FrontDoorRequest, FrontDoorResponse, CANONICAL_FRONT_DOOR_PATH,
    WATCHED_REFS,
};
use super::types::{
    GitHubEventSource, GitHubIngestError, GITHUB_EVENT_INGEST_DESTINATION, GITHUB_EVENT_INGEST_KIND,
};
use forge_ci_common::strict_json::strict_parse;
use forge_core::io_client::IoClient;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

pub const GITHUB_DELIVERY_HEADER: &str = "X-GitHub-Delivery";
pub const GITHUB_EVENT_HEADER: &str = "X-GitHub-Event";
pub const DEFAULT_WEBHOOK_REPLAY_CAPACITY: usize = 4096;
const MIN_REPLAY_CAPACITY: usize = 16;
const MAX_REPLAY_CAPACITY: usize = 65_536;

/// Reason an authenticated GitHub webhook returned `204 No Content` with zero
/// front-door `/forge/v1/dispatch` emissions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebhookIgnoreReason {
    DuplicateDelivery,
    Ping,
    UnsupportedEvent,
    UnwatchedRef,
    BranchDeleted,
}

impl WebhookIgnoreReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DuplicateDelivery => "duplicate_delivery",
            Self::Ping => "ping",
            Self::UnsupportedEvent => "unsupported_event",
            Self::UnwatchedRef => "unwatched_ref",
            Self::BranchDeleted => "branch_deleted",
        }
    }
}

/// Edge outcome produced by [`GitHubWebhookAdapter::handle_webhook`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WebhookDisposition {
    /// Authenticated no-op (`HTTP 204 No Content`).
    Ignored {
        delivery_id: String,
        reason: WebhookIgnoreReason,
    },
    /// Admitted by `POST /forge/v1/dispatch` (`HTTP 202 Accepted` fire-and-forget).
    Forwarded {
        request_id: String,
        delivery_id: String,
        project_alias: String,
        repository: String,
        ref_name: String,
        before_oid: String,
        after_oid: String,
    },
}

#[derive(Default)]
struct ReplayState {
    in_flight: BTreeSet<Uuid>,
    settled_set: BTreeSet<Uuid>,
    settled_order: VecDeque<Uuid>,
}

/// Thread-safe bounded FIFO replay ring for `X-GitHub-Delivery` UUIDs.
///
/// Deliveries enter `settled_set` only after downstream acceptance (or an
/// authenticated `204` no-op), so transient `503` runner failures unroll their
/// in-flight reservation and remain retryable by GitHub.
#[derive(Clone)]
pub struct DeliveryReplayRing {
    capacity: usize,
    state: Arc<Mutex<ReplayState>>,
}

enum ClaimStatus {
    AlreadySettled,
    Claimed,
}

struct DeliveryClaimGuard {
    ring: DeliveryReplayRing,
    delivery: Uuid,
    settled: bool,
}

impl DeliveryClaimGuard {
    fn commit(mut self) {
        self.ring.mark_settled(self.delivery);
        self.settled = true;
    }
}

impl Drop for DeliveryClaimGuard {
    fn drop(&mut self) {
        if !self.settled {
            self.ring.release_unsettled(self.delivery);
        }
    }
}

impl DeliveryReplayRing {
    pub fn new(capacity: usize) -> Result<Self, GitHubIngestError> {
        if !(MIN_REPLAY_CAPACITY..=MAX_REPLAY_CAPACITY).contains(&capacity) {
            return Err(GitHubIngestError::invalid(format!(
                "replay ring capacity must be {MIN_REPLAY_CAPACITY}..={MAX_REPLAY_CAPACITY}"
            )));
        }
        Ok(Self {
            capacity,
            state: Arc::new(Mutex::new(ReplayState::default())),
        })
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn settled_len(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .settled_set
            .len()
    }

    fn claim(&self, delivery: Uuid) -> Result<ClaimStatus, GitHubIngestError> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if guard.settled_set.contains(&delivery) {
            return Ok(ClaimStatus::AlreadySettled);
        }
        if !guard.in_flight.insert(delivery) {
            return Err(GitHubIngestError::rejected(
                409,
                "delivery_in_flight",
                "identical X-GitHub-Delivery UUID is already in flight",
            ));
        }
        Ok(ClaimStatus::Claimed)
    }

    fn mark_settled(&self, delivery: Uuid) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.in_flight.remove(&delivery);
        if guard.settled_set.insert(delivery) {
            guard.settled_order.push_back(delivery);
            while guard.settled_order.len() > self.capacity {
                if let Some(evicted) = guard.settled_order.pop_front() {
                    guard.settled_set.remove(&evicted);
                }
            }
        }
    }

    fn release_unsettled(&self, delivery: Uuid) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.in_flight.remove(&delivery);
    }
}

/// Edge-isolated configuration for [`GitHubWebhookAdapter`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubWebhookConfig {
    /// Enrolled `owner/repo` -> `project_alias` routing table.
    pub allowed_repositories: BTreeMap<String, String>,
    /// Secret shared strictly between GitHub.com and the edge adapter for outer
    /// `X-Hub-Signature-256` verification.
    pub webhook_hmac_secret: Vec<u8>,
    /// Scoped `github-ingress.token` authenticating inward `POST /forge/v1/dispatch`.
    pub dispatch_bearer_token: String,
    /// Scoped `github-ingress.hmac` signing projected `git.github.event.ingest@1` payloads.
    pub dispatch_hmac_secret: Vec<u8>,
    /// Capacity of the in-memory `X-GitHub-Delivery` UUID replay ring.
    pub replay_capacity: usize,
}

impl GitHubWebhookConfig {
    pub fn single_repository(
        repository: impl Into<String>,
        project_alias: impl Into<String>,
        webhook_hmac_secret: Vec<u8>,
        dispatch_bearer_token: impl Into<String>,
        dispatch_hmac_secret: Vec<u8>,
    ) -> Self {
        Self {
            allowed_repositories: BTreeMap::from([(repository.into(), project_alias.into())]),
            webhook_hmac_secret,
            dispatch_bearer_token: dispatch_bearer_token.into(),
            dispatch_hmac_secret,
            replay_capacity: DEFAULT_WEBHOOK_REPLAY_CAPACITY,
        }
    }

    pub fn validate(&self) -> Result<(), GitHubIngestError> {
        if self.allowed_repositories.is_empty() {
            return Err(GitHubIngestError::invalid(
                "allowed_repositories must be non-empty",
            ));
        }
        for (repo, alias) in &self.allowed_repositories {
            if !valid_repo_name(repo) || !valid_project_alias(alias) {
                return Err(GitHubIngestError::invalid(
                    "invalid repository or project_alias in GitHubWebhookConfig",
                ));
            }
        }
        if self.webhook_hmac_secret.len() < 16 || self.webhook_hmac_secret.len() > 256 {
            return Err(GitHubIngestError::invalid(
                "webhook_hmac_secret must be 16..=256 bytes",
            ));
        }
        if self.dispatch_hmac_secret.len() < 16 || self.dispatch_hmac_secret.len() > 256 {
            return Err(GitHubIngestError::invalid(
                "dispatch_hmac_secret must be 16..=256 bytes",
            ));
        }
        let tok = self.dispatch_bearer_token.trim();
        if tok.is_empty()
            || tok.len() > 256
            || tok
                .bytes()
                .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
        {
            return Err(GitHubIngestError::invalid("invalid dispatch_bearer_token"));
        }
        if !(MIN_REPLAY_CAPACITY..=MAX_REPLAY_CAPACITY).contains(&self.replay_capacity) {
            return Err(GitHubIngestError::invalid(
                "replay_capacity out of supported bounds",
            ));
        }
        Ok(())
    }
}

/// Stateless concurrent GitHub webhook translator and `/forge/v1/dispatch` forwarder.
pub struct GitHubWebhookAdapter<D> {
    config: GitHubWebhookConfig,
    replay_ring: DeliveryReplayRing,
    dispatch: D,
}

impl<D> GitHubWebhookAdapter<D>
where
    D: IoClient<Request = FrontDoorRequest, Response = FrontDoorResponse, Error = String>,
{
    pub fn new(config: GitHubWebhookConfig, dispatch: D) -> Result<Self, GitHubIngestError> {
        config.validate()?;
        let replay_ring = DeliveryReplayRing::new(config.replay_capacity)?;
        Ok(Self {
            config,
            replay_ring,
            dispatch,
        })
    }

    pub fn replay_ring(&self) -> &DeliveryReplayRing {
        &self.replay_ring
    }

    /// Authenticate, deduplicate, project, and forward one raw GitHub webhook delivery.
    pub fn handle_webhook(
        &self,
        raw_body: &[u8],
        signature_header: Option<&str>,
        delivery_header: Option<&str>,
        event_header: Option<&str>,
    ) -> Result<WebhookDisposition, GitHubIngestError> {
        verify_webhook_hmac_sha256_header(
            &self.config.webhook_hmac_secret,
            raw_body,
            signature_header,
        )?;
        let delivery_uuid = delivery_header
            .map(str::trim)
            .and_then(|raw| Uuid::parse_str(raw).ok())
            .ok_or_else(|| {
                GitHubIngestError::invalid("X-GitHub-Delivery must be a canonical UUID")
            })?;
        let delivery_id = delivery_uuid.to_string();
        let event_type = event_header
            .map(str::trim)
            .filter(|val| !val.is_empty() && val.len() <= 64)
            .ok_or_else(|| GitHubIngestError::invalid("missing or invalid X-GitHub-Event"))?;

        if matches!(
            self.replay_ring.claim(delivery_uuid)?,
            ClaimStatus::AlreadySettled
        ) {
            return Ok(WebhookDisposition::Ignored {
                delivery_id,
                reason: WebhookIgnoreReason::DuplicateDelivery,
            });
        }
        let claim_guard = DeliveryClaimGuard {
            ring: self.replay_ring.clone(),
            delivery: delivery_uuid,
            settled: false,
        };

        let payload = strict_parse(raw_body)
            .map_err(|_| GitHubIngestError::invalid("malformed strict-JSON webhook payload"))?;

        if let Some(repo_val) = payload.pointer("/repository/full_name") {
            let repo = repo_val
                .as_str()
                .ok_or_else(|| GitHubIngestError::invalid("repository.full_name must be string"))?;
            if !self.config.allowed_repositories.contains_key(repo) {
                return Err(GitHubIngestError::rejected(
                    403,
                    "repository_not_allowed",
                    format!("webhook repository `{repo}` is not enrolled"),
                ));
            }
        }

        if event_type == "ping" {
            claim_guard.commit();
            return Ok(WebhookDisposition::Ignored {
                delivery_id,
                reason: WebhookIgnoreReason::Ping,
            });
        }
        if event_type != "push" {
            claim_guard.commit();
            return Ok(WebhookDisposition::Ignored {
                delivery_id,
                reason: WebhookIgnoreReason::UnsupportedEvent,
            });
        }

        let repo = payload
            .pointer("/repository/full_name")
            .and_then(Value::as_str)
            .ok_or_else(|| GitHubIngestError::invalid("missing repository.full_name"))?;
        let Some(project_alias) = self.config.allowed_repositories.get(repo) else {
            return Err(GitHubIngestError::rejected(
                403,
                "repository_not_allowed",
                format!("webhook repository `{repo}` is not enrolled"),
            ));
        };

        let ref_name = payload
            .get("ref")
            .and_then(Value::as_str)
            .ok_or_else(|| GitHubIngestError::invalid("missing push ref"))?;
        if !WATCHED_REFS.contains(&ref_name) {
            claim_guard.commit();
            return Ok(WebhookDisposition::Ignored {
                delivery_id,
                reason: WebhookIgnoreReason::UnwatchedRef,
            });
        }

        let deleted = match payload.get("deleted") {
            None => false,
            Some(Value::Bool(flag)) => *flag,
            Some(_) => {
                return Err(GitHubIngestError::invalid(
                    "push deleted field must be a boolean",
                ))
            }
        };
        let before_oid = payload
            .get("before")
            .and_then(Value::as_str)
            .filter(|s| valid_oid(s))
            .ok_or_else(|| GitHubIngestError::invalid("invalid 40-hex before OID"))?;
        let after_oid = payload
            .get("after")
            .and_then(Value::as_str)
            .filter(|s| valid_oid(s))
            .ok_or_else(|| GitHubIngestError::invalid("invalid 40-hex after OID"))?;
        let after_is_zero = !valid_non_zero_oid(after_oid);
        if deleted && !after_is_zero {
            return Err(GitHubIngestError::invalid(
                "deleted push event carried a non-zero after OID",
            ));
        }
        if deleted || after_is_zero {
            claim_guard.commit();
            return Ok(WebhookDisposition::Ignored {
                delivery_id,
                reason: WebhookIgnoreReason::BranchDeleted,
            });
        }

        let request_id = format!("gh-wh-{delivery_id}");
        self.emit_front_door(
            &request_id,
            &delivery_id,
            project_alias,
            repo,
            ref_name,
            before_oid,
            after_oid,
        )?;
        claim_guard.commit();
        Ok(WebhookDisposition::Forwarded {
            request_id,
            delivery_id,
            project_alias: project_alias.clone(),
            repository: repo.to_owned(),
            ref_name: ref_name.to_owned(),
            before_oid: before_oid.to_owned(),
            after_oid: after_oid.to_owned(),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_front_door(
        &self,
        request_id: &str,
        delivery_id: &str,
        project_alias: &str,
        repository: &str,
        ref_name: &str,
        before_oid: &str,
        after_oid: &str,
    ) -> Result<(), GitHubIngestError> {
        let body_value = json!({
            "kind": GITHUB_EVENT_INGEST_KIND,
            "request_id": request_id,
            "delivery_id": delivery_id,
            "project_alias": project_alias,
            "repository": repository,
            "ref_name": ref_name,
            "before_oid": before_oid,
            "after_oid": after_oid,
            "source": GitHubEventSource::TunnelWebhook.as_str(),
            "etag": Value::Null,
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
        let signature = compute_hmac_sha256_header(&self.config.dispatch_hmac_secret, &body)?;
        let request = FrontDoorRequest {
            method: "POST".into(),
            path: CANONICAL_FRONT_DOOR_PATH.into(),
            headers: vec![
                (
                    "Authorization".into(),
                    format!("Bearer {}", self.config.dispatch_bearer_token.trim()),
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

fn valid_project_alias(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

fn valid_repo_name(value: &str) -> bool {
    value.len() <= 128
        && value.split_once('/').is_some_and(|(owner, name)| {
            !name.contains('/') && valid_project_alias(owner) && valid_project_alias(name)
        })
}
