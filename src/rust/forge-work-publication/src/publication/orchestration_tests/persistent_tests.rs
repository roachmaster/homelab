use super::{
    BranchState, BranchStore, WorkerFixture, DIFFERENT_WORKFLOW, HEAD, OTHER, PR, PREVIOUS,
    WORKFLOW,
};
use serde_json::json;

#[test]
fn persistent_worker_reserves_and_confirms_the_candidate_before_creating_a_draft() {
    for matching_open_pr in [false, true] {
        let branch_store = BranchStore::default();
        let mut fixture = WorkerFixture::persistent(branch_store.clone());
        fixture.reviewed_source();
        fixture.remote(None);
        fixture.open_prs(json!([]));
        fixture.verify();
        fixture.open_prs(json!([]));
        fixture.push_command(Some(""));
        fixture.remote(Some(HEAD));
        if matching_open_pr {
            fixture.open_prs(json!([fixture.pull_request(HEAD)]));
        } else {
            fixture.open_prs(json!([]));
            fixture.post(Ok(serde_json::to_vec(&fixture.pull_request(HEAD)).unwrap()));
        }
        fixture.run();

        fixture.assert_receipt(0, "publishing", None);
        fixture.assert_receipt(1, "published", Some(PR));
        let state = branch_store.0.lock().unwrap();
        assert_eq!(state.workflow.as_deref(), Some(WORKFLOW));
        assert_eq!(state.head.as_deref(), Some(HEAD));
        assert_eq!(state.active_pr.as_deref(), Some(PR));
        assert_eq!(state.ownership_checks, 1);
        assert_eq!(
            state.records,
            [
                (HEAD.to_string(), None),
                (HEAD.to_string(), Some(PR.to_string())),
            ]
        );
    }
}

#[test]
fn persistent_worker_updates_the_reserved_pr_at_its_confirmed_old_head() {
    let branch_store = BranchStore::seeded(BranchState {
        workflow: Some(WORKFLOW.to_string()),
        head: Some(PREVIOUS.to_string()),
        active_pr: Some(PR.to_string()),
        ..BranchState::default()
    });
    let mut fixture = WorkerFixture::persistent(branch_store.clone());
    fixture.reviewed_source();
    fixture.remote(Some(PREVIOUS));
    fixture.open_prs(json!([fixture.pull_request(PREVIOUS)]));
    fixture.verify();
    fixture.open_prs(json!([fixture.pull_request(PREVIOUS)]));
    fixture.push_command(Some(PREVIOUS));
    fixture.remote(Some(HEAD));
    fixture.open_prs(json!([fixture.pull_request(HEAD)]));
    fixture.run();

    fixture.assert_receipt(1, "published", Some(PR));
    let state = branch_store.0.lock().unwrap();
    assert_eq!(state.ownership_checks, 1);
    assert_eq!(
        state.records,
        [
            (HEAD.to_string(), None),
            (HEAD.to_string(), Some(PR.to_string())),
        ]
    );
}

#[test]
fn persistent_worker_stops_before_remote_writes_for_changed_open_pr_or_head() {
    for unexpected_remote_head in [false, true] {
        let branch_store = BranchStore::default();
        let mut fixture = WorkerFixture::persistent(branch_store.clone());
        let reason = if unexpected_remote_head {
            fixture.reviewed_source();
            fixture.remote(Some(OTHER));
            "remote_branch_identity_changed"
        } else {
            fixture.reviewed_source();
            fixture.remote(None);
            fixture.open_prs(json!([]));
            fixture.verify();
            fixture.open_prs(json!([fixture.pull_request(OTHER)]));
            "branch_open_pr_conflict"
        };
        fixture.open_prs(json!([]));
        fixture.run();

        fixture.assert_receipt(0, "publishing", None);
        fixture.assert_receipt(1, "failed", None);
        assert!(fixture.store.receipts.lock().unwrap()[1]
            .summary
            .contains(reason));
        let state = branch_store.0.lock().unwrap();
        assert!(state.records.is_empty());
        assert!(state.head.is_none());
        assert!(state.active_pr.is_none());
        assert_eq!(state.ownership_checks, usize::from(!unexpected_remote_head));
    }
}

#[test]
fn persistent_worker_does_not_reconcile_a_conflicting_workflow_reservation() {
    let branch_store = BranchStore::seeded(BranchState {
        workflow: Some(DIFFERENT_WORKFLOW.to_string()),
        ..BranchState::default()
    });
    let mut fixture = WorkerFixture::persistent(branch_store.clone());
    fixture.reviewed_source();
    fixture.run();

    let receipts = fixture.store.receipts.lock().unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].status, "failed");
    assert!(receipts[0].summary.contains("branch_ownership_conflict"));
    assert!(receipts[0].branch.is_none());
    assert_eq!(receipts[0].head.as_deref(), Some(HEAD));
    assert!(receipts[0].url.is_none());
    let state = branch_store.0.lock().unwrap();
    assert_eq!(state.workflow.as_deref(), Some(DIFFERENT_WORKFLOW));
    assert!(state.records.is_empty());
    assert_eq!(state.ownership_checks, 0);
}
