use super::*;
use crate::boot::memory::{MemoryRepoFs, MemoryRepoProcess};

fn sample_checkpoint() -> DeliveryCheckpoint {
    DeliveryCheckpoint {
        version: 1,
        release_id: "release-2026-11-30".into(),
        actor: "lrocha".into(),
        recorded_at: "2026-11-30T21:15:00Z".into(),
        source_branch: "forge/cleanup-consolidation".into(),
        target_branch: "main".into(),
        candidate_commit: "a".repeat(40),
        expected_main: "b".repeat(40),
        cleanup_branches: vec!["forge/cleanup-consolidation".into()],
        deploy: DeployChecklistInput {
            generated_config_path: "src/resources/deploy/mission-control/portal.env".into(),
            verify_config_path_exists: true,
            expected_unauth_http_status: 401,
            restart_services: vec![
                "forge-ide-api.service".into(),
                "forge-ide-web.service".into(),
            ],
            entry_bridge_dependency: Some("forge-entry-bridge.service".into()),
            startup_grace_seconds: 15,
        },
        portal_api_unit: "forge-ide-api.service".into(),
        portal_web_unit: "forge-ide-web.service".into(),
        probe_url: "https://portal.thedevex.com/forge/v1/dispatch".into(),
    }
}

#[test]
fn dry_run_rehearsal_performs_zero_process_calls_and_writes_durable_record() {
    let fs = MemoryRepoFs::new();
    let proc = MemoryRepoProcess::default();
    let cp = sample_checkpoint();
    fs.seed("/repo/checkpoint.json", serde_json::to_vec(&cp).unwrap());
    fs.seed(
        "/repo/src/resources/deploy/mission-control/portal.env",
        b"BIND=127.0.0.1",
    );

    let report = run_release_procedure(
        &fs,
        &proc,
        Path::new("/repo"),
        Path::new("checkpoint.json"),
        Some(Path::new("release-record.json")),
        ReleaseMode::DryRun,
    )
    .unwrap();

    assert_eq!(proc.call_count(), 0);
    assert!(report.succeeded);
    assert_eq!(report.mode, ReleaseMode::DryRun);
    assert_eq!(report.merged_commit, None);
    assert_eq!(
        report.restarts_recorded,
        vec![
            "forge-ide-api.service".to_string(),
            "forge-ide-web.service".to_string(),
            "forge-entry-bridge.service".to_string(),
        ]
    );
    let saved = match fs
        .execute(RepoFsRequest::ReadBytes(
            Path::new("/repo/release-record.json").into(),
        ))
        .unwrap()
    {
        RepoFsResponse::Bytes(b) => b,
        _ => panic!("expected saved report"),
    };
    let parsed: ReleaseProcedureReport = serde_json::from_slice(&saved).unwrap();
    assert_eq!(parsed.checkpoint_sha256, report.checkpoint_sha256);
}

#[test]
fn release_procedure_rejects_bad_checklist_protected_branch_and_stale_main() {
    let mut bad_http = sample_checkpoint();
    bad_http.deploy.expected_unauth_http_status = 403;
    assert!(validate_delivery_checkpoint(&bad_http).is_err());

    let mut bad_grace = sample_checkpoint();
    bad_grace.deploy.startup_grace_seconds = 0;
    assert!(validate_delivery_checkpoint(&bad_grace).is_err());

    let mut protected = sample_checkpoint();
    protected.cleanup_branches = vec!["feature/agy".into()];
    assert!(validate_delivery_checkpoint(&protected).is_err());

    let fs = MemoryRepoFs::new();
    let proc = MemoryRepoProcess::default();
    let cp = sample_checkpoint();
    fs.seed("/repo/cp.json", serde_json::to_vec(&cp).unwrap());
    fs.seed(
        "/repo/src/resources/deploy/mission-control/portal.env",
        b"BIND=127.0.0.1",
    );
    proc.push_response(0, format!("{}\n", "c".repeat(40)).as_bytes(), b"");

    let err = run_release_procedure(
        &fs,
        &proc,
        Path::new("/repo"),
        Path::new("cp.json"),
        None,
        ReleaseMode::Execute,
    )
    .unwrap_err();
    assert!(err.to_string().contains("main head mismatch"));
    assert_eq!(proc.call_count(), 1);
}

#[test]
fn execute_mode_records_merge_cleanup_restarts_and_http_401_probe() {
    let fs = MemoryRepoFs::new();
    let proc = MemoryRepoProcess::default();
    let cp = sample_checkpoint();
    fs.seed("/repo/cp.json", serde_json::to_vec(&cp).unwrap());
    fs.seed(
        "/repo/src/resources/deploy/mission-control/portal.env",
        b"BIND=127.0.0.1",
    );

    let merged_sha = "a".repeat(40);
    proc.push_response(0, format!("{}\n", "b".repeat(40)).as_bytes(), b"");
    proc.push_response(0, b"", b"");
    proc.push_response(0, format!("{merged_sha}\n").as_bytes(), b"");
    proc.push_response(0, b"Deleted branch", b"");
    proc.push_response(0, b"", b"");
    proc.push_response(0, b"", b"");
    proc.push_response(0, b"", b"");
    proc.push_response(0, b"active\n", b"");
    proc.push_response(0, b"401", b"");

    let report = run_release_procedure(
        &fs,
        &proc,
        Path::new("/repo"),
        Path::new("cp.json"),
        Some(Path::new("release.json")),
        ReleaseMode::Execute,
    )
    .unwrap();

    assert!(report.succeeded);
    assert_eq!(report.merged_commit.as_deref(), Some(merged_sha.as_str()));
    assert_eq!(
        report.cleaned_branches,
        vec!["forge/cleanup-consolidation".to_string()]
    );
    assert_eq!(report.restarts_recorded.len(), 3);
    assert_eq!(proc.call_count(), 9);
}
