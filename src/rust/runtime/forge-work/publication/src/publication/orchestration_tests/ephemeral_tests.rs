use super::{ClaimStore, ReviewedOnly, WorkerFixture, HEAD, OTHER, PR, PREVIOUS};
use crate::publication::publication_clients::PublicationError;
use serde_json::json;
use std::sync::atomic::Ordering;

#[test]
fn worker_creates_a_verified_draft_then_finishes_the_claim() {
    let mut fixture = WorkerFixture::new();
    fixture.reviewed_source();
    fixture.remote(None);
    fixture.find(None);
    fixture.push();
    fixture.remote(Some(HEAD));
    fixture.post(Ok(serde_json::to_vec(&fixture.pull_request(HEAD)).unwrap()));
    fixture.run();

    assert_eq!(
        &*fixture.quiesced.lock().unwrap(),
        std::slice::from_ref(&fixture.job)
    );
    fixture.assert_receipt(0, "publishing", None);
    fixture.assert_receipt(1, "published", Some(PR));
    assert_eq!(fixture.store.receipts.lock().unwrap().len(), 2);
    assert!(!fixture.worker.run_once().unwrap());
    fixture.worker.stop.store(true, Ordering::SeqCst);
    assert!(!fixture.worker.run_once().unwrap());
    assert_eq!(fixture.store.claims.lock().unwrap().len(), 2);
}

#[test]
fn worker_reconciles_an_uncertain_pr_ack_only_against_the_same_remote_head() {
    for (remote_after_ack, expected, url) in
        [(HEAD, "published", Some(PR)), (OTHER, "failed", None)]
    {
        let mut fixture = WorkerFixture::new();
        fixture.reviewed_source();
        fixture.remote(None);
        fixture.find(None);
        fixture.push();
        fixture.remote(Some(HEAD));
        fixture.post(Err(PublicationError::new("pull_request_ack_uncertain")));
        fixture.find(Some(HEAD));
        fixture.remote(Some(remote_after_ack));
        fixture.run();

        fixture.assert_receipt(0, "publishing", None);
        fixture.assert_receipt(1, expected, url);
        let receipts = fixture.store.receipts.lock().unwrap();
        assert_eq!(receipts.len(), 2);
        let summary = if url.is_some() {
            "uncertain acknowledgement"
        } else {
            "pull_request_ack_uncertain"
        };
        assert!(receipts[1].summary.contains(summary));
    }
}

#[test]
fn worker_fast_forwards_the_previous_candidate_and_keeps_the_existing_pr() {
    let mut fixture = WorkerFixture::new();
    fixture.job["expected_remote_head"] = json!(PREVIOUS);
    fixture.reviewed_source();
    fixture.remote(Some(PREVIOUS));
    fixture.find(Some(PREVIOUS));
    fixture.commands.git(
        Some(&fixture.repository),
        &["merge-base", "--is-ancestor", PREVIOUS, HEAD],
        "",
    );
    fixture.push();
    fixture.remote(Some(HEAD));
    fixture.find(Some(HEAD));
    fixture.run();

    fixture.assert_receipt(1, "published", Some(PR));
    assert_eq!(fixture.store.receipts.lock().unwrap().len(), 2);
}

#[test]
fn worker_stops_when_source_authorization_or_verification_scope_changes() {
    for (changed_candidate, reason) in [
        (true, "review_authorization_changed"),
        (false, "verification_scope_active"),
    ] {
        let checks = ReviewedOnly {
            denied: !changed_candidate,
            ..ReviewedOnly::default()
        };
        let mut fixture = WorkerFixture::configured(ClaimStore::default(), checks);
        if changed_candidate {
            fixture.job["candidate_commit"] = json!(OTHER);
        }
        fixture.run();

        let receipts = fixture.store.receipts.lock().unwrap();
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0].status, "failed");
        assert!(receipts[0].summary.contains(reason));
        assert_eq!(receipts[0].branch, None);
        assert_eq!(receipts[0].head, None);
        assert_eq!(receipts[0].url, None);
    }
}

#[test]
fn worker_stops_after_losing_its_publishing_lease() {
    let store = ClaimStore {
        lose_after_publishing: true,
        ..ClaimStore::default()
    };
    let mut fixture = WorkerFixture::configured(store, ReviewedOnly::default());
    fixture.reviewed_source();
    fixture.run();

    fixture.assert_receipt(0, "publishing", None);
    assert_eq!(fixture.store.receipts.lock().unwrap().len(), 1);
    assert_eq!(
        &*fixture.store.rejected_finishes.lock().unwrap(),
        &["failed"]
    );
}

#[test]
fn worker_rejects_a_held_publication_lock_without_quiescing_or_touching_remote() {
    let mut fixture = WorkerFixture::new();
    let lock = fixture.worker.config.state_root().join(format!(
        "{}.lock",
        fixture.job["publication_id"].as_str().unwrap()
    ));
    let file = std::fs::File::create(lock).unwrap();
    file.lock().unwrap();
    fixture.run();

    assert!(fixture.quiesced.lock().unwrap().is_empty());
    let receipts = fixture.store.receipts.lock().unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].status, "failed");
    assert!(receipts[0].summary.contains("publication_already_owned"));
    file.unlock().unwrap();
}
