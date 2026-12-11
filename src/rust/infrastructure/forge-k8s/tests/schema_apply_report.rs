//! Post-commit schema-apply report: a verify timeout names the committed head,
//! drift still fails the apply, and a migrate timeout reports nothing committed.

use forge_clients::fs::{FsConfig, FsService, SystemFsClient};
use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{
    spy_process, ProcessOps, ProcessService, ProcessSpyRecorder, StdinPolicy, TimeoutPolicy,
};
use forge_core::task::Task;
use forge_k8s::config::{K3sConfig, K8sConfig};
use forge_k8s::error::K8sError;
use forge_k8s::k3s::schema_pipeline::{SchemaAction, SchemaOutcome, SchemaTask};
use forge_k8s::port::CliK3sClient;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

fn make_spy_clients(config: &K8sConfig) -> (MemoryProcessClient, ProcessSpyRecorder, CliK3sClient) {
    let mem = MemoryProcessClient::new();
    let rec = ProcessSpyRecorder::new();
    let spy = spy_process(mem.clone(), rec.clone());
    let proc_ops: Arc<dyn ProcessOps> = Arc::new(ProcessService::from_io(spy));
    let k3s = CliK3sClient::new(config.k3s.clone(), proc_ops);
    (mem, rec, k3s)
}

fn assert_no_shell(rec: &ProcessSpyRecorder) {
    for entry in rec.entries() {
        assert_ne!(
            entry.request.argv[0], "sh",
            "no shell allowed: {:?}",
            entry.request.argv
        );
        assert_ne!(
            entry.request.argv[0], "bash",
            "no shell allowed: {:?}",
            entry.request.argv
        );
    }
}

fn schema_sql_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../src/resources/deploy/mission-control/sql")
}

fn bounded_timeout(policy: &TimeoutPolicy) -> Duration {
    match policy {
        TimeoutPolicy::Bounded(limit) => *limit,
        TimeoutPolicy::Unbounded => panic!("schema apply must stay bounded"),
    }
}

fn stdin_sql(policy: &StdinPolicy) -> String {
    match policy {
        StdinPolicy::Bytes(bytes) => String::from_utf8(bytes.clone()).unwrap(),
        other => panic!("expected SQL on stdin, got {other:?}"),
    }
}

fn inlined_sql_files(root: &Path, script: &str) -> u64 {
    fn walk(path: &Path, count: &mut u64) {
        *count += 1;
        let text = std::fs::read_to_string(path)
            .unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
        for line in text.lines() {
            let trimmed = line.trim_start();
            if let Some(include) = trimmed.strip_prefix("\\ir ") {
                let next = path.parent().unwrap_or(Path::new("")).join(include.trim());
                walk(&next, count);
            }
        }
    }
    let mut count = 0;
    walk(&root.join(script), &mut count);
    count
}

fn catalogue_head(root: &Path, held: &[String]) -> u32 {
    std::fs::read_dir(root.join("migrations"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".sql") && !held.iter().any(|held| held == name))
        .map(|name| name.split('_').next().unwrap().parse::<u32>().unwrap())
        .max()
        .unwrap()
}

fn schema_task() -> (
    MemoryProcessClient,
    ProcessSpyRecorder,
    SchemaTask<CliK3sClient>,
) {
    let (process, requests, k3s) = make_spy_clients(&K8sConfig::default());
    let task = SchemaTask::new(
        k3s,
        Arc::new(FsService::from_io(SystemFsClient::new(FsConfig::default()))),
    );
    (process, requests, task)
}

fn apply(
    task: &SchemaTask<CliK3sClient>,
    root: &Path,
) -> Result<forge_k8s::k3s::schema_pipeline::SchemaReport, K8sError> {
    task.run((
        root.to_path_buf(),
        SchemaAction::Apply {
            pod: "postgres16-0".into(),
        },
    ))
}

#[test]
fn schema_verify_budget_uses_the_phase_floor_and_the_inlined_script_allowance() {
    let config = K3sConfig::default();
    assert_eq!(config.command_timeout_secs, 60);
    assert_eq!(config.schema_verify_timeout_secs, 180);
    assert_eq!(config.schema_verify_phase_timeout(1), 180);
    // 56 inlined files was the measured verify.sql catalogue: 56 * 4s = 224s.
    assert_eq!(config.schema_verify_phase_timeout(56), 224);
    assert_eq!(config.schema_verify_phase_timeout(200), 600);
    let mut lowered = config.clone();
    lowered.schema_verify_timeout_secs = 90;
    assert!(lowered.validate().is_ok());
    assert_eq!(lowered.schema_verify_phase_timeout(1), 90);
    assert_eq!(lowered.schema_verify_phase_timeout(56), 224);
    let mut too_high = config.clone();
    too_high.schema_verify_timeout_secs = 601;
    assert!(too_high.validate().is_err());
}

#[test]
fn post_commit_verify_timeout_names_the_committed_head_and_resume_verifies() {
    let (process, requests, task) = schema_task();
    let root = schema_sql_root();
    let preview = task.run((root.clone(), SchemaAction::Check)).unwrap();
    assert_eq!(
        preview.phases,
        [
            "provision",
            "preflight",
            "migrate",
            "verify-schema",
            "verify-runner",
            "verify-behavior",
        ]
    );
    let preview_json = serde_json::to_string(&preview).unwrap();
    assert!(
        !preview_json.contains("committed_version"),
        "check reports omit the committed head"
    );
    let round_trip: forge_k8s::k3s::schema_pipeline::SchemaReport =
        serde_json::from_str(&preview_json).unwrap();
    assert_eq!(round_trip, preview);
    let head = catalogue_head(&root, &preview.held_migrations);
    let verify_schema_scripts = inlined_sql_files(&root, "management/verify.sql");
    let verify_schema_budget =
        K3sConfig::default().schema_verify_phase_timeout(verify_schema_scripts);
    let small_verify_budget = K3sConfig::default().schema_verify_phase_timeout(1);
    assert!(
        verify_schema_budget > 60,
        "inlined scripts={verify_schema_scripts}"
    );
    assert_eq!(small_verify_budget, 180);

    for _ in 0..3 {
        process.push_exit(0, b"", b"");
    }
    process.push_timeout(Duration::from_millis(60_019), true);
    let err = apply(&task, &root).unwrap_err();
    let K8sError::SchemaVerifyIncomplete {
        committed_version,
        phase,
        detail,
    } = &err
    else {
        panic!("expected a committed-but-unverified report, got {err:?}");
    };
    assert_eq!(*committed_version, head);
    assert_eq!(phase, "verify-schema");
    assert!(
        detail.contains("process timed out after 60.019s"),
        "{detail}"
    );
    assert!(detail.contains("cleanup_confirmed=true"), "{detail}");
    let text = err.to_string();
    assert!(
        text.contains(&format!("committed version {head}")),
        "{text}"
    );
    assert!(text.contains("the migration is durable"), "{text}");
    assert_eq!(err.cli_exit_code(), 2);

    let calls = requests.entries();
    assert_eq!(calls.len(), 4);
    let migrate_sql = stdin_sql(&calls[2].request.stdin);
    assert!(
        migrate_sql.contains(&format!("schema_migrations WHERE version={head}"))
            || migrate_sql.contains(&format!("schema_migrations WHERE version = {head}")),
        "re-apply stays a no-op when version {head} is already recorded"
    );
    assert_eq!(
        bounded_timeout(&calls[2].request.timeout),
        Duration::from_secs(60)
    );
    assert_eq!(
        bounded_timeout(&calls[3].request.timeout),
        Duration::from_secs(verify_schema_budget)
    );
    let request_timeout = format!("--request-timeout={verify_schema_budget}s");
    assert!(
        calls[3]
            .request
            .argv
            .iter()
            .any(|arg| arg == &request_timeout),
        "{:?}",
        calls[3].request.argv
    );
    assert!(stdin_sql(&calls[3].request.stdin).contains("BEGIN READ ONLY;"));

    for _ in 0..preview.phases.len() {
        process.push_exit(0, b"", b"");
    }
    let resumed = apply(&task, &root).unwrap();
    assert_eq!(resumed.outcome, SchemaOutcome::Applied);
    assert_eq!(resumed.committed_version, Some(head));
    let calls = requests.entries();
    assert_eq!(calls.len(), 4 + preview.phases.len());
    let resume_migrate = stdin_sql(&calls[6].request.stdin);
    assert!(
        resume_migrate.contains(&format!("version={head}"))
            || resume_migrate.contains(&format!("version = {head}"))
    );
    assert_eq!(
        bounded_timeout(&calls[8].request.timeout),
        Duration::from_secs(small_verify_budget),
        "verify-runner keeps the floor"
    );
    assert_eq!(
        bounded_timeout(&calls[9].request.timeout),
        Duration::from_secs(small_verify_budget),
        "verify-behavior keeps the floor"
    );
    assert_no_shell(&requests);
}

#[test]
fn verify_drift_after_commit_still_fails_and_names_the_version() {
    let (process, _, task) = schema_task();
    let root = schema_sql_root();
    let preview = task.run((root.clone(), SchemaAction::Check)).unwrap();
    let head = catalogue_head(&root, &preview.held_migrations);
    for _ in 0..3 {
        process.push_exit(0, b"", b"");
    }
    process.push_exit(1, b"", b"pin drift\n");
    let err = apply(&task, &root).unwrap_err();
    assert_eq!(err.cli_exit_code(), 1);
    match err {
        K8sError::CommandFailed {
            command,
            exit_code,
            stderr,
        } => {
            assert_eq!(exit_code, 1);
            assert!(command.contains("verify-schema"), "{command}");
            assert!(
                command.contains(&format!("committed version {head}")),
                "{command}"
            );
            assert!(stderr.contains("pin drift"), "{stderr}");
        }
        other => panic!("drift must still fail the apply, got {other:?}"),
    }
}

#[test]
fn migrate_phase_timeout_reports_nothing_committed() {
    let (process, _, task) = schema_task();
    let root = schema_sql_root();
    process.push_exit(0, b"", b"");
    process.push_exit(0, b"", b"");
    process.push_timeout(Duration::from_secs(60), true);
    let err = apply(&task, &root).unwrap_err();
    assert_eq!(err.cli_exit_code(), 1);
    let text = err.to_string();
    assert!(matches!(err, K8sError::Process(_)), "{err:?}");
    assert!(text.contains("schema phase migrate"), "{text}");
    assert!(text.contains("nothing committed"), "{text}");
    assert!(!text.contains("committed version"), "{text}");
}
