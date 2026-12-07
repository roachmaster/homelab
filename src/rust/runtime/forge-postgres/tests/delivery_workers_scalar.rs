//! Actual socket-only PostgreSQL contracts for publisher adapter scalars.
//! Owned fixture rows are setup, not CI qualification or deployment receipts.
#![cfg(feature = "test-support")]
use forge_postgres::{
    client::PgSession,
    delivery_workers_adapter::PgDeliveryWorkers,
    pg_fixture::{pg16_available, DisposablePostgresCluster},
    reconciler::ReconcilerApi,
    PgConfig,
};
use forge_work::publication::ci_contract::CiGateContractFactory;
use forge_work::publication::delivery_stores::{
    DeliveryStorePort, DeliveryVerificationStore, PostMergeStorePort,
};
use serde_json::{json, Value};
use uuid::Uuid;

struct Fixture {
    cluster: DisposablePostgresCluster,
    runtime: tokio::runtime::Runtime,
    config: PgConfig,
}
impl Fixture {
    fn start() -> Option<Self> {
        if !pg16_available() {
            return None;
        }
        let cluster = DisposablePostgresCluster::start().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let config = PgConfig {
            host: cluster.root.display().to_string(),
            user: "forge_coding_reconciler".into(),
            ..PgConfig::new("fixture")
        };
        Some(Self {
            cluster,
            runtime,
            config,
        })
    }
    fn admin(&self, statements: &[&str]) {
        self.runtime
            .block_on(self.cluster.admin_exec(statements, false))
            .unwrap();
    }
    fn store(&self) -> PgDeliveryWorkers {
        PgDeliveryWorkers::new(self.config.clone())
    }
    fn grants(&self) {
        self.admin(&[
            "INSERT INTO forge_agent.post_merge_verification_grants(worker_role,owner_id,project_alias,enabled) VALUES('forge_coding_reconciler','fixture','homelab',true)",
            "INSERT INTO forge_agent.delivery_projects(owner_id,project_alias,repository) VALUES('fixture','homelab','fixture/repository')",
            "INSERT INTO forge_agent.delivery_capability_grants(worker_role,owner_id,project_alias,capability,enabled) VALUES('forge_coding_reconciler','fixture','homelab','observe',true),('forge_coding_reconciler','fixture','homelab','release',true)",
        ]);
    }
}
fn request(job: &Value) -> Value {
    let id = Uuid::parse_str(job["post_merge_id"].as_str().unwrap()).unwrap();
    json!({
        "action_id":id.to_string(),"prepare_action_id":Uuid::new_v5(&id,b"prepare-v1").to_string(),
        "workflow_id":job["workflow_id"],"project_alias":"homelab",
        "candidate_commit":job["merge_commit"],"candidate_tree":job["merge_tree"],
        "integration_base":job["merge_commit"],"source_branch":"main","branch_scope":"main",
        "verification_profile":"forge-sdlc-jenkins-v4","gate_manifest_sha256":"forge-sdlc-jenkins-v4:main",
        "correlation_id":job["correlation_id"]
    })
}

#[test]
fn ordinary_publisher_availability_decodes_sql_boolean_and_owner_scope() {
    let Some(f) = Fixture::start() else { return };
    let store = f.store();
    assert!(!store.post_merge_available("fixture").unwrap());
    assert!(!store.delivery_available("fixture").unwrap());
    f.grants();
    assert!(store.post_merge_available("fixture").unwrap());
    assert!(store.delivery_available("fixture").unwrap());
    assert!(!store.post_merge_available("another-owner").unwrap());
    assert!(!store.delivery_available("another-owner").unwrap());
    f.admin(&["UPDATE forge_agent.post_merge_verification_grants SET enabled=false"]);
    assert!(!store.post_merge_available("fixture").unwrap());
    assert!(!store.delivery_available("fixture").unwrap());
    let mut api = ReconcilerApi::new(PgSession::connect(f.config.clone()).unwrap());
    assert_eq!(api.expire_leases().unwrap(), 0); // actual INTEGER scalar, not JSON
}

#[test]
fn observed_main_boolean_calls_preserve_lease_epoch_and_request_replay() {
    let Some(f) = Fixture::start() else { return };
    f.grants();
    let store = std::sync::Arc::new(f.store());
    let delivery = DeliveryVerificationStore {
        store: store.clone(),
    };
    let observed = store
        .delivery_observe(
            "homelab",
            "fixture/repository",
            &"a".repeat(40),
            &"b".repeat(40),
            None,
        )
        .unwrap();
    let job = delivery
        .post_merge_claim("fixture-publisher")
        .unwrap()
        .unwrap();
    assert_eq!(job["post_merge_id"], observed["verification_id"]);
    assert!(delivery
        .post_merge_claim("second-publisher")
        .unwrap()
        .is_none());
    assert!(delivery.post_merge_start_allowed(&job).unwrap());
    assert!(delivery.post_merge_renew(&job).unwrap());
    let mut foreign = job.clone();
    foreign["lease_token"] = json!(Uuid::new_v4().to_string());
    assert!(delivery.post_merge_renew(&foreign).is_err());
    let mut wrong_epoch = job.clone();
    wrong_epoch["generation"] = json!(job["generation"].as_i64().unwrap() + 1);
    assert!(delivery.post_merge_start_allowed(&wrong_epoch).is_err());
    let prepared = request(&job);
    assert!(delivery.post_merge_checkpoint(&job, &prepared).unwrap());
    assert!(delivery.post_merge_checkpoint(&job, &prepared).unwrap());
    let mut changed = prepared.clone();
    changed["candidate_tree"] = json!("c".repeat(40));
    assert!(delivery.post_merge_checkpoint(&job, &changed).is_err());
    assert!(delivery
        .post_merge_finish(&job, "pending", &json!({}), "still observing")
        .unwrap());
    assert!(delivery
        .post_merge_finish(&job, "pending", &json!({}), "still observing")
        .unwrap());
    assert!(delivery
        .post_merge_finish(&job, "pending", &json!({}), "changed replay")
        .is_err());
    f.admin(&["UPDATE forge_agent.delivery_operations SET next_poll_at=clock_timestamp()-interval '1 second' WHERE kind='verify'"]);
    let next = delivery
        .post_merge_claim("fixture-publisher")
        .unwrap()
        .unwrap();
    assert_eq!(
        next["generation"].as_i64(),
        Some(job["generation"].as_i64().unwrap() + 1)
    );
    assert_eq!(next["request"], prepared);
    assert!(delivery.post_merge_renew(&job).is_err());
    assert!(delivery.post_merge_renew(&next).unwrap());
    let no_process = json!({"provider":"jenkins","target_action_id":next["post_merge_id"],"process_started":false});
    assert!(delivery
        .post_merge_finish(
            &next,
            "superseded",
            &no_process,
            "fixture stopped before launch"
        )
        .unwrap());
    assert!(delivery
        .post_merge_finish(
            &next,
            "superseded",
            &no_process,
            "fixture stopped before launch"
        )
        .unwrap());
    assert!(delivery
        .post_merge_claim("fixture-publisher")
        .unwrap()
        .is_none());
}

#[test]
fn post_merge_boolean_calls_bind_integer_epoch_and_fence_old_lease() {
    let Some(f) = Fixture::start() else { return };
    f.grants();
    f.admin(&[
        r#"INSERT INTO forge_agent.coding_tasks(owner_id,project_alias,id,idempotency_key,intent_digest,base_revision,mode,agent_profile,title,prompt,acceptance_criteria,pinned_recipe,recipe_digest,status,revision,review_required)
        VALUES('fixture','homelab','ef9990ba-a143-4807-9fa3-c8c0302bc601','post-merge-scalar',repeat('a',64),repeat('b',40),'plan','muse-db-primary','Fixture','Fixture','Fixture',
        jsonb_build_object('version',2,'backend','muse','model','external-runner','resource_profile','forge-external-db-v1','mode','plan','generation_token_limit',NULL,'policy_digest',repeat('a',64)),repeat('a',64),'queued',1,false)"#,
        "INSERT INTO forge_agent.post_merge_verifications(owner_id,project_alias,source_kind,workflow_id,source_action_id,root_task_id,merge_commit,merge_tree,merge_receipt) VALUES('fixture','homelab','external',gen_random_uuid(),gen_random_uuid(),'ef9990ba-a143-4807-9fa3-c8c0302bc601',repeat('c',40),repeat('d',40),'{}')",
    ]);
    let store = f.store();
    let job = store
        .post_merge_claim("fixture-publisher")
        .unwrap()
        .unwrap();
    assert!(store.post_merge_start_allowed(&job).unwrap());
    assert!(store.post_merge_renew(&job).unwrap());
    let prepared = request(&job);
    assert!(store.post_merge_checkpoint(&job, &prepared).unwrap());
    assert!(store.post_merge_checkpoint(&job, &prepared).unwrap());
    let mut wrong = job.clone();
    wrong["lease_token"] = json!(Uuid::new_v4().to_string());
    assert!(store.post_merge_renew(&wrong).is_err());
    let mut epoch = job.clone();
    epoch["generation"] = json!(job["generation"].as_i64().unwrap() + 1);
    assert!(store.post_merge_start_allowed(&epoch).is_err());
    assert!(store
        .post_merge_finish(&job, "pending", &json!({}), "pending")
        .unwrap());
    assert!(store
        .post_merge_finish(&job, "pending", &json!({}), "pending")
        .unwrap());
    f.admin(&["UPDATE forge_agent.post_merge_verifications SET next_poll_at=clock_timestamp()-interval '1 second'"]);
    let next = store
        .post_merge_claim("fixture-publisher")
        .unwrap()
        .unwrap();
    assert_eq!(
        next["generation"].as_i64(),
        Some(job["generation"].as_i64().unwrap() + 1)
    );
    assert!(store.post_merge_renew(&job).is_err());
    assert!(store.post_merge_renew(&next).unwrap());
    let no_process = json!({"provider":"jenkins","target_action_id":next["post_merge_id"],"process_started":false});
    assert!(store
        .post_merge_finish(&next, "superseded", &no_process, "fixture cleanup")
        .unwrap());
}

#[test]
fn unstarted_release_boolean_calls_keep_revocation_and_epoch_fences() {
    let Some(f) = Fixture::start() else { return };
    f.grants();
    let store = f.store();
    let observed = store
        .delivery_observe(
            "homelab",
            "fixture/repository",
            &"e".repeat(40),
            &"f".repeat(40),
            None,
        )
        .unwrap();
    // Owned fixture establishes a release-eligible row, not a claimed CI success.
    // No actor is invoked and no deployed/rollback receipt is manufactured.
    f.admin(&[
        "DELETE FROM forge_agent.delivery_operations WHERE kind='verify'",
        "UPDATE forge_agent.delivery_ledger SET verification_status='passed'",
        "INSERT INTO forge_agent.delivery_operations(operation_id,verification_id,owner_id,project_alias,kind,deadline_at) SELECT gen_random_uuid(),verification_id,owner_id,project_alias,'release',clock_timestamp()+interval '1 hour' FROM forge_agent.delivery_ledger",
    ]);
    let job = store
        .delivery_release_claim("fixture-publisher")
        .unwrap()
        .unwrap();
    assert_eq!(job["verification_id"], observed["verification_id"]);
    assert!(store.delivery_release_renew(&job).unwrap());
    assert!(store.delivery_release_start_allowed(&job).unwrap());
    let mut wrong = job.clone();
    wrong["generation"] = json!(job["generation"].as_i64().unwrap() + 1);
    assert!(store.delivery_release_renew(&wrong).is_err());
    f.admin(&["UPDATE forge_agent.delivery_capability_grants SET enabled=false WHERE capability='release'"]);
    assert!(store.delivery_release_start_allowed(&job).is_err());
    assert!(store.delivery_release_renew(&job).is_err());
    // Restoring the owned fixture grant enables cleanup, not a deployed result.
    f.admin(&[
        "UPDATE forge_agent.delivery_capability_grants SET enabled=true WHERE capability='release'",
        "UPDATE forge_agent.delivery_operations SET cancel_requested=true WHERE kind='release'",
    ]);
    assert!(!store.delivery_release_start_allowed(&job).unwrap());
    assert!(store.delivery_release_renew(&job).unwrap());
    assert!(store
        .delivery_release_finish(
            &job,
            "superseded",
            &json!({"process_started":false}),
            "unstarted fixture"
        )
        .unwrap());
    assert!(store
        .delivery_release_finish(
            &job,
            "superseded",
            &json!({"process_started":false}),
            "unstarted fixture"
        )
        .unwrap());
}

enum ReplacementOutcome {
    Cancelled,
    FailedBuild,
    Passed,
}

fn assert_observed_main_retry(outcome: ReplacementOutcome) {
    let Some(f) = Fixture::start() else { return };
    f.grants();
    let store = std::sync::Arc::new(f.store());
    let delivery = DeliveryVerificationStore {
        store: store.clone(),
    };
    let observed = store
        .delivery_observe(
            "homelab",
            "fixture/repository",
            &"c".repeat(40),
            &"d".repeat(40),
            None,
        )
        .unwrap();
    let first = delivery
        .post_merge_claim("fixture-publisher")
        .unwrap()
        .unwrap();
    assert_eq!(first["post_merge_id"], observed["verification_id"]);
    assert_eq!(first["retry_unusable_evidence"], true);
    let first_request = request(&first);
    assert!(delivery
        .post_merge_checkpoint(&first, &first_request)
        .unwrap());
    let stale = json!({"retry_after_cleanup":true});
    assert!(delivery
        .post_merge_finish(&first, "pending", &stale, "Unusable main evidence")
        .unwrap());
    f.admin(&[
        "UPDATE forge_agent.delivery_operations SET next_poll_at=clock_timestamp() WHERE kind='verify'",
    ]);
    let cleanup_lease = delivery
        .post_merge_claim("fixture-publisher")
        .unwrap()
        .unwrap();
    let foreign = json!({
        "provider":"jenkins","target_action_id":Uuid::from_u128(100).to_string(),"process_started":false
    });
    assert!(delivery.post_merge_retry(&cleanup_lease, &foreign).is_err());
    let cleanup = json!({
        "provider":"jenkins","target_action_id":first_request["action_id"],"process_started":false
    });
    assert!(delivery.post_merge_retry(&cleanup_lease, &cleanup).unwrap());
    assert!(delivery.post_merge_retry(&cleanup_lease, &cleanup).unwrap());
    let replacement = delivery
        .post_merge_claim("fixture-publisher")
        .unwrap()
        .unwrap();
    assert_eq!(replacement["post_merge_id"], first["post_merge_id"]);
    assert_eq!(replacement["workflow_id"], first["workflow_id"]);
    assert_eq!(replacement["correlation_id"], first["correlation_id"]);
    assert_eq!(replacement["merge_commit"], first["merge_commit"]);
    assert_eq!(replacement["merge_tree"], first["merge_tree"]);
    assert!(replacement["request"].is_null());
    assert_ne!(
        replacement["verification_attempt_id"],
        first_request["action_id"]
    );
    assert!(delivery
        .post_merge_checkpoint(&replacement, &first_request)
        .is_err());
    let attempt =
        Uuid::parse_str(replacement["verification_attempt_id"].as_str().unwrap()).unwrap();
    let mut retry_request = request(&replacement);
    retry_request["action_id"] = json!(attempt.to_string());
    retry_request["prepare_action_id"] = json!(Uuid::new_v5(&attempt, b"prepare-v1").to_string());
    assert!(delivery
        .post_merge_checkpoint(&replacement, &retry_request)
        .unwrap());
    assert!(delivery
        .post_merge_finish(&replacement, "failed", &cleanup, "Late cleanup")
        .is_err());
    let exact = json!({
        "provider":"jenkins","target_action_id":retry_request["action_id"],"process_started":false
    });
    assert!(!delivery.post_merge_retry(&replacement, &exact).unwrap());
    let (status, receipt) = match outcome {
        ReplacementOutcome::Cancelled => ("failed", exact),
        ReplacementOutcome::FailedBuild => {
            let mut receipt = retry_request;
            receipt["version"] = json!(4);
            receipt["expected_main"] = replacement["merge_commit"].clone();
            receipt["result"] = json!("FAILURE");
            receipt["provider"] = json!("jenkins");
            receipt["cleanup_confirmed"] = json!(true);
            receipt["check_receipt_sha256"] = json!("f".repeat(64));
            ("failed", receipt)
        }
        ReplacementOutcome::Passed => {
            let profile = retry_request["verification_profile"].as_str().unwrap();
            let plan = CiGateContractFactory::new(profile)
                .unwrap()
                .create()
                .plan("main")
                .unwrap();
            let mut receipt = retry_request.clone();
            receipt["version"] = json!(plan.result_version());
            receipt["result_version"] = json!(plan.result_version());
            receipt["expected_main"] = replacement["merge_commit"].clone();
            receipt["result"] = json!("SUCCESS");
            receipt["provider"] = json!("jenkins");
            receipt["cleanup_confirmed"] = json!(true);
            receipt["coverage"] = plan.coverage().unwrap();
            for key in ["bundle_sha256", "check_receipt_sha256", "log_sha256"] {
                receipt[key] = json!("f".repeat(64));
            }
            receipt["checks"] = json!(plan
                .checks
                .iter()
                .enumerate()
                .map(|(index, argv)| { json!({"index": index, "argv": argv, "returncode": 0}) })
                .collect::<Vec<_>>());
            let witness = forge_work::publication::ci_phases::event_stage_evidence_for_profile(
                profile,
                "main",
                &receipt["checks"],
                None,
            )
            .unwrap();
            for key in ["phase_results", "passed_kinds", "failure_kind"] {
                receipt[key] = witness[key].clone();
            }
            ("passed", receipt)
        }
    };
    assert!(delivery
        .post_merge_finish(&replacement, status, &receipt, "Replacement verified")
        .unwrap());
    if status == "passed" {
        let release = store
            .delivery_release_claim("fixture-publisher")
            .unwrap()
            .unwrap();
        assert_eq!(release["ci_action_id"], receipt["action_id"]);
        assert_eq!(release["commit_sha"], first["merge_commit"]);
    }
}

#[test]
fn observed_main_retry_archives_cleanup_and_fences_the_replacement() {
    assert_observed_main_retry(ReplacementOutcome::Cancelled);
}

#[test]
fn observed_main_retry_can_finish_with_a_bound_build_failure() {
    assert_observed_main_retry(ReplacementOutcome::FailedBuild);
}

#[test]
fn observed_main_retry_can_qualify_a_release_using_its_own_action() {
    assert_observed_main_retry(ReplacementOutcome::Passed);
}
