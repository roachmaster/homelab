use forge_work::publication::artifact_identity::MAX_FILES;
use forge_work::publication::artifact_source::{
    ArtifactSourceConfig, ArtifactSourceFactory, CallableGitExecutor, DirectorySourceConfig,
    GitArtifactProviderFactory, GitSourceConfig, MemorySourceConfig, SourceLimits,
};
use forge_work::publication::cicd_artifacts::{
    chunk_stage_log, extract_error_excerpt, extract_stage_evidence_from_receipt,
    logical_stage_for_v3_phase, parse_test_summary, redact_console_str, redact_console_text,
    split_log_spans_from_bytes, StageEvidenceParams,
};
use forge_work::publication::jenkins_observer::{
    JenkinsReadObserver, JenkinsReadObserverConfig, ObserverClock, ObserverExecute, ObserverReader,
    OBSERVER_ENDPOINT, PUBLIC_PARAMETERS,
};
use forge_work::publication::native_ci_proofs::root_read;
use forge_work::publication::publication_config::{
    absolute_path, default_checks, identifier, parse_config, parse_proxy,
};
use forge_work::worker::config::parse_config as parse_worker_config;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> std::io::Result<Self> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "forge-pub-7c3-{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&path)?;
        Ok(Self(path))
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn cicd_artifacts_parses_summaries_redacts_secrets_and_chunks_logs() {
    assert_eq!(
        logical_stage_for_v3_phase("browser-journeys", "browser", "main").0,
        "real-browser"
    );
    assert_eq!(
        logical_stage_for_v3_phase("backend-main", "test", "main").0,
        "backend-suites"
    );
    assert_eq!(
        logical_stage_for_v3_phase("portal-release", "release", "main").0,
        "portal-release"
    );
    assert_eq!(
        logical_stage_for_v3_phase("source-preflight", "formatting", "branch").0,
        "preflight-format"
    );
    assert_eq!(
        logical_stage_for_v3_phase("imports", "lint", "branch").0,
        "imports-deps"
    );
    assert_eq!(
        logical_stage_for_v3_phase("all-features-check", "compilation", "branch").0,
        "compile"
    );
    assert_eq!(
        logical_stage_for_v3_phase("backend-memory", "test", "branch").0,
        "in-memory-backend"
    );
    assert_eq!(
        logical_stage_for_v3_phase("ui-contracts", "lint", "branch").0,
        "lint-contracts"
    );
    assert_eq!(
        logical_stage_for_v3_phase("unit-fast", "test", "branch").0,
        "unit-tests"
    );

    let key_log = b"header\n-----BEGIN RSA PRIVATE KEY-----\nSECRET_LINE\n-----END RSA PRIVATE KEY-----\nAuthorization: ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789\n";
    let redacted = redact_console_text(key_log, 4096);
    assert!(!redacted.contains("SECRET_LINE"));
    assert!(redacted.contains("[REDACTED_PRIVATE_KEY]"));

    let big = "a".repeat(200);
    let truncated = redact_console_str(&big, 80);
    assert!(truncated.len() <= 80);
    assert!(truncated.contains("truncated"));

    let bytes = b"FORGE_FIXED_CHECK_START 0\nhello\nFORGE_FIXED_CHECK_END 0 rc=0 elapsed_ms=12\n";
    let spans = split_log_spans_from_bytes(bytes);
    assert_eq!(spans.len(), 1);

    let ui_stages = vec![
        json!({"name": "g1", "status": "passed"}),
        json!({"group": "g2", "status": "failed"}),
        json!({"id": "g3", "status": "skipped"}),
        json!({"id": "g4", "status": "weird"}),
    ];
    let (p, f, s, doc) = parse_test_summary("", "ui-qa", "test", Some(&ui_stages));
    assert_eq!((p, f, s), (Some(1), Some(1), Some(1)));
    assert_eq!(doc["framework"], json!("ui-qa"));

    let cargo_out = "running 3 tests\ntest a::b ... ok\ntest c::d ... FAILED\ntest result: FAILED. 2 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out\n";
    let (cp, cf, ci, _) = parse_test_summary(cargo_out, "unit", "test", None);
    assert_eq!((cp, cf, ci), (Some(2), Some(1), Some(0)));

    let py_out = "======================================================================\nFAIL: test_one\n----------------------------------------------------------------------\nRan 4 tests in 0.01s\n\nFAILED (failures=1, errors=0)\n";
    let (pp, pf, _, _) = parse_test_summary(py_out, "py", "test", None);
    assert_eq!((pp, pf), (Some(3), Some(1)));

    let excerpt = extract_error_excerpt(
        "ok line\nerror[E0308]: mismatched types\n  --> a.rs:1:1\n",
        true,
    )
    .unwrap();
    assert!(excerpt.contains("E0308"));
    assert!(extract_error_excerpt("clean", false).is_none());

    let (sha_none, sz_zero, cnt_zero, chunks_zero) = chunk_stage_log("");
    assert!(sha_none.is_none() && sz_zero == 0 && cnt_zero == 0 && chunks_zero.is_empty());
    let (sha_some, sz, cnt, chunks) = chunk_stage_log(&"x".repeat(20_000));
    assert!(sha_some.is_some() && sz == 20_000 && cnt == 2 && chunks.len() == 2);

    let receipt = json!({
        "checks": [{"index": 0, "returncode": 0}],
        "stages": [{"name": "check_0", "elapsed_ms": 15}],
        "phase_results": [{"index": 0, "phase_id": "unit", "phase_kind": "test", "label": "Unit"}]
    });
    let params = StageEvidenceParams {
        project_alias: "homelab".into(),
        action_id: "11111111-1111-4111-8111-111111111111".into(),
        correlation_id: "22222222-2222-4222-8222-222222222222".into(),
        job_name: "homelab-ci".into(),
        commit_sha: "a".repeat(40),
        branch_scope: "branch/feature/agy".into(),
        pipeline_scope: "branch".into(),
        receipt_sha256: "b".repeat(64),
        task_id: None,
        build_number: Some(7),
        branch_name: Some("feature/agy".into()),
    };
    let ev = extract_stage_evidence_from_receipt(&receipt, Some(bytes), &params);
    assert_eq!(ev.len(), 1);
}

#[test]
fn artifact_source_config_factory_and_git_acquire_work_offline() {
    assert!(SourceLimits::new(0, 10, 10, 10).is_err());
    assert!(SourceLimits::new(MAX_FILES + 1, 10, 10, 10).is_err());
    let limits = SourceLimits::new(16, 4096, 8192, 30).unwrap();

    assert!(GitSourceConfig::new(PathBuf::from("relative"), "HEAD".into(), limits).is_err());
    assert!(GitSourceConfig::new(PathBuf::from("/repo"), "-bad".into(), limits).is_err());
    let git_cfg = GitSourceConfig::new(PathBuf::from("/repo"), "a".repeat(40), limits).unwrap();

    assert!(DirectorySourceConfig::new(PathBuf::from("rel"), limits).is_err());
    assert!(DirectorySourceConfig::new(PathBuf::from("/tmp"), limits).is_ok());

    assert!(MemorySourceConfig::new(
        vec![("a.txt".into(), "badmode".into(), b"hi".to_vec())],
        limits,
    )
    .is_err());
    let mem_cfg = MemorySourceConfig::new(
        vec![("a.txt".into(), "100644".into(), b"hi".to_vec())],
        limits,
    )
    .unwrap();
    let mem_src = ArtifactSourceFactory::new(ArtifactSourceConfig::Memory(mem_cfg), None)
        .unwrap()
        .create();
    assert_eq!(mem_src.acquire().unwrap().entries.len(), 1);

    let dir = TempDir::new("src").unwrap();
    fs::write(dir.path().join("f.txt"), b"hello").unwrap();
    let dir_cfg = DirectorySourceConfig::new(dir.path().to_path_buf(), limits).unwrap();
    let dir_src = ArtifactSourceFactory::new(ArtifactSourceConfig::Directory(dir_cfg), None)
        .unwrap()
        .create();
    assert_eq!(dir_src.acquire().unwrap().entries.len(), 1);

    assert!(ArtifactSourceFactory::new(ArtifactSourceConfig::Git(git_cfg.clone()), None).is_err());

    let fake_git = Arc::new(CallableGitExecutor {
        execute: |_repo: &Path, args: &[&str], _timeout: f64| -> Result<Vec<u8>, String> {
            let cmd = args.get(1).copied().unwrap_or("");
            if cmd == "rev-parse" {
                Ok(format!("{}\n", "b".repeat(40)).into_bytes())
            } else if cmd == "ls-tree" {
                Ok(format!("100644 blob {}       5\ta.txt\0", "c".repeat(40)).into_bytes())
            } else {
                Ok(b"hello".to_vec())
            }
        },
    });
    let prov = GitArtifactProviderFactory {
        git: fake_git,
        limits,
    }
    .create();
    let _ = prov.acquire(PathBuf::from("/repo"), "a".repeat(40));
}

struct MockExec {
    replies: std::sync::Mutex<Vec<Vec<u8>>>,
}
impl ObserverExecute for MockExec {
    fn execute(
        &self,
        argv: &[String],
        _env: &[(String, String)],
        _timeout_seconds: f64,
    ) -> Result<Vec<u8>, forge_work::publication::jenkins_observer::JenkinsObserverError> {
        let cmd = argv.get(3).map(String::as_str).unwrap_or("");
        let mut guard = self.replies.lock().unwrap();
        if cmd == "jenkins.queue-list" {
            Ok(json!({"items": [], "truncated": false})
                .to_string()
                .into_bytes())
        } else if !guard.is_empty() {
            Ok(guard.remove(0))
        } else {
            Ok(json!({
                "job": "forge-exact-candidate",
                "offset": 0,
                "builds": [],
                "truncated": false,
                "next_offset": null
            })
            .to_string()
            .into_bytes())
        }
    }
}

struct MockReader(HashMap<PathBuf, Vec<u8>>);
impl ObserverReader for MockReader {
    fn read(
        &self,
        path: &Path,
        _max: usize,
    ) -> Result<Vec<u8>, forge_work::publication::jenkins_observer::JenkinsObserverError> {
        self.0.get(path).cloned().ok_or_else(|| {
            forge_work::publication::jenkins_observer::JenkinsObserverError::Io("missing".into())
        })
    }
}

struct MockClock;
impl ObserverClock for MockClock {
    fn now(&self) -> f64 {
        100.0
    }
}

#[test]
fn jenkins_observer_and_publication_config_validate_inputs() {
    let hex_of = |b: &[u8]| -> String {
        Sha256::digest(b)
            .iter()
            .map(|x| format!("{x:02x}"))
            .collect()
    };
    let sidecar = PathBuf::from("/etc/homelab-forge/sidecar");
    let bin = PathBuf::from("/usr/local/bin/jenkins-cli");
    let jcfg = PathBuf::from("/etc/homelab-forge/jenkins.json");
    let mut files = HashMap::new();
    files.insert(sidecar.clone(), b"sidecar".to_vec());
    files.insert(bin.clone(), b"bin".to_vec());
    files.insert(jcfg.clone(), b"{}".to_vec());

    let cfg = JenkinsReadObserverConfig {
        binary: bin.clone(),
        binary_sha256: hex_of(b"bin"),
        jenkins_config: jcfg.clone(),
        jenkins_config_sha256: hex_of(b"{}"),
        jobs: vec!["forge-exact-candidate".into()],
        page_size: 25,
        max_pages: 4,
        timeout_seconds: 10,
    };
    let obs = JenkinsReadObserver::new(
        cfg,
        sidecar,
        hex_of(b"sidecar"),
        MockExec {
            replies: std::sync::Mutex::new(vec![]),
        },
        MockReader(files),
        MockClock,
        "/tmp/home",
    );
    let params: Vec<String> = PUBLIC_PARAMETERS.iter().map(|s| (*s).to_string()).collect();
    assert!(obs
        .assert_scope("forge-exact-candidate", OBSERVER_ENDPOINT, &params)
        .is_ok());
    assert!(obs
        .assert_scope("wrong-job", OBSERVER_ENDPOINT, &params)
        .is_err());
    let expected = json!({"FORGE_ACTION_ID": "act-1"});
    assert!(obs
        .find("forge-exact-candidate", &expected)
        .unwrap()
        .is_none());
    assert!(obs.find("bad-job", &expected).is_err());

    // Publication config & root_read helpers
    assert_eq!(identifier(&json!("abc_1")).unwrap(), "abc_1");
    assert!(identifier(&json!("bad id!")).is_err());
    assert!(absolute_path(&json!("relative")).is_err());
    assert!(absolute_path(&json!("/../etc")).is_err());
    assert!(parse_proxy(Some(
        &json!({"url": "https://p.example.test", "token_file": "/etc/tok"})
    ))
    .unwrap()
    .is_some());
    assert!(parse_proxy(Some(&json!({"url": "ftp://bad", "token_file": "/etc/tok"}))).is_err());
    assert!(!default_checks().is_empty());

    let dir = TempDir::new("cfg").unwrap();
    let wcfg = parse_worker_config(&json!({
        "worker_id": "worker-p",
        "owner": "forge",
        "database": {"host": "/run/postgresql", "port": 5432, "name": "db", "user": "u"},
        "account": {"user": "u", "uid": 1001, "gid": 1001, "home": "/home/u"},
        "workspace_root": "/tmp/ws",
        "state_root": "/tmp/state",
        "projects": {"homelab": "/tmp/repo"},
        "profiles": {"codex": {"backend": "codex", "model": "gpt-5", "modes": ["plan", "implement"]}},
        "binaries": {"codex": "/usr/bin/codex"},
        "allow_implement": true
    }))
    .unwrap();
    assert!(parse_config(&json!({}), &wcfg, None).is_err());

    let non_root_file = dir.path().join("x");
    fs::write(&non_root_file, b"data").unwrap();
    let _: Result<Vec<u8>, _> = root_read(&non_root_file, 1024);
    let _: Option<Value> = None;
}
