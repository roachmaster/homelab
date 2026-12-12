//! Production verifier-to-handoff receipt round trip.
//!
//! Runs the real `VerificationHost::run` against a canonical branch scope derived via
//! `forge_work::worker::agent_branch::branch_scope_for_branch("feature/grok")`, reads the
//! on-disk `<results_root>/<action_id>.json` through `FsVerificationReceiptReader`, and
//! proves both the verifier (`ActionRequest::validate`) and the receipt reader reject
//! raw Git branch scopes (`feature/grok`).

use super::super::lifecycle::VerificationHost;
use super::offline::{setup_sandbox_for_scope, ScriptedHostProcess};
use crate::verifier::ActionRequest;
use forge_core::io_client::IoClient;
use forge_work::worker::{
    agent_branch::branch_scope_for_branch,
    workspace_sync::{Assignment, FsVerificationReceiptReader, SyncScope, VerificationLookup},
};
use sha2::{Digest, Sha256};
use std::fs;
use std::sync::{atomic::AtomicBool, Arc};
use uuid::Uuid;

#[test]
fn production_verifier_emitted_branch_receipt_round_trips_into_workspace_receipt_reader() {
    let branch = "feature/grok";
    let canonical_scope = branch_scope_for_branch(branch).expect("canonical branch scope");
    assert!(canonical_scope.starts_with("branch/feature-grok-"));

    let sb = setup_sandbox_for_scope(&canonical_scope);
    let request_path = sb.config.spool_root.join(&sb.action).join("request.json");
    let raw_request = fs::read(&request_path).expect("read request.json");
    let parsed_request: ActionRequest =
        serde_json::from_slice(&raw_request).expect("parse ActionRequest");

    // 1. Verifier admission itself rejects raw Git branch scopes (`feature/grok`).
    let mut raw_branch_request = parsed_request.clone();
    raw_branch_request.branch_scope = branch.to_owned();
    assert!(
        raw_branch_request.validate(&sb.action, &sb.config).is_err(),
        "verifier must reject raw Git branch scope"
    );
    parsed_request
        .validate(&sb.action, &sb.config)
        .expect("canonical branch/<slug> scope must admit");

    // 2. Run the real production VerificationHost to write `<results_root>/<action>.json`.
    let host = VerificationHost::with_env(
        sb.config.clone(),
        ScriptedHostProcess::default(),
        sb.env.clone(),
    );
    let cancelled = Arc::new(AtomicBool::new(false));
    let emitted = host
        .run(&sb.action, cancelled)
        .expect("verifier host run must succeed");
    assert_eq!(emitted["status"], "passed");
    assert_eq!(emitted["branch_scope"], canonical_scope);

    let on_disk_path = sb.config.results_root.join(format!("{}.json", sb.action));
    let on_disk_bytes = fs::read(&on_disk_path).expect("verifier must write result file");
    let expected_digest = format!("{:x}", Sha256::digest(&on_disk_bytes));

    // 3. Production FsVerificationReceiptReader consumes the exact verifier-written file.
    let reader =
        FsVerificationReceiptReader::new(sb.config.results_root.clone()).expect("receipt reader");
    let source_lease = Uuid::parse_str(&sb.action).expect("action UUID");
    let assignment = Assignment {
        scope: SyncScope {
            owner: "mission-control".into(),
            project: "homelab".into(),
            agent: "grok".into(),
        },
        namespace: "cicd".into(),
        claim: "forge-grok-proxy-smoke-workspace".into(),
        branch: branch.into(),
    };
    let completion = reader
        .execute(VerificationLookup {
            assignment: assignment.clone(),
            source_lease,
            main_revision: "c".repeat(40),
        })
        .expect("receipt reader must accept verifier-emitted canonical receipt")
        .expect("passing verifier receipt must produce completion");
    assert_eq!(completion.source_lease, source_lease);
    assert_eq!(completion.verification_digest, expected_digest);
    assert_eq!(
        completion.verified_by,
        "forge-ci-verifier:forge-sdlc-jenkins-v4"
    );
    assert_eq!(
        completion.candidate_commit,
        emitted["candidate_commit"].as_str().unwrap()
    );
    assert_eq!(
        completion.candidate_tree,
        emitted["candidate_tree"].as_str().unwrap()
    );

    // 4. Cross-agent assignment fails closed against the exact same verifier-written receipt.
    let mut agy_assignment = assignment;
    agy_assignment.scope.agent = "agy".into();
    agy_assignment.claim = "forge-agy-proxy-smoke-workspace".into();
    agy_assignment.branch = "feature/agy".into();
    let cross_agent = reader
        .execute(VerificationLookup {
            assignment: agy_assignment,
            source_lease,
            main_revision: "c".repeat(40),
        })
        .unwrap_err();
    assert!(cross_agent.contains("branch_scope"), "{cross_agent}");
}
