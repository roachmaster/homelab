//! Disposable PG16 acceptance for the service's real Stage-1 append adapter.
#![cfg(feature = "pg-fixture")]

use forge_ci::verifier::{Stage1EvidenceDelivery, Stage1EvidenceRecorder};
use forge_ci_common::stage1_evidence::{
    ActionRequest, Stage1AppendError, Stage1EvidenceRule, Stage1Report, Stage1Verdict,
};
use forge_ci_service::PgStage1EvidenceAppend;
use forge_postgres::pg_fixture::{pg16_available, DisposablePostgresCluster};
use forge_postgres::PgConfig;
use std::{fs, sync::Arc};
use uuid::Uuid;

fn query(cluster: &DisposablePostgresCluster, user: &str, sql: &str) -> (i32, String, String) {
    let path = cluster.root.join("service-adapter-test.sql");
    fs::write(
        &path,
        format!("\\pset format unaligned\n\\pset tuples_only on\n{sql}"),
    )
    .unwrap();
    cluster.run_sql_script(&path, user).unwrap()
}

#[test]
fn stage1_adapter_uses_the_frozen_binding_and_applies_each_delivery_once() {
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start().unwrap();
    let owner = "mission-control";
    cluster.enroll_kernel_principals(owner, "homelab").unwrap();

    let correlation = Uuid::new_v4();
    let root_digest = "a".repeat(64);
    let (code, digest, err) = query(
        &cluster,
        "postgres",
        &format!(
            "INSERT INTO forge_kernel.frozen_policies (policy_digest, policy_kind, spec)
             VALUES ('{root_digest}', 'workflow_snapshot', '{{}}');
             INSERT INTO forge_kernel.orchestrations
                (correlation_id, owner_id, project_alias, lifecycle_kind, current_stage, status, policy_digest)
             VALUES ('{correlation}', '{owner}', 'homelab', 'coding_task', 'stage1_verify', 'queued', '{root_digest}');
             SELECT policy_digest FROM forge_kernel.orchestration_stage_policy_bindings
                WHERE correlation_id = '{correlation}';"
        ),
    );
    assert_eq!(code, 0, "{err}");
    let digest = digest.lines().last().unwrap().to_owned();
    assert_eq!(digest.len(), 64);

    let recorder = |user: &str| {
        Stage1EvidenceRecorder::new(Arc::new(PgStage1EvidenceAppend::new(PgConfig {
            host: cluster.root.display().to_string(),
            user: user.into(),
            ..PgConfig::new(owner)
        })))
    };
    let verifier = recorder("forge_ci_verifier");
    let non_verifier = recorder("forge_coding_worker");
    let sub_event_id = Uuid::new_v4();
    let action = ActionRequest {
        action_id: Uuid::new_v4().to_string(),
        orchestration_correlation_id: correlation.to_string(),
        candidate_commit: "b".repeat(40),
        candidate_tree_sha: "c".repeat(40),
        policy_version: "stage1-1".into(),
        expected_version: 1,
        expected_last_seq: 1,
        expected_policy_digest: Some(digest.clone()),
    };
    let delivery = |action: &ActionRequest| Stage1EvidenceDelivery {
        rule: Stage1EvidenceRule::UnitTestRun,
        sub_event_id: sub_event_id.to_string(),
        idempotency_key: "pg16-stage1-adapter".into(),
        locator: "stage1/unit/adapter".into(),
        report: Stage1Report {
            schema_version: 1,
            policy_version: action.policy_version.clone(),
            suite: "unit".into(),
            execution_profile: "stage1".into(),
            candidate_tree_sha: action.candidate_tree_sha.clone(),
            result: Stage1Verdict::Passed,
        },
    };
    let state = || {
        let (code, out, err) = query(
            &cluster,
            "postgres",
            &format!(
                "SELECT version, last_seq,
                    (SELECT count(*) FROM forge_kernel.sub_events
                      WHERE sub_event_id = '{sub_event_id}'),
                    (SELECT count(*) FROM forge_kernel.stage1_evidence_attestations
                      WHERE correlation_id = '{correlation}')
                 FROM forge_kernel.orchestrations WHERE correlation_id = '{correlation}';"
            ),
        );
        assert_eq!(code, 0, "{err}");
        out.lines().last().unwrap().to_owned()
    };

    let (code, _, err) = query(
        &cluster,
        "forge_ci_verifier",
        "\\set VERBOSITY verbose\nSELECT * FROM forge_kernel.orchestration_stage_policy_bindings;",
    );
    assert_ne!(code, 0);
    assert!(err.contains("42501"), "{err}");

    let mut wrong = action.clone();
    wrong.policy_version = "wrong-version".into();
    assert_eq!(
        verifier.record(&wrong, delivery(&wrong)),
        Err(Stage1AppendError::Authentication)
    );
    assert_eq!(state(), "1|1|0|0");

    let mut stale = action.clone();
    stale.expected_last_seq = 2;
    assert_eq!(
        verifier.record(&stale, delivery(&stale)),
        Err(Stage1AppendError::HeadConflict)
    );
    assert_eq!(state(), "1|1|0|0");

    assert_eq!(
        non_verifier.record(&action, delivery(&action)),
        Err(Stage1AppendError::Authentication)
    );
    assert_eq!(state(), "1|1|0|0");

    let mut wrong_digest = action.clone();
    wrong_digest.expected_policy_digest = Some(root_digest);
    assert_eq!(
        verifier.record(&wrong_digest, delivery(&wrong_digest)),
        Err(Stage1AppendError::BindingMismatch)
    );
    assert_eq!(state(), "1|1|0|0");

    let receipt = verifier.record(&action, delivery(&action)).unwrap();
    assert_eq!(receipt.authenticated_verifier, "forge-ci-verifier");
    assert_eq!(receipt.frozen_policy_digest, digest);
    assert_eq!((receipt.version, receipt.seq), (2, 2));
    assert_eq!(state(), "2|2|1|1");
    assert_eq!(
        verifier.record(&action, delivery(&action)),
        Err(Stage1AppendError::DuplicateDelivery)
    );
    assert_eq!(state(), "2|2|1|1");

    let mut unstamped_digest = action;
    unstamped_digest.expected_version = receipt.version;
    unstamped_digest.expected_last_seq = receipt.seq;
    unstamped_digest.expected_policy_digest = None;
    let mut component = delivery(&unstamped_digest);
    component.rule = Stage1EvidenceRule::ComponentTestReport;
    component.sub_event_id = Uuid::new_v4().to_string();
    component.idempotency_key = "pg16-stage1-component".into();
    component.locator = "stage1/component/adapter".into();
    component.report.suite = "component".into();
    let receipt = verifier.record(&unstamped_digest, component).unwrap();
    assert_eq!(receipt.frozen_policy_digest, digest);
    assert_eq!(state(), "3|3|1|2");
}
