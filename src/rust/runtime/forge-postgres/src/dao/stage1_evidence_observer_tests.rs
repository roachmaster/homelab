//! Hermetic unit, fail-closed mapping, and in-memory E2E seam tests for
//! `PgStage1EvidenceObserver` (Q14a-01).

use super::stage1_evidence::{PgStage1EvidenceStore, APPEND_STAGE1_EVIDENCE_SQL};
use super::stage1_evidence_observer::{
    correlate_stage1_attestations, derive_verification_digest, ObservedStage1Attestation,
    PgStage1EvidenceObserver, OBSERVE_ACTIVE_WORKSPACE_STAGE1_EVIDENCE_SQL,
};
use crate::boot::{
    installed_workspace_proxy_with_verifier_transactions, installed_workspace_publish_handoff_with,
    register_workspace_supervisor, DatabaseSessionFactory, PublishOrderObservation,
};
use crate::error::AdapterError;
use crate::io_client::workspace_fixture::{SupervisorWire, WorkspaceDatabase};
use crate::io_client::{
    DatabaseRow, FixtureColumn, Statement, StatementClient, StatementResult, TransactionBody,
    TransactionClient, TransactionMode,
};
use crate::tx::Tx;
use crate::PgConfig;
use forge_core::{bootstrap::Registry, io_client::IoClient, provider::Factory, task::Task};
use forge_work::branch_guardian::feature_merge::{EvidenceRule, FeatureMergePolicy};
use forge_work::kernel::{
    frozen_feature_merge_policy_json, ArtifactBlob, Stage1EvidenceAppendInput, Stage1EvidenceRule,
};
use forge_work::worker::workspace_sync::{
    Assignment, GrantClusterRequest, GrantClusterResult, SyncOutcome, SyncScope, Target, Turn,
    VerificationLookup,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tokio_postgres::types::Type;
use uuid::Uuid;

fn sample_assignment() -> Assignment {
    Assignment {
        scope: SyncScope {
            owner: "mission-control".into(),
            project: "homelab".into(),
            agent: "agy".into(),
        },
        namespace: "cicd".into(),
        claim: "forge-agy-proxy-smoke-workspace".into(),
        branch: "feature/agy".into(),
    }
}

fn make_report_bytes(
    policy_version: &str,
    suite: &str,
    execution_profile: &str,
    candidate_tree_sha: &str,
    result: &str,
) -> (Vec<u8>, String) {
    let body = serde_json::to_vec(&json!({
        "schema_version": 1,
        "policy_version": policy_version,
        "suite": suite,
        "execution_profile": execution_profile,
        "candidate_tree_sha": candidate_tree_sha,
        "result": result,
    }))
    .unwrap();
    let sha = format!("{:x}", Sha256::digest(&body));
    (body, sha)
}

struct SampleClaim<'a> {
    claim_id: Uuid,
    work_item_id: Uuid,
    correlation_id: Uuid,
    candidate_commit: &'a str,
    candidate_tree_sha: &'a str,
    policy_digest: &'a str,
}

fn sample_row(
    claim: &SampleClaim<'_>,
    rule: &str,
    suite: &str,
    result: &str,
) -> ObservedStage1Attestation {
    let (artifact_body, artifact_sha256) = make_report_bytes(
        "stage1-1",
        suite,
        "stage1",
        claim.candidate_tree_sha,
        result,
    );
    ObservedStage1Attestation {
        claim_id: claim.claim_id,
        work_item_id: claim.work_item_id,
        correlation_id: claim.correlation_id,
        candidate_commit: claim.candidate_commit.into(),
        candidate_tree_sha: claim.candidate_tree_sha.into(),
        policy_digest: claim.policy_digest.into(),
        policy_version: "stage1-1".into(),
        evidence_rule: rule.into(),
        suite: suite.into(),
        execution_profile: "stage1".into(),
        locator: format!("stage1/{}/{suite}", claim.claim_id),
        sub_event_id: Uuid::new_v4(),
        artifact_sha256,
        authenticated_principal: "forge-ci-verifier".into(),
        authenticated_db_role: "forge_ci_verifier".into(),
        artifact_body,
    }
}

#[test]
fn constructor_and_lookup_validation_fail_closed_before_io() {
    let valid_pg = PgConfig {
        host: "/database-socket".into(),
        user: "forge_agent".into(),
        ..PgConfig::new("mission-control")
    };
    let observer = PgStage1EvidenceObserver::new(valid_pg.clone()).unwrap();
    assert_eq!(observer.owner_id(), "mission-control");

    for wrong_role in [
        "forge_coding_worker",
        "forge_ci_verifier",
        "forge_workspace_supervisor",
        "forge_coding_reconciler",
    ] {
        let mut bad = valid_pg.clone();
        bad.user = wrong_role.into();
        let err = PgStage1EvidenceObserver::new(bad).err().unwrap();
        assert!(err.contains("forge_agent"), "unexpected error: {err}");
    }

    let mut invalid_cfg = valid_pg;
    invalid_cfg.owner = "".into();
    assert!(PgStage1EvidenceObserver::new(invalid_cfg).is_err());

    let db = Arc::new(WorkspaceDatabase::assigned(sample_assignment()));
    assert!(PgStage1EvidenceObserver::with_transactions("   ", db.clone()).is_err());
    let injected = PgStage1EvidenceObserver::with_transactions("mission-control", db).unwrap();

    // Foreign owner rejected before any transaction.
    let mut foreign = sample_assignment();
    foreign.scope.owner = "other-owner".into();
    assert!(injected
        .execute(VerificationLookup {
            assignment: foreign,
            source_lease: Uuid::new_v4(),
            main_revision: "a".repeat(40),
        })
        .unwrap_err()
        .contains("foreign owner"));

    // Nil lease or bad main_revision rejected before any transaction.
    assert!(injected
        .execute(VerificationLookup {
            assignment: sample_assignment(),
            source_lease: Uuid::nil(),
            main_revision: "a".repeat(40),
        })
        .unwrap_err()
        .contains("invalid workspace verification lookup identity"));
    assert!(injected
        .execute(VerificationLookup {
            assignment: sample_assignment(),
            source_lease: Uuid::new_v4(),
            main_revision: "not-hex".into(),
        })
        .unwrap_err()
        .contains("invalid workspace verification lookup identity"));
}

#[test]
fn correlate_stage1_attestations_enforces_completeness_exact_tuple_and_fail_closed_invariants() {
    let source_lease = Uuid::new_v4();
    let claim_id = Uuid::new_v4();
    let work_item_id = Uuid::new_v4();
    let correlation_id = Uuid::new_v4();
    let commit = "3".repeat(40);
    let tree = "4".repeat(40);
    let policy_digest = "5".repeat(64);

    let claim = SampleClaim {
        claim_id,
        work_item_id,
        correlation_id,
        candidate_commit: &commit,
        candidate_tree_sha: &tree,
        policy_digest: &policy_digest,
    };
    let unit = sample_row(&claim, "unit_test_run", "unit", "passed");
    let component = sample_row(&claim, "component_test_report", "component", "passed");

    // Empty rows or nil source_lease => None.
    assert_eq!(correlate_stage1_attestations(source_lease, &[]), None);
    assert_eq!(
        correlate_stage1_attestations(Uuid::nil(), &[unit.clone(), component.clone()]),
        None
    );

    // Partial: single attestation only => None.
    assert_eq!(
        correlate_stage1_attestations(source_lease, std::slice::from_ref(&unit)),
        None
    );
    assert_eq!(
        correlate_stage1_attestations(source_lease, std::slice::from_ref(&component)),
        None
    );

    // Happy path: deterministic completion.
    let completion =
        correlate_stage1_attestations(source_lease, &[unit.clone(), component.clone()]).unwrap();
    assert_eq!(completion.source_lease, source_lease);
    assert_eq!(completion.verified_by, "forge-ci-verifier");
    assert_eq!(completion.candidate_commit, commit);
    assert_eq!(completion.candidate_tree, tree);
    assert_eq!(
        completion.verification_digest,
        derive_verification_digest(source_lease, &unit, &component)
    );
    // Order-independent across unit/component ordering.
    let reversed =
        correlate_stage1_attestations(source_lease, &[component.clone(), unit.clone()]).unwrap();
    assert_eq!(reversed, completion);
    // Identical duplicate row is idempotent.
    let duplicated = correlate_stage1_attestations(
        source_lease,
        &[unit.clone(), unit.clone(), component.clone()],
    )
    .unwrap();
    assert_eq!(duplicated, completion);

    // Non-passing verdict ("failed") => None.
    let failed_component = sample_row(&claim, "component_test_report", "component", "failed");
    assert_eq!(
        correlate_stage1_attestations(source_lease, &[unit.clone(), failed_component]),
        None
    );

    // Tampered artifact body (digest mismatch) => None.
    let mut tampered = component.clone();
    tampered.artifact_body = b"{\"schema_version\":1}".to_vec();
    assert_eq!(
        correlate_stage1_attestations(source_lease, &[unit.clone(), tampered]),
        None
    );

    // Malformed report JSON / extra field / wrong schema_version / mismatched suite => None.
    for bad_json in [
        json!({"schema_version": 2, "policy_version": "stage1-1", "suite": "component", "execution_profile": "stage1", "candidate_tree_sha": tree, "result": "passed"}),
        json!({"schema_version": 1, "policy_version": "stage1-1", "suite": "component", "execution_profile": "stage1", "candidate_tree_sha": tree, "result": "passed", "extra": true}),
        json!({"schema_version": 1, "policy_version": "wrong", "suite": "component", "execution_profile": "stage1", "candidate_tree_sha": tree, "result": "passed"}),
        json!({"schema_version": 1, "policy_version": "stage1-1", "suite": "wrong", "execution_profile": "stage1", "candidate_tree_sha": tree, "result": "passed"}),
        json!({"schema_version": 1, "policy_version": "stage1-1", "suite": "component", "execution_profile": "wrong", "candidate_tree_sha": tree, "result": "passed"}),
        json!({"schema_version": 1, "policy_version": "stage1-1", "suite": "component", "execution_profile": "stage1", "candidate_tree_sha": "9".repeat(40), "result": "passed"}),
        json!({"schema_version": 1, "policy_version": "stage1-1", "suite": "component", "execution_profile": "stage1", "candidate_tree_sha": tree, "result": "unknown"}),
    ] {
        let mut bad = component.clone();
        bad.artifact_body = serde_json::to_vec(&bad_json).unwrap();
        bad.artifact_sha256 = format!("{:x}", Sha256::digest(&bad.artifact_body));
        assert_eq!(
            correlate_stage1_attestations(source_lease, &[unit.clone(), bad]),
            None
        );
    }

    // Divergent claim tuple fields between unit and component => None.
    let mut diff_claim = component.clone();
    diff_claim.claim_id = Uuid::new_v4();
    assert_eq!(
        correlate_stage1_attestations(source_lease, &[unit.clone(), diff_claim]),
        None
    );

    let mut diff_commit = component.clone();
    diff_commit.candidate_commit = "9".repeat(40);
    assert_eq!(
        correlate_stage1_attestations(source_lease, &[unit.clone(), diff_commit]),
        None
    );

    let wrong_tree = "9".repeat(40);
    let diff_tree_claim = SampleClaim {
        candidate_tree_sha: &wrong_tree,
        ..claim
    };
    let mut diff_tree = sample_row(
        &diff_tree_claim,
        "component_test_report",
        "component",
        "passed",
    );
    assert_eq!(
        correlate_stage1_attestations(source_lease, &[unit.clone(), diff_tree.clone()]),
        None
    );
    diff_tree.candidate_tree_sha = tree.clone();
    assert_eq!(
        correlate_stage1_attestations(source_lease, &[unit.clone(), diff_tree]),
        None
    );

    let mut diff_policy = component.clone();
    diff_policy.policy_digest = "8".repeat(64);
    assert_eq!(
        correlate_stage1_attestations(source_lease, &[unit.clone(), diff_policy]),
        None
    );

    let mut diff_principal = component.clone();
    diff_principal.authenticated_principal = "other-verifier".into();
    assert_eq!(
        correlate_stage1_attestations(source_lease, &[unit.clone(), diff_principal]),
        None
    );

    // Duplicate passing attestations for the same rule with divergent sub_event_id/locator => None.
    let mut alt_unit = unit.clone();
    alt_unit.sub_event_id = Uuid::new_v4();
    assert_eq!(
        correlate_stage1_attestations(source_lease, &[unit.clone(), alt_unit, component.clone()]),
        None
    );

    // Unknown evidence_rule or invalid field shapes => None.
    let mut unknown_rule = component.clone();
    unknown_rule.evidence_rule = "stage2_main".into();
    assert_eq!(
        correlate_stage1_attestations(source_lease, &[unit.clone(), unknown_rule]),
        None
    );
    let mut zero_policy = component.clone();
    zero_policy.policy_digest = "0".repeat(64);
    assert_eq!(
        correlate_stage1_attestations(source_lease, &[unit, zero_policy]),
        None
    );
}

type JobMap = BTreeMap<Uuid, (Uuid, Uuid, Value)>;

#[derive(Clone, Default)]
struct FakeCluster {
    state: Arc<Mutex<JobMap>>,
}

impl FakeCluster {
    fn bound_job_uid(&self, lease: Uuid) -> Uuid {
        self.state.lock().unwrap().get(&lease).unwrap().0
    }

    fn complete_pod(&self, lease: Uuid, outcome: Value) {
        let mut guard = self.state.lock().unwrap();
        let (job, pod, specimen) = guard.get_mut(&lease).expect("bound lease");
        let (job, pod) = (*job, *pod);
        *specimen = json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": {
                "namespace": "cicd",
                "uid": pod,
                "ownerReferences": [{
                    "apiVersion": "batch/v1",
                    "kind": "Job",
                    "uid": job,
                    "controller": true
                }]
            },
            "spec": {"containers": [{"name": "writer"}]},
            "status": {
                "phase": "Succeeded",
                "containerStatuses": [{
                    "name": "writer",
                    "state": {"terminated": {
                        "exitCode": 0,
                        "finishedAt": "2026-12-15T12:00:00Z",
                        "message": outcome.to_string()
                    }}
                }]
            }
        });
    }
}

impl IoClient for FakeCluster {
    type Request = GrantClusterRequest;
    type Response = GrantClusterResult;
    type Error = String;

    fn execute(&self, request: GrantClusterRequest) -> Result<GrantClusterResult, String> {
        let mut guard = self.state.lock().unwrap();
        match request {
            GrantClusterRequest::EnsureJob { intent, bound } => {
                let entry = guard.entry(intent.lease).or_insert_with(|| {
                    let job = bound.unwrap_or_else(Uuid::new_v4);
                    let pod = Uuid::new_v4();
                    let specimen = json!({
                        "apiVersion": "v1",
                        "kind": "Pod",
                        "metadata": {"namespace": "cicd", "uid": pod},
                        "status": {"phase": "Running"}
                    });
                    (job, pod, specimen)
                });
                Ok(GrantClusterResult::Job(entry.0))
            }
            GrantClusterRequest::ObservePods { intent, .. } => {
                let (_, pod, specimen) = guard.get(&intent.lease).expect("known job");
                Ok(GrantClusterResult::Pods(vec![(*pod, specimen.clone())]))
            }
            GrantClusterRequest::Deliver { .. } => Ok(GrantClusterResult::Delivered),
            GrantClusterRequest::ReadAttachment { .. } => Err("unexpected attachment read".into()),
        }
    }
}

#[derive(Clone)]
struct ActiveClaimState {
    claim_id: Uuid,
    work_item_id: Uuid,
    correlation_id: Uuid,
    owner_id: String,
    project_alias: String,
    agent: String,
    source_lease: Uuid,
    main_revision: String,
    candidate_commit: String,
    candidate_tree_sha: String,
    policy_digest: String,
    policy_version: String,
    active: bool,
    bundle_ready: bool,
}

#[derive(Default)]
struct SeamKernelState {
    version: i64,
    last_seq: i64,
    claim: Option<ActiveClaimState>,
    attestations: Vec<ObservedStage1Attestation>,
}

/// Composes the existing `WorkspaceDatabase` fixture with M0092 `append_stage1_evidence`
/// and M0099 `observe_active_workspace_stage1_evidence` semantics so the full production
/// handoff seam runs hermetically with zero DB and zero NATS.
#[derive(Clone)]
struct SeamDb {
    workspace: Arc<WorkspaceDatabase>,
    kernel: Arc<Mutex<SeamKernelState>>,
}

impl SeamDb {
    fn new(assignment: Assignment) -> Self {
        Self {
            workspace: Arc::new(WorkspaceDatabase::assigned(assignment)),
            kernel: Arc::new(Mutex::new(SeamKernelState {
                version: 1,
                last_seq: 1,
                claim: None,
                attestations: Vec::new(),
            })),
        }
    }
}

struct SeamSession<'a, 'b, 'c> {
    kernel: &'a Arc<Mutex<SeamKernelState>>,
    ws_tx: &'a mut Tx<'b, 'c>,
    rls_owner: Option<String>,
    rls_boundary: Option<String>,
}

impl StatementClient for SeamSession<'_, '_, '_> {
    fn execute(&mut self, stmt: Statement<'_>) -> Result<StatementResult, AdapterError> {
        let parse_str = |idx: usize| -> String {
            let mut s = format!("{:?}", stmt.parameters[idx]);
            if s.starts_with('"') && s.ends_with('"') {
                s = serde_json::from_str(&s).unwrap_or(s);
            }
            s
        };
        let parse_uuid = |idx: usize| -> Uuid { Uuid::parse_str(&parse_str(idx)).unwrap() };
        let parse_i64 = |idx: usize| -> i64 { parse_str(idx).parse().unwrap() };

        if stmt.sql.contains("set_config('forge.kernel_owner'") {
            self.rls_owner = Some(parse_str(0));
            self.rls_boundary = Some(parse_str(1));
            return Ok(StatementResult::Affected(1));
        }

        if stmt.sql == APPEND_STAGE1_EVIDENCE_SQL {
            let correlation_id = parse_uuid(0);
            let expected_version = parse_i64(1);
            let expected_last_seq = parse_i64(2);
            let sub_event_id = parse_uuid(3);
            let locator = parse_str(9);
            let evidence_rule = parse_str(10);
            let suite = parse_str(11);
            let execution_profile = parse_str(12);
            let policy_version = parse_str(13);
            let candidate_tree_sha = parse_str(14);
            let artifact_sha256 = parse_str(15);
            // Decode raw byte slice from Debug formatting of &[u8] / Vec<u8>.
            let raw_bytes: Vec<u8> = serde_json::from_str(&format!("{:?}", stmt.parameters[17]))
                .map_err(|e| AdapterError::Protocol(e.to_string()))?;
            let mut st = self.kernel.lock().unwrap();
            let claim = st
                .claim
                .clone()
                .ok_or_else(|| AdapterError::OutcomeConflict("missing orchestration".into()))?;
            if claim.correlation_id != correlation_id {
                return Err(AdapterError::OutcomeConflict(
                    "orchestration mismatch".into(),
                ));
            }
            if st.version != expected_version || st.last_seq != expected_last_seq {
                return Err(AdapterError::OutcomeConflict("stale CAS".into()));
            }
            st.version += 1;
            st.last_seq += 1;
            let next_version = st.version;
            let next_seq = st.last_seq;
            let verifier_principal = "forge-ci-verifier".to_string();
            let verifier_db_role = "forge_ci_verifier".to_string();
            let policy_digest = claim.policy_digest.clone();
            st.attestations.push(ObservedStage1Attestation {
                claim_id: claim.claim_id,
                work_item_id: claim.work_item_id,
                correlation_id,
                candidate_commit: claim.candidate_commit,
                candidate_tree_sha,
                policy_digest: policy_digest.clone(),
                policy_version,
                evidence_rule,
                suite,
                execution_profile,
                locator,
                sub_event_id,
                artifact_sha256,
                authenticated_principal: verifier_principal.clone(),
                authenticated_db_role: verifier_db_role.clone(),
                artifact_body: raw_bytes,
            });
            let row = DatabaseRow::fixture(vec![
                FixtureColumn::new("next_version", Type::INT8, &next_version),
                FixtureColumn::new("next_seq", Type::INT8, &next_seq),
                FixtureColumn::new("verifier_principal", Type::TEXT, &verifier_principal),
                FixtureColumn::new("verifier_db_role", Type::TEXT, &verifier_db_role),
                FixtureColumn::new("frozen_policy_digest", Type::TEXT, &policy_digest),
            ]);
            return Ok(StatementResult::Rows(vec![row]));
        }

        if stmt.sql == OBSERVE_ACTIVE_WORKSPACE_STAGE1_EVIDENCE_SQL {
            let owner = parse_str(0);
            let project = parse_str(1);
            let agent = parse_str(2);
            let source_lease = parse_uuid(3);
            let main_revision = parse_str(4);
            if self.rls_owner.as_deref() != Some(owner.as_str())
                || self.rls_boundary.as_deref() != Some("internal")
            {
                return Err(AdapterError::OutcomeConflict("42501 scope denied".into()));
            }
            let st = self.kernel.lock().unwrap();
            let Some(claim) = st.claim.as_ref() else {
                return Ok(StatementResult::Rows(vec![]));
            };
            if !claim.active
                || !claim.bundle_ready
                || claim.owner_id != owner
                || claim.project_alias != project
                || claim.agent != agent
                || claim.source_lease != source_lease
                || claim.main_revision != main_revision
            {
                return Ok(StatementResult::Rows(vec![]));
            }
            let rows: Vec<DatabaseRow> = st
                .attestations
                .iter()
                .filter(|att| {
                    att.correlation_id == claim.correlation_id
                        && att.candidate_tree_sha == claim.candidate_tree_sha
                        && att.policy_digest == claim.policy_digest
                        && att.policy_version == claim.policy_version
                })
                .map(|att| {
                    DatabaseRow::fixture(vec![
                        FixtureColumn::new("claim_id", Type::UUID, &att.claim_id),
                        FixtureColumn::new("work_item_id", Type::UUID, &att.work_item_id),
                        FixtureColumn::new("correlation_id", Type::UUID, &att.correlation_id),
                        FixtureColumn::new("candidate_commit", Type::TEXT, &att.candidate_commit),
                        FixtureColumn::new(
                            "candidate_tree_sha",
                            Type::TEXT,
                            &att.candidate_tree_sha,
                        ),
                        FixtureColumn::new("policy_digest", Type::TEXT, &att.policy_digest),
                        FixtureColumn::new("policy_version", Type::TEXT, &att.policy_version),
                        FixtureColumn::new("evidence_rule", Type::TEXT, &att.evidence_rule),
                        FixtureColumn::new("suite", Type::TEXT, &att.suite),
                        FixtureColumn::new("execution_profile", Type::TEXT, &att.execution_profile),
                        FixtureColumn::new("locator", Type::TEXT, &att.locator),
                        FixtureColumn::new("sub_event_id", Type::UUID, &att.sub_event_id),
                        FixtureColumn::new("artifact_sha256", Type::TEXT, &att.artifact_sha256),
                        FixtureColumn::new(
                            "authenticated_principal",
                            Type::TEXT,
                            &att.authenticated_principal,
                        ),
                        FixtureColumn::new(
                            "authenticated_db_role",
                            Type::TEXT,
                            &att.authenticated_db_role,
                        ),
                        FixtureColumn::new("artifact_body", Type::BYTEA, &att.artifact_body),
                    ])
                })
                .collect();
            return Ok(StatementResult::Rows(rows));
        }

        // Delegate all workspace_sync / admit_workspace_job / record_verified_publish_receipt
        // statements directly to the unmodified WorkspaceDatabase transaction.
        self.ws_tx.execute(stmt)
    }
}

impl TransactionClient for SeamDb {
    fn execute(
        &self,
        mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        let kernel = &self.kernel;
        let mut inner = |ws_tx: &mut Tx<'_, '_>| -> Result<(), AdapterError> {
            let mut session = SeamSession {
                kernel,
                ws_tx,
                rls_owner: None,
                rls_boundary: None,
            };
            let mut tx = Tx::new(&mut session);
            body(&mut tx)
        };
        self.workspace.execute(mode, &mut inner)
    }
}

#[test]
fn hermetic_e2e_seam_appends_stage1_observes_completion_admits_publish_and_rejects_negatives() {
    let assignment = sample_assignment();
    let holder = assignment.coordinator_id().unwrap();
    let main_rev = "d".repeat(40);
    let before_oid = "1".repeat(40);
    let checkpoint_oid = "2".repeat(40);
    let candidate_oid = "3".repeat(40);
    let tree_sha = "4".repeat(40);

    let policy = FeatureMergePolicy {
        version: "stage1-1".into(),
        unit_test_run: EvidenceRule {
            suite: "unit".into(),
            execution_profile: "stage1".into(),
            verifier: "forge-ci-verifier".into(),
        },
        component_test_report: EvidenceRule {
            suite: "component".into(),
            execution_profile: "stage1".into(),
            verifier: "forge-ci-verifier".into(),
        },
    };
    let (policy_digest, _) = frozen_feature_merge_policy_json(&policy).unwrap();

    let seam_db = Arc::new(SeamDb::new(assignment.clone()));
    seam_db.workspace.desire(Target {
        sequence: 1,
        revision: main_rev.clone(),
    });
    let observer =
        PgStage1EvidenceObserver::with_transactions("mission-control", seam_db.clone()).unwrap();
    let proxy = installed_workspace_proxy_with_verifier_transactions(
        assignment.clone(),
        holder,
        seam_db.clone(),
        observer.clone(),
    )
    .unwrap();
    let handoff =
        installed_workspace_publish_handoff_with(assignment.clone(), holder, seam_db.clone())
            .unwrap();
    let stage1_store =
        PgStage1EvidenceStore::with_transactions("mission-control", "homelab", seam_db.clone());

    let cluster = FakeCluster::default();
    let supervisor = Registry::new()
        .register(
            register_workspace_supervisor(
                DatabaseSessionFactory::with_transport(
                    PgConfig {
                        user: "forge_workspace_supervisor".into(),
                        ..PgConfig::new("mission-control")
                    },
                    Arc::new(SupervisorWire(seam_db.workspace.clone())),
                ),
                cluster.clone(),
            )
            .unwrap(),
        )
        .unwrap()
        .freeze()
        .unwrap()
        .into_factories()
        .1
        .create()
        .unwrap();

    // 1. Proxy admits Sync order; supervisor binds writer Job+Pod.
    assert_eq!(proxy.run(()).unwrap(), Turn::Sync(SyncOutcome::Pending));
    assert_eq!(supervisor.run(()).unwrap().delivered, 1);
    let prep_lease = *seam_db.workspace.orders().keys().next().unwrap();
    let _job_uid = cluster.bound_job_uid(prep_lease);

    // 2. Sync writer stops with `prepared` + VerificationBundle => bundle_ready.
    cluster.complete_pod(
        prep_lease,
        json!({
            "status": "prepared",
            "checkout": {
                "attempt": {
                    "scope": assignment.scope,
                    "lease": prep_lease,
                    "main_revision": main_rev
                },
                "assigned_branch": "feature/agy",
                "fetched_feature": before_oid,
                "checkpoint": checkpoint_oid,
                "candidate": candidate_oid,
                "candidate_tree": tree_sha,
                "bundle": {"bytes": 4096, "sha256": "b".repeat(64)}
            }
        }),
    );
    assert_eq!(supervisor.run(()).unwrap().recorded, 1);

    let claim_id = Uuid::new_v4();
    let work_item_id = Uuid::new_v4();
    let correlation_id = Uuid::new_v4();
    seam_db.kernel.lock().unwrap().claim = Some(ActiveClaimState {
        claim_id,
        work_item_id,
        correlation_id,
        owner_id: "mission-control".into(),
        project_alias: "homelab".into(),
        agent: "agy".into(),
        source_lease: prep_lease,
        main_revision: main_rev.clone(),
        candidate_commit: candidate_oid.clone(),
        candidate_tree_sha: tree_sha.clone(),
        policy_digest: policy_digest.clone(),
        policy_version: "stage1-1".into(),
        active: true,
        bundle_ready: true,
    });

    let lookup = VerificationLookup {
        assignment: assignment.clone(),
        source_lease: prep_lease,
        main_revision: main_rev.clone(),
    };

    // No attestations yet => None (pending).
    assert_eq!(observer.execute(lookup.clone()).unwrap(), None);
    assert_eq!(proxy.run(()).unwrap(), Turn::Sync(SyncOutcome::Pending));

    // Negative case 1: single attestation (unit_test_run only) => observer yields None.
    let (unit_bytes, _) = make_report_bytes("stage1-1", "unit", "stage1", &tree_sha, "passed");
    let unit_receipt = stage1_store
        .append_evidence(&Stage1EvidenceAppendInput {
            correlation_id,
            expected_version: 1,
            expected_last_seq: 1,
            sub_event_id: Uuid::new_v4(),
            node_name: "forge-ci-service".into(),
            claimed_actor_id: None,
            idempotency_key: format!("stage1/{prep_lease}/unit"),
            causation_ids: vec![],
            stage: "stage1_verify".into(),
            locator: format!("stage1/{prep_lease}/unit"),
            evidence_rule: Stage1EvidenceRule::UnitTestRun,
            suite: "unit".into(),
            execution_profile: "stage1".into(),
            policy_version: "stage1-1".into(),
            candidate_tree_sha: tree_sha.clone(),
            artifact: ArtifactBlob::from_bytes("application/json", unit_bytes).unwrap(),
            now_unix_ms: 1_797_100_000_000,
        })
        .unwrap();
    assert_eq!(observer.execute(lookup.clone()).unwrap(), None);
    assert_eq!(proxy.run(()).unwrap(), Turn::Sync(SyncOutcome::Pending));

    // Negative case 2: digest / candidate_tree mismatch on component => observer yields None.
    let wrong_tree = "e".repeat(40);
    let (wrong_comp_bytes, _) =
        make_report_bytes("stage1-1", "component", "stage1", &wrong_tree, "passed");
    let wrong_comp_receipt = stage1_store
        .append_evidence(&Stage1EvidenceAppendInput {
            correlation_id,
            expected_version: unit_receipt.version,
            expected_last_seq: unit_receipt.seq,
            sub_event_id: Uuid::new_v4(),
            node_name: "forge-ci-service".into(),
            claimed_actor_id: None,
            idempotency_key: format!("stage1/{prep_lease}/component-wrong-tree"),
            causation_ids: vec![],
            stage: "stage1_verify".into(),
            locator: format!("stage1/{prep_lease}/component-wrong-tree"),
            evidence_rule: Stage1EvidenceRule::ComponentTestReport,
            suite: "component".into(),
            execution_profile: "stage1".into(),
            policy_version: "stage1-1".into(),
            candidate_tree_sha: wrong_tree,
            artifact: ArtifactBlob::from_bytes("application/json", wrong_comp_bytes).unwrap(),
            now_unix_ms: 1_797_100_001_000,
        })
        .unwrap();
    assert_eq!(observer.execute(lookup.clone()).unwrap(), None);
    assert_eq!(proxy.run(()).unwrap(), Turn::Sync(SyncOutcome::Pending));

    // Append matching component_test_report attestation.
    let (comp_bytes, _) = make_report_bytes("stage1-1", "component", "stage1", &tree_sha, "passed");
    let _comp_receipt = stage1_store
        .append_evidence(&Stage1EvidenceAppendInput {
            correlation_id,
            expected_version: wrong_comp_receipt.version,
            expected_last_seq: wrong_comp_receipt.seq,
            sub_event_id: Uuid::new_v4(),
            node_name: "forge-ci-service".into(),
            claimed_actor_id: None,
            idempotency_key: format!("stage1/{prep_lease}/component"),
            causation_ids: vec![],
            stage: "stage1_verify".into(),
            locator: format!("stage1/{prep_lease}/component"),
            evidence_rule: Stage1EvidenceRule::ComponentTestReport,
            suite: "component".into(),
            execution_profile: "stage1".into(),
            policy_version: "stage1-1".into(),
            candidate_tree_sha: tree_sha.clone(),
            artifact: ArtifactBlob::from_bytes("application/json", comp_bytes).unwrap(),
            now_unix_ms: 1_797_100_002_000,
        })
        .unwrap();

    // Inactive/superseded claim => observer yields None even when both attestations exist.
    seam_db
        .kernel
        .lock()
        .unwrap()
        .claim
        .as_mut()
        .unwrap()
        .active = false;
    assert_eq!(observer.execute(lookup.clone()).unwrap(), None);
    seam_db
        .kernel
        .lock()
        .unwrap()
        .claim
        .as_mut()
        .unwrap()
        .active = true;

    // 3. Active claim + both passing attestations => observer yields BundleVerificationCompletion!
    let completion = observer.execute(lookup).unwrap().unwrap();
    assert_eq!(completion.source_lease, prep_lease);
    assert_eq!(completion.verified_by, "forge-ci-verifier");
    assert_eq!(completion.candidate_commit, candidate_oid);
    assert_eq!(completion.candidate_tree, tree_sha);

    // 4. Driving the installed proxy hands off through unmodified 8-arg
    //    record_verified_publish_receipt -> promote_verified_publish -> PublishOrders admit!
    let turn = proxy.run(()).unwrap();
    let Turn::PublishPending(publish_lease) = turn else {
        panic!("expected Turn::PublishPending after correlated Stage-1 evidence, got: {turn:?}");
    };
    assert_eq!(publish_lease.assignment, assignment);
    assert_eq!(publish_lease.main_revision, main_rev);
    assert!(!publish_lease.verification_receipt_id.is_nil());
    let orders = seam_db.workspace.orders();
    let publish_order = orders
        .get(&publish_lease.lease)
        .expect("admitted Publish order");
    assert_eq!(publish_order["kind"], "Publish");
    assert_eq!(
        publish_order["publish"]["receipt_id"],
        publish_lease.verification_receipt_id.to_string()
    );
    assert_eq!(
        publish_order["publish"]["verification_digest"],
        completion.verification_digest
    );

    // Negative case 3: conflicting replay on the same source_lease is rejected by the recorder.
    let mut conflicting = completion.clone();
    conflicting.verification_digest = "f".repeat(64);
    let replay_err = handoff.run(conflicting).unwrap_err();
    assert!(
        replay_err.contains("already exists with different digest"),
        "expected conflicting replay rejection, got: {replay_err}"
    );

    // Idempotent replay with the exact same completion succeeds with the same receipt_id.
    let idempotent = handoff.run(completion).unwrap();
    assert_eq!(idempotent.receipt_id, publish_lease.verification_receipt_id);
    assert!(matches!(
        idempotent.observation,
        PublishOrderObservation::Pending { .. }
    ));
}
