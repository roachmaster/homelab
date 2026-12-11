//! External GitHub ref observer, peer HTTP webhook ingress adapter, and
//! `git.github.event.ingest@1` single-front-door ingress.

pub mod api;
pub mod bridge;
pub mod hmac;
pub mod observer;
pub mod service;
pub mod types;
pub mod webhook;

pub use api::{accepted_response, decode, failed, handles};
pub use bridge::{
    dispatch_via_bridge, github_ingress_bridge, route_key, GitHubIngestAdmissionPolicy,
    GitHubIngestBridge, GitHubIngestContext, GitHubIngestKind, GitHubIngestPayload,
};
pub use hmac::{
    compute_hmac_sha256_header, verify_hmac_sha256_bounded, verify_hmac_sha256_header,
    verify_webhook_hmac_sha256_header, MAX_GITHUB_INGEST_BYTES, MAX_GITHUB_WEBHOOK_BYTES,
    SIGNATURE_HEADER,
};
pub use observer::{
    FrontDoorRequest, FrontDoorResponse, GitHubApiRequest, GitHubApiResponse, GitHubObserver,
    GitHubObserverConfig, PollOutcome, WATCHED_REFS,
};
pub use service::{GitHubIngestDispatchPort, GitHubIngestService};
pub use types::{
    GitHubEventIngestAccepted, GitHubEventIngestInput, GitHubEventSource, GitHubIngestError,
    GITHUB_EVENT_INGEST_DESTINATION, GITHUB_EVENT_INGEST_KIND, GITHUB_EVENT_INGEST_PRINCIPAL,
};
pub use webhook::{
    DeliveryReplayRing, GitHubWebhookAdapter, GitHubWebhookConfig, WebhookDisposition,
    WebhookIgnoreReason, DEFAULT_WEBHOOK_REPLAY_CAPACITY, GITHUB_DELIVERY_HEADER,
    GITHUB_EVENT_HEADER,
};

#[cfg(test)]
mod tests;
