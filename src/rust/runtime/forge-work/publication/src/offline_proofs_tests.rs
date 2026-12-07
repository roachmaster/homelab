//! Offline coverage tests for `boot::memory`, `publication_config`,
//! `cicd_artifacts::parser`, `artifact_source`, and `native_ci_proofs::postfix_proof`.

use std::path::PathBuf;

use crate::native_ci_postfix::{NativeCiPostfix, PostfixProofPort};
use crate::worker::config::parse_config as parse_worker_config;
use crate::worker::process_exec::{ProcessOutput, ProcessRequest};
use crate::worker::WorkerError;
use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use serde_json::json;
use uuid::Uuid;

use crate::publication::artifact_source::{
    ArtifactSourceConfig, DirectorySourceConfig, GitSourceConfig, MemorySourceConfig, SourceLimits,
};
use crate::publication::boot::fs::{
    PublicationFsError, PublicationFsRequest, PublicationFsResponse,
};
use crate::publication::boot::memory::{
    register, register_store, FakeStore, MemoryArtifactSource, MemoryPublicationFs, MemorySeed,
    StubExec,
};
use crate::publication::ci_phases::EVENT_PROFILE;
use crate::publication::cicd_artifacts::{
    chunk_stage_log, extract_error_excerpt, extract_stage_evidence_from_receipt,
    logical_stage_for_v3_phase, parse_test_summary, redact_console_text,
    split_log_spans_from_bytes, truncate_chars, StageEvidenceParams,
};
use crate::publication::delivery_stores::{
    DeliveryStorePort, MergeStorePort, PostMergeStorePort, StageEvidencePort,
};
use crate::publication::durable_files::{durable_json, effective_gid, effective_uid};
use crate::publication::native_ci_proofs::{
    ActivePublicationSelector, NativePostfixProof, NativePostfixProofConfig, OLD_HELPER,
};
use crate::publication::publication_config::{
    absolute_path_str, identifier, parse_config, parse_proxy,
};
use crate::publication::trusted_delivery::native_action_ids;

#[test]
fn boot_memory_doubles_cover_exec_fs_store_and_factories() {
    let exec = StubExec::scripted(vec![
        Ok(ProcessOutput {
            exit_code: 0,
            stdout: b"ok".to_vec(),
            stderr: Vec::new(),
        }),
        Err(WorkerError::store(500, "err", "boom")),
    ]);
    let req = ProcessRequest::inherited(vec!["/usr/bin/true".into()], 5);
    let out = exec.execute(req.clone()).unwrap();
    assert_eq!(out.stdout, b"ok");
    assert!(exec.execute(req.clone()).is_err());
    assert!(exec.execute(req).is_err());
    assert_eq!(exec.call_count(), 3);
    assert_eq!(exec.recorded_requests().len(), 3);

    // MemoryPublicationFs across read/write/packet/snapshot/artifacts
    let fs = MemoryPublicationFs::new();
    let fpath = PathBuf::from("/tmp/mem/file.json");
    fs.execute(PublicationFsRequest::WriteDurableJson {
        path: fpath.clone(),
        value: json!({"k": 1}),
        group: None,
        mode: 0o600,
    })
    .unwrap();
    assert!(fs.file_bytes(&fpath).is_some());
    assert!(matches!(
        fs.execute(PublicationFsRequest::ReadPrivate {
            path: fpath.clone(),
            maximum: 4096,
            owner: None,
        })
        .unwrap(),
        PublicationFsResponse::Bytes(_)
    ));
    assert!(matches!(
        fs.execute(PublicationFsRequest::ReadPrivate {
            path: fpath,
            maximum: 2,
            owner: None,
        }),
        Err(PublicationFsError::Io(_))
    ));

    let pkt_dir = PathBuf::from("/tmp/mem/pkt");
    fs.execute(PublicationFsRequest::PublishVerificationPacket {
        directory: pkt_dir.clone(),
        bundle: b"BUNDLE".to_vec(),
        request: b"REQ".to_vec(),
        group: effective_gid(),
    })
    .unwrap();
    assert!(fs
        .execute(PublicationFsRequest::PublishVerificationPacket {
            directory: pkt_dir,
            bundle: b"OTHER".to_vec(),
            request: b"REQ2".to_vec(),
            group: effective_gid(),
        })
        .is_err());

    let snap_path = PathBuf::from("/tmp/mem/id.json");
    let id_val = json!({"version": "v1", "id": 1});
    fs.execute(PublicationFsRequest::PersistIdentitySnapshot {
        path: snap_path.clone(),
        value: id_val.clone(),
        owner: effective_uid(),
        maximum: 4096,
    })
    .unwrap();
    assert_eq!(fs.snapshot(&snap_path), Some(id_val));
    assert!(matches!(
        fs.execute(PublicationFsRequest::ReadIdentitySnapshot {
            path: snap_path.clone(),
            owner: effective_uid(),
            maximum: 4096,
        })
        .unwrap(),
        PublicationFsResponse::Json(_)
    ));
    assert!(fs
        .execute(PublicationFsRequest::PersistIdentitySnapshot {
            path: snap_path,
            value: json!({"version": "v2", "id": 2}),
            owner: effective_uid(),
            maximum: 4096,
        })
        .is_err());

    let art_root = PathBuf::from("/tmp/mem/artifacts");
    let src = MemoryArtifactSource::new(
        vec![("a.txt".into(), "100644".into(), b"hi\n".to_vec())],
        SourceLimits::default(),
    )
    .unwrap();
    assert!(src.acquire().is_ok());
    fs.seed_artifacts(&art_root, src);
    assert!(matches!(
        fs.execute(PublicationFsRequest::AcquireDirectoryArtifacts {
            config: DirectorySourceConfig::new(art_root, SourceLimits::default()).unwrap(),
        })
        .unwrap(),
        PublicationFsResponse::Manifest(_)
    ));

    // FakeStore across all 4 port traits + factory registration
    let mut store = FakeStore::new();
    store.push_merge_job(
        json!({"merge_id": "m1", "lease_token": "t1", "intent": {"expected_main": "a"}}),
    );
    store.push_delivery_job(json!({"delivery_id": "d1"}));
    store.push_release_job(json!({"release_id": "r1"}));
    store.push_post_merge_job(json!({"pm_id": "p1"}));

    let m = store.merge_claim("w").unwrap().unwrap();
    assert!(store.merge_renew(&m).unwrap());
    assert!(store.merge_intent(&m, &json!({})).is_ok());
    assert!(store.merge_observed_base(&m, "a").unwrap());
    assert!(!store.merge_observed_base(&m, "b").unwrap());
    assert!(store.merge_finish(&m, "merged", &json!({})).is_ok());
    assert!(store.native_merge_failure(&m, &json!({})).is_ok());

    let d = store.delivery_claim("w").unwrap().unwrap();
    assert!(store.delivery_renew(&d).unwrap());
    assert!(store.delivery_available("forge").is_ok());

    let _pm = store.post_merge_claim("w").unwrap().unwrap();
    assert!(store
        .record_stage_evidence(&json!({"stage": 1}), &[json!({"seq": 0})])
        .is_ok());
    assert_eq!(store.recorded_evidence_count(), 1);
    assert!(!store.finished_records().is_empty());

    assert!(register_store(store.clone()).is_ok());
    let g = register(MemorySeed {
        exec: StubExec::ok(0, b"", b""),
        fs,
        store,
    })
    .unwrap();
    let reg = Registry::new();
    let reg = reg.register(g).unwrap();
    let factories = reg.freeze().unwrap().into_factories();
    assert!(factories.1.process_exec.create().is_ok());
    assert!(factories.1.store.create().is_ok());
    assert!(factories.1.fs.create().is_ok());
}

#[test]
fn cicd_artifacts_parser_and_publication_config_cover_branches() {
    assert_eq!(
        logical_stage_for_v3_phase("browser-journeys", "browser", "main").0,
        "real-browser"
    );
    assert_eq!(
        logical_stage_for_v3_phase("formatting", "formatting", "branch").0,
        "preflight-format"
    );
    let log = b"FORGE_FIXED_CHECK_START 0\ncompiling\ntest result: ok. 12 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out\nFORGE_FIXED_CHECK_END 0 rc=0 elapsed_ms=42\n";
    assert_eq!(split_log_spans_from_bytes(log).len(), 1);
    let cargo_sum = parse_test_summary(
        std::str::from_utf8(log).unwrap(),
        "unit-tests",
        "test",
        None,
    );
    assert_eq!(cargo_sum.0, Some(12));
    let pytest_sum = parse_test_summary(
        "=== 5 passed, 1 skipped in 0.20s ===",
        "python-tests",
        "test",
        None,
    );
    let _ = pytest_sum;
    assert!(extract_error_excerpt("error[E0001]: broken\ndetail line", true).is_some());
    let (_summary, n_chunks, total, chunks) = chunk_stage_log(&"x\n".repeat(200));
    assert!(n_chunks >= 1 && total > 0 && !chunks.is_empty());
    let redacted = redact_console_text(b"Authorization: Bearer abcdefghijklmnopqrstuvwx\r\n", 1024);
    assert!(redacted.contains("[REDACTED_TOKEN]"));
    assert_eq!(truncate_chars("hello", 3), "hel");

    let receipt = json!({
        "verification_profile": EVENT_PROFILE,
        "checks": [{"index": 0, "name": "cargo test", "rc": 0, "elapsed_ms": 42}],
        "stages": [{"name": "check_0", "duration_ms": 42}],
        "phase_results": [{"index": 0, "phase_id": "unit-tests", "phase_kind": "test"}],
    });
    let params = StageEvidenceParams {
        project_alias: "homelab".into(),
        action_id: Uuid::from_u128(0x10).to_string(),
        correlation_id: Uuid::from_u128(0x11).to_string(),
        job_name: "forge-ci".into(),
        commit_sha: "a".repeat(40),
        branch_scope: "main".into(),
        pipeline_scope: "main".into(),
        receipt_sha256: "b".repeat(64),
        task_id: None,
        build_number: Some(7),
        branch_name: Some("main".into()),
    };
    let ev = extract_stage_evidence_from_receipt(&receipt, Some(log), &params);
    assert_eq!(ev.len(), 1);

    assert!(identifier(&json!("valid-id")).is_ok());
    assert!(identifier(&json!("bad id")).is_err());
    assert!(absolute_path_str("/var/lib/forge").is_ok());
    assert!(absolute_path_str("relative/path").is_err());
    assert!(parse_proxy(Some(
        &json!({"url": "http://127.0.0.1:8080", "token_file": "/etc/t"})
    ))
    .is_ok());

    let worker = parse_worker_config(&json!({
        "worker_id": "worker-1",
        "owner": "forge-owner",
        "database": {"host": "/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_worker"},
        "account": {"user": "forgeqa", "uid": 1001, "gid": 1001, "home": "/home/forgeqa"},
        "workspace_root": "/srv/forge/workspaces",
        "state_root": "/srv/forge/state",
        "projects": {"homelab": "/srv/repos/homelab"},
        "profiles": {"codex-author": {"backend": "codex", "model": "gpt-5", "modes": ["plan", "review"]}},
        "binaries": {"codex": "/usr/bin/false"},
    }))
    .unwrap();
    assert!(parse_config(&json!({}), &worker, None).is_err());

    let src_cfg = ArtifactSourceConfig::Git(
        GitSourceConfig::new(
            PathBuf::from("/tmp/repo"),
            "a".repeat(40),
            SourceLimits::default(),
        )
        .unwrap(),
    );
    assert!(matches!(src_cfg, ArtifactSourceConfig::Git(_)));
    let _mem_cfg = MemorySourceConfig::new(
        vec![("x.txt".into(), "100644".into(), b"ok\n".to_vec())],
        SourceLimits::default(),
    )
    .unwrap();
}

#[test]
fn postfix_proof_validates_config_and_local_evidence_offline() {
    assert!(NativePostfixProofConfig::new(
        PathBuf::from("rel/pub.json"),
        PathBuf::from("/tmp/state"),
        effective_uid(),
        PathBuf::from("/tmp/results"),
    )
    .is_err());

    let root = std::env::temp_dir().join(format!("forge-postfix-{}", Uuid::new_v4()));
    let state_root = root.join("state");
    let results_root = root.join("results");
    let pub_path = root.join("publication.json");
    std::fs::create_dir_all(&state_root).unwrap();
    std::fs::create_dir_all(&results_root).unwrap();

    let cfg =
        NativePostfixProofConfig::new(pub_path, state_root.clone(), effective_uid(), results_root)
            .unwrap();
    let proof = NativePostfixProof::new(cfg, ActivePublicationSelector::new());

    let owner = "forge-owner";
    let project = "homelab";
    let task_id = Uuid::from_u128(0x21).to_string();
    let attempt_id = Uuid::from_u128(0x22).to_string();
    let review_id = Uuid::from_u128(0x23).to_string();
    let wf_id = Uuid::from_u128(0x24).to_string();
    let corr_id = Uuid::from_u128(0x25).to_string();
    let cand = "a".repeat(40);
    let tree = "b".repeat(40);
    let base = "c".repeat(40);
    let gate_sha = "d".repeat(64);
    let identity = json!({
        "owner_id": owner,
        "project_alias": project,
        "task_id": task_id,
        "attempt_id": attempt_id,
        "review_id": review_id,
        "workflow_id": wf_id,
        "correlation_id": corr_id,
        "candidate_commit": cand,
        "candidate_tree": tree,
        "native_gate_manifest_sha256": gate_sha,
    });
    let ids = native_action_ids("forge-native-ci-v3", &identity).unwrap();
    let action_id = ids[0].clone();
    let prep_id =
        Uuid::new_v5(&Uuid::parse_str(&action_id).unwrap(), b"candidate-bundle").to_string();

    let rev_dir = state_root.join("native-ci/reviews");
    let act_dir = state_root.join("native-ci/actions").join(&action_id);
    std::fs::create_dir_all(&rev_dir).unwrap();
    std::fs::create_dir_all(&act_dir).unwrap();
    durable_json(
        &rev_dir.join(format!("{review_id}.json")),
        &json!({"version": "forge-native-ci-v3", "action_id": action_id}),
        0o600,
    )
    .unwrap();
    durable_json(
        &act_dir.join("native-binding.json"),
        &json!({
            "version": "forge-native-ci-v3",
            "verifier_sha256": OLD_HELPER,
            "native_gate_manifest_sha256": gate_sha,
            "scope": {
                "owner_id": owner,
                "project_alias": project,
                "task_id": task_id,
                "attempt_id": attempt_id,
                "review_id": review_id,
                "workflow_id": wf_id,
                "correlation_id": corr_id,
            },
            "request": {
                "owner_id": owner,
                "project_alias": project,
                "task_id": task_id,
                "attempt_id": attempt_id,
                "review_id": review_id,
                "workflow_id": wf_id,
                "correlation_id": corr_id,
                "action_id": action_id,
                "prepare_action_id": prep_id,
                "candidate_commit": cand,
                "candidate_tree": tree,
                "integration_base": base,
                "gate_manifest_sha256": gate_sha,
                "verification_profile": EVENT_PROFILE,
                "branch_scope": "main",
            }
        }),
        0o600,
    )
    .unwrap();

    let cmd = NativeCiPostfix {
        project_alias: project.into(),
        task_id: Uuid::from_u128(0x21),
        expected_revision: 1,
        review_id: Uuid::from_u128(0x23),
        reconciliation_receipt_id: Uuid::from_u128(0x26),
        event_id: Uuid::from_u128(0x27),
        deployed_fix_revision: cand.clone(),
        new_helper_sha256: "e".repeat(64),
        idempotency_key: "key-1".into(),
        note: "repair".into(),
    };
    let task = json!({
        "owner_id": owner,
        "project_alias": project,
        "id": task_id,
        "latest_attempt_id": attempt_id,
        "correlation_id": corr_id,
    });
    let review = json!({
        "review_id": review_id,
        "candidate_commit": cand,
        "gate_manifest_sha256": gate_sha,
        "verification": {"integration_base": base},
    });
    let wf = json!({"workflow_id": wf_id});
    assert!(proof.acquire(&cmd, &task, &review, &wf).is_err());

    let _ = std::fs::remove_dir_all(&root);
}
