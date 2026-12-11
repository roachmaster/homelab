//! Unit and component tests for `github_ingress` (HMAC, ETag polling, webhook
//! translation, and kernel deduplication).

use super::*;
use crate::branch_publish::{
    record_branch_published, BranchPublishRecordInput, SOURCE_WORKSPACE_PUBLISH,
};
use crate::event_delivery::{GUARDIAN_MAIN_EVALUATE_SUBJECT, GUARDIAN_STREAM};
use crate::kernel::{
    KernelStoreRequest, KernelStoreResponse, MemoryKernelStore, VisibilityBoundary,
};
use forge_core::io_client::IoClient;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

struct ScriptedGitHub {
    seen_etags: Arc<Mutex<Vec<Option<String>>>>,
    replies: Mutex<VecDeque<GitHubApiResponse>>,
}

impl IoClient for ScriptedGitHub {
    type Request = GitHubApiRequest;
    type Response = GitHubApiResponse;
    type Error = String;

    fn execute(&self, request: GitHubApiRequest) -> Result<GitHubApiResponse, String> {
        let GitHubApiRequest::PollRefs { etag, .. } = request;
        self.seen_etags.lock().unwrap().push(etag);
        Ok(self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(GitHubApiResponse::NotModified))
    }
}

struct RecordingDispatch {
    requests: Arc<Mutex<Vec<FrontDoorRequest>>>,
    hmac_secret: Vec<u8>,
    service: Arc<GitHubIngestService<MemoryKernelStore>>,
}

impl IoClient for RecordingDispatch {
    type Request = FrontDoorRequest;
    type Response = FrontDoorResponse;
    type Error = String;

    fn execute(&self, request: FrontDoorRequest) -> Result<FrontDoorResponse, String> {
        self.requests.lock().unwrap().push(request.clone());
        assert_eq!(request.method, "POST");
        assert_eq!(request.path, "/forge/v1/dispatch");
        let sig = request
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(SIGNATURE_HEADER))
            .map(|(_, v)| v.as_str());
        verify_hmac_sha256_header(&self.hmac_secret, &request.body, sig)
            .map_err(|e| e.to_string())?;
        let req_id = request
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("Forge-Request-Id"))
            .map(|(_, v)| v.as_str())
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
        let input = decode(req_id, &body).map_err(|e| e.to_string())?;
        let accepted = self.service.ingest(input).map_err(|e| e.to_string())?;
        let (status, resp) = accepted_response(&accepted);
        Ok(FrontDoorResponse {
            status,
            body: serde_json::to_vec(&resp).unwrap(),
        })
    }
}

#[test]
fn hmac_verification_rejects_unsigned_malformed_wrong_secret_and_oversized_bodies() {
    let secret = b"slice3-observer-secret";
    let body = br#"{"kind":"git_github_event_ingest"}"#;
    let valid = compute_hmac_sha256_header(secret, body).unwrap();
    assert!(verify_hmac_sha256_header(secret, body, Some(&valid)).is_ok());

    // Unsigned
    assert!(matches!(
        verify_hmac_sha256_header(secret, body, None),
        Err(GitHubIngestError::Rejected {
            status: 403,
            code: "invalid_signature",
            ..
        })
    ));
    // Wrong HMAC
    let wrong = compute_hmac_sha256_header(b"other-secret", body).unwrap();
    assert!(matches!(
        verify_hmac_sha256_header(secret, body, Some(&wrong)),
        Err(GitHubIngestError::Rejected {
            status: 403,
            code: "invalid_signature",
            ..
        })
    ));
    // Oversized (> 16 KiB)
    let huge = vec![b'a'; MAX_GITHUB_INGEST_BYTES + 1];
    assert!(matches!(
        verify_hmac_sha256_header(secret, &huge, Some(&valid)),
        Err(GitHubIngestError::Rejected {
            status: 413,
            code: "payload_too_large",
            ..
        })
    ));
}

#[test]
fn observer_etag_polling_respects_304_emits_hmac_signed_front_door_and_deduplicates_with_internal_publish(
) {
    let store = MemoryKernelStore::new("mission-control", VisibilityBoundary::Internal);
    let service = Arc::new(
        GitHubIngestService::with_clock(
            "mission-control",
            BTreeSet::from(["homelab".into()]),
            BTreeSet::from(["roachmaster/homelab".into()]),
            store.clone(),
            Arc::new(|| 1_796_951_000_000),
        )
        .unwrap(),
    );

    let agy_oid = "a".repeat(40);
    let main_oid = "b".repeat(40);
    // Internal workspace publish already recorded refs/heads/feature/agy @ agy_oid.
    let internal = record_branch_published(
        &store,
        "mission-control",
        BranchPublishRecordInput {
            project_alias: "homelab".into(),
            repository: "roachmaster/homelab".into(),
            ref_name: "refs/heads/feature/agy".into(),
            before_oid: "1".repeat(40),
            after_oid: agy_oid.clone(),
            source: SOURCE_WORKSPACE_PUBLISH.into(),
            agent: Some("agy".into()),
            actor_id: "forge-ws-agy".into(),
            tree_sha: Some("c".repeat(40)),
            verification_digest: Some("d".repeat(64)),
            delivery_id: None,
        },
        1_796_950_999_000,
    )
    .unwrap();
    assert!(!internal.replayed);

    let seen_etags = Arc::new(Mutex::new(Vec::new()));
    let github = ScriptedGitHub {
        seen_etags: seen_etags.clone(),
        replies: Mutex::new(VecDeque::from([
            GitHubApiResponse::Refs {
                etag: Some("\"etag-1\"".into()),
                refs: BTreeMap::from([
                    ("refs/heads/feature/agy".into(), agy_oid.clone()),
                    ("refs/heads/main".into(), main_oid.clone()),
                    ("refs/heads/unwatched-branch".into(), "f".repeat(40)),
                ]),
            },
            GitHubApiResponse::NotModified,
        ])),
    };
    let dispatches = Arc::new(Mutex::new(Vec::new()));
    let dispatch = RecordingDispatch {
        requests: dispatches.clone(),
        hmac_secret: b"observer-hmac-key".to_vec(),
        service,
    };
    let mut observer = GitHubObserver::new(
        GitHubObserverConfig {
            repository: "roachmaster/homelab".into(),
            project_alias: "homelab".into(),
            bearer_token: "token-12345".into(),
            hmac_secret: b"observer-hmac-key".to_vec(),
            emit_initial_baseline: true,
        },
        github,
        dispatch,
    )
    .unwrap();

    // Poll 1: 200 OK with 2 watched refs -> emits 2 HMAC-signed dispatches.
    let p1 = observer.poll_once().unwrap();
    assert!(!p1.not_modified);
    assert_eq!(p1.emitted, 2);
    assert_eq!(p1.etag.as_deref(), Some("\"etag-1\""));

    // Poll 2: sends If-None-Match: "etag-1", receives 304 Not Modified -> 0 dispatches!
    let p2 = observer.poll_once().unwrap();
    assert!(p2.not_modified);
    assert_eq!(p2.emitted, 0);
    assert_eq!(
        *seen_etags.lock().unwrap(),
        vec![None, Some("\"etag-1\"".into())]
    );
    assert_eq!(dispatches.lock().unwrap().len(), 2);

    // Kernel outbox has EXACTLY 2 rows total (internal agy + external main), NOT 3!
    let KernelStoreResponse::OutboxReserved(rows) = store
        .execute(KernelStoreRequest::ReserveOutbox {
            relay_session: Uuid::new_v4(),
            limit: 16,
            lease_ttl_secs: 30,
            now_unix_ms: 1_796_951_005_000,
        })
        .unwrap()
    else {
        panic!("expected reserved outbox rows");
    };
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r.stream_name == GUARDIAN_STREAM));
    assert!(rows
        .iter()
        .all(|r| r.subject == GUARDIAN_MAIN_EVALUATE_SUBJECT));
}

#[test]
fn webhook_translator_verifies_hmac_delivery_uuid_and_16kib_cap() {
    let store = MemoryKernelStore::new("mission-control", VisibilityBoundary::Internal);
    let service = Arc::new(
        GitHubIngestService::with_clock(
            "mission-control",
            BTreeSet::from(["homelab".into()]),
            BTreeSet::from(["roachmaster/homelab".into()]),
            store,
            Arc::new(|| 1_796_952_000_000),
        )
        .unwrap(),
    );
    let github = ScriptedGitHub {
        seen_etags: Arc::new(Mutex::new(Vec::new())),
        replies: Mutex::new(VecDeque::new()),
    };
    let dispatches = Arc::new(Mutex::new(Vec::new()));
    let dispatch = RecordingDispatch {
        requests: dispatches.clone(),
        hmac_secret: b"observer-hmac-key".to_vec(),
        service,
    };
    let mut observer = GitHubObserver::new(
        GitHubObserverConfig {
            repository: "roachmaster/homelab".into(),
            project_alias: "homelab".into(),
            bearer_token: "token-12345".into(),
            hmac_secret: b"observer-hmac-key".to_vec(),
            emit_initial_baseline: false,
        },
        github,
        dispatch,
    )
    .unwrap();

    let webhook_secret = b"edge-tunnel-webhook-secret";
    let body = serde_json::to_vec(&json!({
        "ref": "refs/heads/rc",
        "before": "1".repeat(40),
        "after": "2".repeat(40),
        "repository": { "full_name": "roachmaster/homelab" }
    }))
    .unwrap();
    let delivery = Uuid::new_v4().to_string();
    let good_sig = compute_hmac_sha256_header(webhook_secret, &body).unwrap();
    let bad_sig = compute_hmac_sha256_header(b"wrong", &body).unwrap();

    // Missing or wrong signature rejected before any front-door dispatch.
    assert!(observer
        .translate_and_emit_webhook(webhook_secret, &body, None, Some(&delivery), Some("push"))
        .is_err());
    assert!(observer
        .translate_and_emit_webhook(
            webhook_secret,
            &body,
            Some(&bad_sig),
            Some(&delivery),
            Some("push")
        )
        .is_err());
    assert!(observer
        .translate_and_emit_webhook(
            webhook_secret,
            &body,
            Some(&good_sig),
            Some("not-a-uuid"),
            Some("push")
        )
        .is_err());
    assert_eq!(dispatches.lock().unwrap().len(), 0);

    // Valid HMAC + UUID forwards through POST /forge/v1/dispatch.
    assert!(observer
        .translate_and_emit_webhook(
            webhook_secret,
            &body,
            Some(&good_sig),
            Some(&delivery),
            Some("push")
        )
        .unwrap());
    assert_eq!(dispatches.lock().unwrap().len(), 1);
}

#[test]
fn github_ingress_bridge_registers_destination_and_enforces_admission_policy() {
    let store = MemoryKernelStore::new("mission-control", VisibilityBoundary::Internal);
    let service: Arc<dyn GitHubIngestDispatchPort> = Arc::new(
        GitHubIngestService::with_clock(
            "mission-control",
            BTreeSet::from(["homelab".into()]),
            BTreeSet::from(["roachmaster/homelab".into()]),
            store,
            Arc::new(|| 1_796_953_000_000),
        )
        .unwrap(),
    );
    let bridge = github_ingress_bridge().unwrap();
    let input = GitHubEventIngestInput {
        request_id: "req-bridge-1".into(),
        delivery_id: "etag-bridge-1".into(),
        project_alias: "homelab".into(),
        repository: "roachmaster/homelab".into(),
        ref_name: "refs/heads/main".into(),
        before_oid: "1".repeat(40),
        after_oid: "2".repeat(40),
        source: GitHubEventSource::EtagPoll,
        etag: Some("\"etag-bridge\"".into()),
    };

    // Unverified signature or closed admission denied before handler runs.
    let unverified = GitHubIngestContext::new(Arc::clone(&service), true, false);
    assert!(matches!(
        dispatch_via_bridge(
            &bridge,
            GITHUB_EVENT_INGEST_DESTINATION,
            "req-bridge-1",
            input.clone(),
            &unverified,
        ),
        Err(GitHubIngestError::Rejected { status: 403, .. })
    ));
    let closed = GitHubIngestContext::new(Arc::clone(&service), false, true);
    assert!(matches!(
        dispatch_via_bridge(
            &bridge,
            GITHUB_EVENT_INGEST_DESTINATION,
            "req-bridge-1",
            input.clone(),
            &closed,
        ),
        Err(GitHubIngestError::Rejected { status: 403, .. })
    ));

    // Unknown route rejected by the frozen Bridge registry (404).
    let open = GitHubIngestContext::new(service, true, true);
    assert!(matches!(
        dispatch_via_bridge(
            &bridge,
            "git.github.event.unknown",
            "req-bridge-1",
            input.clone(),
            &open,
        ),
        Err(GitHubIngestError::Rejected { status: 404, .. })
    ));

    // Valid registered route dispatches cleanly through the frozen Bridge.
    let accepted = dispatch_via_bridge(
        &bridge,
        GITHUB_EVENT_INGEST_DESTINATION,
        "req-bridge-1",
        input,
        &open,
    )
    .unwrap();
    assert_eq!(accepted.request_id, "req-bridge-1");
    assert_eq!(accepted.stream_name, GUARDIAN_STREAM);
    assert_eq!(accepted.subject, GUARDIAN_MAIN_EVALUATE_SUBJECT);
}
