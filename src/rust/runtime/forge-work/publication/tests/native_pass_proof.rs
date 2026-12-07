use std::cell::RefCell;
use std::collections::VecDeque;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use forge_core::bootstrap::{RegistrationError, Registry};
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use forge_work::canonical::sha256_hex;
use forge_work::native_ci_completion::{NativePostfixPassEvidence, PostfixPassProofPort};
use forge_work::publication::boot::{
    register_native_pass_proof, register_native_pass_proof_with, BootError,
    NATIVE_PASS_PROOF_BINDING, NATIVE_PASS_PROOF_GROUP_ID,
};
use forge_work::publication::ci_contract::CiGateContractFactory;
use forge_work::publication::ci_phases::{event_stage_evidence, EVENT_PROFILE};
use forge_work::publication::durable_files::{durable_json, effective_uid};
use forge_work::publication::native_ci_proofs::{
    NativePostfixPassConfig, PassProofRead, ProtectedPassProofFiles,
};
use forge_work::publication::trusted_delivery::native_action_id;
use forge_work::publication::verification::check_id;
use forge_work::WorkError;
use serde_json::{json, Value};
use uuid::Uuid;

const VERSION: &str = "forge-native-jenkins-v3";
const WORKER_UID: u32 = 1401;
const HELPER: &[u8] = b"reviewed verifier bytes";
const CANDIDATE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const MAIN: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const TREE: &str = "cccccccccccccccccccccccccccccccccccccccc";
const GATE: &str = "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";

type Read = (PassProofRead, Result<Vec<u8>, WorkError>);

#[derive(Clone)]
struct ScriptedFiles(Rc<RefCell<VecDeque<Read>>>);

impl IoClient for ScriptedFiles {
    type Request = PassProofRead;
    type Response = Vec<u8>;
    type Error = WorkError;

    fn execute(&self, request: PassProofRead) -> Result<Vec<u8>, WorkError> {
        let (expected, response) = self
            .0
            .borrow_mut()
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected proof read {request:?}"));
        assert_eq!(request, expected);
        response
    }
}

struct Fixture {
    config: NativePostfixPassConfig,
    review: Value,
    task: Value,
    workflow: Value,
    helper_sha: String,
    action: String,
    receipt_sha: String,
    request_sha: String,
    checks: usize,
    reads: Vec<Read>,
}

fn extend(object: &mut Value, fields: Value) {
    object
        .as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
}

fn worker_read(path: PathBuf, value: Value) -> Read {
    (
        PassProofRead::WorkerOwned {
            path,
            owner_uid: WORKER_UID,
        },
        Ok(serde_json::to_vec(&value).unwrap()),
    )
}

impl Fixture {
    fn new() -> Self {
        let config = NativePostfixPassConfig::new(
            "/proof-test/state".into(),
            "/proof-test/spool".into(),
            "/proof-test/results".into(),
            WORKER_UID,
        )
        .unwrap();
        let task_id = Uuid::from_u128(1).to_string();
        let attempt_id = Uuid::from_u128(2).to_string();
        let review_id = Uuid::from_u128(3).to_string();
        let workflow_id = Uuid::from_u128(4).to_string();
        let correlation_id = Uuid::from_u128(5).to_string();
        let scope = json!({
            "owner_id": "fixture",
            "project_alias": "homelab",
            "task_id": task_id,
            "attempt_id": attempt_id,
            "review_id": review_id,
            "workflow_id": workflow_id,
            "correlation_id": correlation_id,
        });
        let mut identity = scope.clone();
        extend(
            &mut identity,
            json!({
                "candidate_commit": CANDIDATE,
                "candidate_tree": TREE,
                "native_gate_manifest_sha256": GATE,
            }),
        );
        let action = native_action_id(VERSION, &identity).unwrap();
        let prepare_action =
            Uuid::new_v5(&action.parse().unwrap(), b"candidate-bundle").to_string();
        let helper_sha = sha256_hex(HELPER);
        let plan = CiGateContractFactory::new(EVENT_PROFILE)
            .unwrap()
            .create()
            .plan("main")
            .unwrap();
        let mut binding_request = scope.clone();
        extend(
            &mut binding_request,
            json!({
                "action_id": action,
                "prepare_action_id": prepare_action,
                "candidate_commit": CANDIDATE,
                "candidate_tree": TREE,
                "integration_base": MAIN,
                "branch_scope": "main",
                "gate_manifest_sha256": GATE,
                "verification_profile": EVENT_PROFILE,
            }),
        );
        let binding = json!({
            "version": VERSION,
            "scope": scope,
            "request": binding_request,
            "native_gate_manifest_sha256": GATE,
            "verifier_sha256": helper_sha,
        });

        let expected = json!({
            "version": plan.result_version(),
            "action_id": action,
            "workflow_id": workflow_id,
            "project_alias": "homelab",
            "candidate_commit": CANDIDATE,
            "candidate_tree": TREE,
            "expected_main": MAIN,
            "branch_scope": "main",
            "gate_manifest_sha256": GATE,
            "verification_profile": EVENT_PROFILE,
            "correlation_id": correlation_id,
        });
        let request = worker_read(config.spool_root.join(&action).join("request.json"), {
            let mut submitted = expected.clone();
            submitted["bundle_sha256"] = json!("e".repeat(64));
            submitted
        });
        let request_sha = sha256_hex(request.1.as_ref().unwrap());
        let checks: Vec<_> = plan
            .checks
            .iter()
            .enumerate()
            .map(|(index, argv)| json!({"index": index, "argv": argv, "returncode": 0}))
            .collect();
        let mut root = expected.clone();
        extend(
            &mut root,
            json!({
                "status": "passed",
                "failure": null,
                "cleanup_confirmed": true,
                "request_sha256": request_sha,
                "coverage": plan.coverage(),
                "checks": checks,
                "log_sha256": "f".repeat(64),
            }),
        );
        let phase_evidence = event_stage_evidence("main", &root["checks"], None).unwrap();
        extend(&mut root, phase_evidence);
        let root_bytes = serde_json::to_vec(&root).unwrap();
        let receipt_sha = sha256_hex(&root_bytes);
        let mut observation = expected;
        extend(
            &mut observation,
            json!({
                "provider": "jenkins",
                "job": "forge-native-candidate",
                "result": "SUCCESS",
                "check_receipt_sha256": receipt_sha,
                "cleanup_confirmed": true,
                "checks": checks,
                "log_sha256": root["log_sha256"],
                "result_version": plan.result_version(),
                "coverage": plan.coverage(),
            }),
        );
        let journal = json!({
            "post_started": true,
            "receipt": {"build_number": 53, "queue_id": 17},
            "journal": {
                "build_number": 53,
                "queue_id": 17,
                "parameters": {
                    "FORGE_ACTION_ID": action,
                    "FORGE_WORKFLOW_ID": workflow_id,
                    "FORGE_CANDIDATE_COMMIT": CANDIDATE,
                    "FORGE_CANDIDATE_TREE": TREE,
                    "FORGE_EXPECTED_MAIN": MAIN,
                    "FORGE_GATE_MANIFEST": GATE,
                    "FORGE_CORRELATION_ID": correlation_id,
                },
            },
        });
        let projected: Vec<_> = plan
            .checks
            .iter()
            .enumerate()
            .map(|(index, argv)| {
                json!({
                    "check_id": check_id(argv, index),
                    "command": argv,
                    "status": "passed",
                    "head_sha": CANDIDATE,
                })
            })
            .collect();
        let pass = json!({"checks_passed": true, "cleanup_confirmed": true});
        let review = json!({
            "owner_id": "fixture",
            "project_alias": "homelab",
            "task_id": task_id,
            "attempt_id": attempt_id,
            "review_id": review_id,
            "phase": "local",
            "finish_token": "finished",
            "candidate_commit": CANDIDATE,
            "gate_manifest_sha256": GATE,
            "verification": {
                "checks_passed": true,
                "cleanup_confirmed": true,
                "integration_base": MAIN,
                "checks": projected,
            },
            "finish_receipt": {
                "review_id": review_id,
                "status": "awaiting_review",
                "outcome": {
                    "disposition": "awaiting_review",
                    "candidate_commit": CANDIDATE,
                    "gate_manifest_sha256": GATE,
                    "retry_observation": {"stage_evidence_digest": receipt_sha},
                    "verification": pass,
                },
            },
        });
        let state = config.state_root.join("native-ci");
        let action_dir = state.join("actions").join(&action);
        let reads = vec![
            worker_read(
                state.join("reviews").join(format!("{review_id}.json")),
                json!({"version": VERSION, "action_id": action}),
            ),
            worker_read(action_dir.join("native-binding.json"), binding),
            (
                PassProofRead::RootOwned {
                    path: Path::new("/opt/forge-ci")
                        .join(format!("native-verifier-{}", &helper_sha[..16]))
                        .join("verify-candidate.py"),
                    maximum_bytes: 2 * 1024 * 1024,
                },
                Ok(HELPER.to_vec()),
            ),
            request,
            (
                PassProofRead::RootOwned {
                    path: config.results_root.join(format!("{action}.json")),
                    maximum_bytes: 262144,
                },
                Ok(root_bytes),
            ),
            worker_read(
                action_dir.join("observation.json"),
                json!({"status": "passed", "receipt": observation}),
            ),
            worker_read(action_dir.join("jenkins.json"), journal),
        ];
        Self {
            config,
            review,
            task: json!({
                "owner_id": "fixture",
                "project_alias": "homelab",
                "id": task_id,
                "workflow_id": workflow_id,
                "correlation_id": correlation_id,
            }),
            workflow: json!({
                "owner_id": "fixture",
                "project_alias": "homelab",
                "workflow_id": workflow_id,
            }),
            helper_sha,
            action,
            receipt_sha,
            request_sha,
            checks: checks.len(),
            reads,
        }
    }

    fn change_document(&mut self, index: usize, pointer: &str, replacement: Value) {
        let bytes = self.reads[index].1.as_mut().unwrap();
        let mut document: Value = serde_json::from_slice(bytes).unwrap();
        *document.pointer_mut(pointer).unwrap() = replacement;
        *bytes = serde_json::to_vec(&document).unwrap();
    }

    fn run(&mut self, allowed_reads: usize) -> Result<NativePostfixPassEvidence, WorkError> {
        let script = Rc::new(RefCell::new(self.reads.drain(..allowed_reads).collect()));
        let group =
            register_native_pass_proof_with(self.config.clone(), ScriptedFiles(Rc::clone(&script)))
                .unwrap();
        let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
        let ((), factory) = frozen.into_factories();
        let proof = factory.create().unwrap();
        assert_eq!(script.borrow().len(), allowed_reads);
        let result = proof.acquire(&self.review, &self.task, &self.workflow, &self.helper_sha);
        assert!(script.borrow().is_empty(), "expected reads were skipped");
        result
    }
}

#[test]
fn boot_validates_scope_and_preserves_the_selected_binding() {
    let mut fixture = Fixture::new();
    let mut invalid = fixture.config.clone();
    invalid.results_root = "/proof-test/../results".into();
    assert_eq!(
        register_native_pass_proof(invalid).unwrap_err(),
        BootError::Configuration("Invalid private post-fix pass proof scope".into())
    );

    let group = register_native_pass_proof(fixture.config.clone()).unwrap();
    let pending = Registry::new().register(group).unwrap();
    assert!(pending.contains_binding(NATIVE_PASS_PROOF_BINDING));
    let duplicate = register_native_pass_proof(fixture.config).unwrap();
    let (pending, _, error) = pending.register(duplicate).unwrap_err().into_parts();
    assert_eq!(
        error,
        RegistrationError::DuplicateGroup(NATIVE_PASS_PROOF_GROUP_ID.into())
    );
    let ((), factory) = pending.freeze().unwrap().into_factories();
    let verifier = factory.create().unwrap();
    fixture.task["owner_id"] = json!("another-owner");
    assert_eq!(
        verifier
            .acquire(
                &fixture.review,
                &fixture.task,
                &fixture.workflow,
                &fixture.helper_sha
            )
            .unwrap_err(),
        WorkError::store("Historical CI source scope changed")
    );
}

#[test]
fn matching_evidence_binds_the_actual_submission_and_passed_checks() {
    let mut fixture = Fixture::new();
    let proof = fixture.run(7).unwrap();
    assert_eq!(proof.review_id, Uuid::from_u128(3));
    assert_eq!(proof.task_id, Uuid::from_u128(1));
    assert_eq!(proof.attempt_id, Uuid::from_u128(2));
    assert_eq!(proof.candidate_commit, CANDIDATE);
    assert_eq!(proof.root_receipt_sha256, fixture.receipt_sha);
    assert_eq!(proof.helper_sha256, fixture.helper_sha);
    assert_eq!(proof.proof["action_id"], fixture.action);
    assert_eq!(proof.proof["build_number"], 53);
    assert_eq!(proof.proof["check_count"], fixture.checks);
    assert_eq!(proof.proof["request_sha256"], fixture.request_sha);
    assert_eq!(proof.proof["checks_passed"], true);
    assert_eq!(proof.proof["cleanup_confirmed"], true);
}

#[test]
fn altered_proof_documents_stop_before_reading_more_evidence() {
    for (file, pointer, replacement, message) in [
        (0, "/version", json!("unknown"), "Passed CI index changed"),
        (
            1,
            "/request/candidate_commit",
            json!(MAIN),
            "Passed CI source binding changed",
        ),
        (
            3,
            "/expected_main",
            json!(CANDIDATE),
            "Submitted CI request changed",
        ),
        (
            4,
            "/cleanup_confirmed",
            json!(false),
            "Root CI receipt changed",
        ),
        (
            4,
            "/phase_results",
            json!([]),
            "Protected retry stage changed",
        ),
        (
            5,
            "/receipt/check_receipt_sha256",
            json!("0".repeat(64)),
            "CI observation changed",
        ),
        (
            6,
            "/journal/queue_id",
            json!(100),
            "Actual Jenkins submission proof missing",
        ),
    ] {
        let mut fixture = Fixture::new();
        fixture.change_document(file, pointer, replacement);
        assert_eq!(
            fixture.run(file + 1).unwrap_err(),
            WorkError::store(message)
        );
    }
}

#[test]
fn bad_scope_helper_and_review_projection_fail_closed() {
    let mut fixture = Fixture::new();
    fixture.task["owner_id"] = json!("another-owner");
    assert_eq!(
        fixture.run(0).unwrap_err(),
        WorkError::store("Historical CI source scope changed")
    );

    let mut fixture = Fixture::new();
    fixture.reads[2].1 = Ok(b"changed verifier bytes".to_vec());
    assert_eq!(
        fixture.run(3).unwrap_err(),
        WorkError::store("Selected post-fix helper changed")
    );

    let mut fixture = Fixture::new();
    fixture.reads[2].1 = Err(WorkError::store("Mutable deployment scope"));
    assert_eq!(
        fixture.run(3).unwrap_err(),
        WorkError::store("Mutable deployment scope")
    );

    let mut fixture = Fixture::new();
    fixture.review["verification"]["checks"][0]["head_sha"] = json!(MAIN);
    assert_eq!(
        fixture.run(7).unwrap_err(),
        WorkError::store("Review finish does not bind the passed CI")
    );
}

#[test]
fn protected_reader_enforces_worker_ownership_and_refuses_symlinks() {
    struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let directory = std::env::temp_dir().join(format!("forge-pass-proof-{}", Uuid::new_v4()));
    std::fs::create_dir(&directory).unwrap();
    let scratch = Scratch(directory);
    let proof = scratch.0.join("proof.json");
    let link = scratch.0.join("link.json");
    durable_json(&proof, &json!({"fixture": true}), 0o600).unwrap();
    symlink(&proof, &link).unwrap();
    let reader = ProtectedPassProofFiles;
    let owner_uid = effective_uid();
    assert_eq!(
        serde_json::from_slice::<Value>(
            &reader
                .execute(PassProofRead::WorkerOwned {
                    path: proof.clone(),
                    owner_uid,
                })
                .unwrap()
        )
        .unwrap(),
        json!({"fixture": true})
    );
    assert_eq!(
        reader
            .execute(PassProofRead::WorkerOwned {
                path: proof,
                owner_uid: owner_uid ^ 1,
            })
            .unwrap_err(),
        WorkError::store("Unexpected delivery file owner")
    );
    assert_eq!(
        reader
            .execute(PassProofRead::WorkerOwned {
                path: link,
                owner_uid,
            })
            .unwrap_err(),
        WorkError::store("Unsafe delivery file")
    );
}
