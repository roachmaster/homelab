use super::*;
use crate::publication::publication::tests::{config, job};
use crate::worker::error::WorkerError;
use crate::worker::types::StopProof;
use forge_clients::process::{MemoryProcessSession, ProcessError};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

const SUPERVISOR: &str = "/fixture/isolated-check-supervisor";
const BROWSER: &str = "src/rust/applications/forge-portal-web/tests/browser";

struct CheckInvocation {
    argv: Vec<String>,
    cwd: PathBuf,
    repository: PathBuf,
    base_revision: String,
    readonly_files: Vec<PathBuf>,
}

#[derive(Default)]
struct Observations {
    argv: Vec<(String, CheckInvocation)>,
    stopped: Vec<String>,
}

struct Supervisor {
    observations: Arc<Mutex<Observations>>,
    stopped: bool,
}

impl SupervisorPort for Supervisor {
    fn enforces_coding_sandbox(&self) -> bool {
        true
    }

    fn argv(&mut self, lease: &Lease, invocation: &Invocation) -> Result<Vec<String>, WorkerError> {
        self.observations.lock().unwrap().argv.push((
            lease.unit_name.clone(),
            CheckInvocation {
                argv: invocation.argv.clone(),
                cwd: invocation.cwd.clone(),
                repository: invocation.workspace.repository.clone(),
                base_revision: invocation.workspace.base_revision.clone(),
                readonly_files: invocation.readonly_files.clone(),
            },
        ));
        Ok(vec![SUPERVISOR.to_string()])
    }

    fn proof(&mut self, _unit_name: &str) -> Result<StopProof, WorkerError> {
        panic!("expected an active stop and its witness")
    }

    fn stop(&mut self, unit_name: &str) -> Result<StopProof, WorkerError> {
        self.observations
            .lock()
            .unwrap()
            .stopped
            .push(unit_name.to_string());
        Ok(StopProof {
            unit_name: unit_name.to_string(),
            scope_stopped: self.stopped,
            source: "fixture".to_string(),
            checked_at: "2026-12-03T12:00:00Z".to_string(),
        })
    }
}

fn companion(directory: &Path, name: &str) -> std::io::Result<PathBuf> {
    assert_eq!(name, attempt_helper::CHECKS);
    let path = directory.join(name);
    let mut file = exclusive_output(&path)?;
    file.write_all(b"test-only companion bytes, never executed")?;
    file.set_permissions(std::fs::Permissions::from_mode(0o555))?;
    Ok(path)
}

struct Fixture {
    root: PathBuf,
    repository: PathBuf,
    project: PathBuf,
    job: Value,
    runner: IsolatedCheckRunner,
    process: MemoryProcessSession,
    observations: Arc<Mutex<Observations>>,
}

impl Fixture {
    fn new(stopped: bool) -> Self {
        let root = std::env::temp_dir().join(format!("forge-check-runner-{}", Uuid::new_v4()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&root)
            .unwrap();
        let repository = root.join("repository");
        std::fs::create_dir(&repository).unwrap();
        let project = root.join("canonical");
        std::fs::create_dir(&project).unwrap();
        let mut config = config();
        config.worker.projects = vec![("homelab".to_string(), project.clone())];
        config.checks = vec![
            vec!["/usr/bin/make".to_string(), "ci".to_string()],
            vec!["/usr/bin/cargo".to_string(), "test".to_string()],
            vec!["/usr/bin/make".to_string(), "smoke".to_string()],
        ];
        let observations = Arc::new(Mutex::new(Observations::default()));
        let runner = IsolatedCheckRunner::new(
            config,
            Box::new(Supervisor {
                observations: observations.clone(),
                stopped,
            }),
        );
        Self {
            root,
            repository,
            project,
            job: job(),
            runner,
            process: MemoryProcessSession::new(),
            observations,
        }
    }

    fn token(&self) -> &str {
        self.job["lease_token"].as_str().unwrap()
    }

    fn unit(&self) -> String {
        unit_name(self.job["publication_id"].as_str().unwrap()).unwrap()
    }

    fn scratch(&self) -> PathBuf {
        self.root.join(format!("checks-{}", self.token()))
    }

    fn receipt_path(&self) -> PathBuf {
        self.root.join(format!("checks-{}.json", self.token()))
    }

    fn receipt(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.receipt_path()).unwrap()).unwrap()
    }

    fn run(&mut self, stopped: bool) -> Result<VerificationReport, VerificationFailure> {
        self.runner.run_inner_with(
            &self.job,
            &self.repository,
            &AtomicBool::new(stopped),
            &self.process,
            companion,
        )
    }

    fn script(&self, out: &[u8], err: &[u8], status: ExitStatus) {
        let split = out.len() / 2;
        self.process.push_session(
            vec![
                (
                    StreamKind::Stdout,
                    StreamEvent::Chunk(out[..split].to_vec()),
                ),
                (
                    StreamKind::Stdout,
                    StreamEvent::Chunk(out[split..].to_vec()),
                ),
                (StreamKind::Stdout, StreamEvent::Eof),
                (StreamKind::Stderr, StreamEvent::Chunk(err.to_vec())),
                (StreamKind::Stderr, StreamEvent::Eof),
            ],
            status,
        );
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn fixed_checks_bind_sandbox_arguments_log_and_protected_receipt() {
    let mut fixture = Fixture::new(true);
    let out = b"FORGE_CHECK_START 0\nFORGE_VERIFIER_TOOLCHAIN rustc fixture\n";
    let err = b"FORGE_CHECK_START 2\nlast check finished\n";
    fixture.script(out, err, ExitStatus::Exited(0));
    let report = fixture.run(false).unwrap();

    assert!(report.checks_passed);
    assert!(report.cleanup_confirmed);
    assert_eq!(report.code, "checks_passed");
    assert_eq!(report.toolchain, "rustc fixture");
    assert_eq!(report.checks.len(), 3);
    assert!(report
        .checks
        .iter()
        .all(|check| check["status"] == "passed"));
    let output = [out.as_slice(), err.as_slice()].concat();
    assert_eq!(
        report.evidence_digest,
        format!("{:x}", Sha256::digest(&output))
    );
    let log = fixture.scratch().join("checks.log");
    assert_eq!(std::fs::read(&log).unwrap(), output);
    assert_eq!(mode(&log), 0o600);
    assert_eq!(mode(&fixture.receipt_path()), 0o600);
    let receipt = fixture.receipt();
    assert_eq!(receipt["publication_id"], fixture.job["publication_id"]);
    assert_eq!(receipt["commands"], json!(fixture.runner.config.checks));
    assert_eq!(receipt["verification"], report.to_dict());

    let recorded = fixture.process.recorded_spawns();
    assert_eq!(recorded.len(), 1);
    let request = &recorded[0];
    assert_eq!(request.argv, [SUPERVISOR]);
    assert_eq!(
        request.env,
        EnvPolicy::Cleared {
            retain: Vec::new(),
            set: BTreeMap::from([
                ("PATH".to_string(), "/usr/bin:/bin".to_string()),
                ("LANG".to_string(), "C.UTF-8".to_string()),
            ]),
        }
    );
    assert!(!request.piped_stdin);
    assert!(request.cwd.is_none());
    let observations = fixture.observations.lock().unwrap();
    assert_eq!(observations.stopped, [fixture.unit()]);
    assert_eq!(observations.argv.len(), 1);
    let (unit, invocation) = &observations.argv[0];
    assert_eq!(unit, &fixture.unit());
    assert_eq!(invocation.cwd, fixture.repository);
    assert_eq!(invocation.repository, fixture.project);
    assert_eq!(
        invocation.base_revision,
        fixture.job["base_revision"].as_str().unwrap()
    );
    assert_eq!(
        invocation.argv,
        [format!("{CHILD_STATE}/{}", attempt_helper::CHECKS)]
    );
    assert_eq!(invocation.readonly_files.len(), 2);
    assert_eq!(mode(&invocation.readonly_files[0]), 0o555);
    assert_eq!(mode(&invocation.readonly_files[1]), 0o444);
}

#[test]
fn fixed_checks_associate_source_diagnostics_with_the_failed_command() {
    let mut fixture = Fixture::new(true);
    fixture.script(
        b"FORGE_CHECK_START 0\nFORGE_CHECK_START 1\n",
        b"error[E0308]: mismatched types\n --> src/main.rs:4:2\n",
        ExitStatus::Exited(1),
    );
    let failure = fixture.run(false).unwrap_err();
    let report = failure.report;

    assert_eq!(report.category, "source");
    assert_eq!(report.code, "verification_failed");
    assert!(report.cleanup_confirmed);
    assert!(!report.checks_passed);
    assert_eq!(
        report
            .checks
            .iter()
            .map(|check| check["status"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["failed", "failed", "not_run"]
    );
    assert_eq!(report.findings[0]["path"], "src/main.rs");
    assert_eq!(report.findings[0]["diagnostic_code"], "E0308");
    assert_eq!(fixture.receipt()["status"], "failed");
}

#[test]
fn fixed_checks_fail_closed_when_supervisor_cannot_prove_cleanup() {
    let mut fixture = Fixture::new(false);
    assert_eq!(
        fixture
            .runner
            .quiesce(&fixture.job)
            .unwrap_err()
            .to_string(),
        "publication error: prior_verification_scope_unstopped"
    );
    fixture.script(b"FORGE_CHECK_START 0\n", b"", ExitStatus::Exited(0));
    let failure = fixture.run(false).unwrap_err();

    assert_eq!(failure.report.code, "verification_scope_unstopped");
    assert_eq!(failure.report.category, "infrastructure");
    assert!(!failure.report.cleanup_confirmed);
    assert!(!failure.report.checks_passed);
    assert_eq!(fixture.receipt()["status"], "failed");
    assert_eq!(
        fixture.observations.lock().unwrap().stopped,
        [fixture.unit(), fixture.unit()]
    );
}

#[test]
fn fixed_checks_fence_lease_before_spawn_and_after_deadline() {
    for (stopped, code) in [
        (true, "publication_lease_lost"),
        (false, "verification_timeout_or_cancelled"),
    ] {
        let mut fixture = Fixture::new(true);
        if !stopped {
            fixture.runner.timeout = 0.0;
            fixture.process.push_session(vec![], ExitStatus::Exited(0));
        }
        let failure = fixture.run(stopped).unwrap_err();

        assert_eq!(failure.report.code, code);
        assert!(!failure.report.checks_passed);
        assert!(failure.report.cleanup_confirmed);
        assert_eq!(
            fixture.process.recorded_spawns().len(),
            usize::from(!stopped)
        );
        assert_eq!(fixture.scratch().join("checks.log").exists(), !stopped);
        assert_eq!(
            fixture.observations.lock().unwrap().stopped,
            [fixture.unit()]
        );
        assert_eq!(fixture.receipt()["status"], "failed");
    }
}

#[test]
fn fixed_checks_never_overwrite_a_preexisting_receipt_even_after_process_failure() {
    let mut fixture = Fixture::new(true);
    let target = fixture.root.join("independent-receipt.json");
    std::fs::write(&target, b"original receipt").unwrap();
    std::os::unix::fs::symlink(&target, fixture.receipt_path()).unwrap();
    fixture.process.push_error(ProcessError::SpawnFailed {
        program: SUPERVISOR.to_string(),
        message: "fixture unavailable".to_string(),
    });
    let failure = fixture.run(false).unwrap_err();

    assert_eq!(failure.report.code, "verification_receipt_unavailable");
    assert!(!failure.report.checks_passed);
    assert_eq!(std::fs::read(&target).unwrap(), b"original receipt");
    assert_eq!(fixture.process.recorded_spawns().len(), 1);
    assert_eq!(
        fixture.observations.lock().unwrap().stopped,
        [fixture.unit()]
    );
}

#[test]
fn fixed_checks_refuse_unavailable_or_untrusted_browser_dependencies_before_launch() {
    for (lock_matches, support_is_symlink) in [(false, false), (true, true)] {
        let mut fixture = Fixture::new(true);
        fixture.runner.config.checks = vec![vec!["/usr/bin/make".to_string(), "ui-qa".to_string()]];
        let source = fixture.project.join(BROWSER);
        let target = fixture.repository.join(BROWSER);
        std::fs::create_dir_all(source.join("node_modules")).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(source.join("package-lock.json"), b"canonical lock").unwrap();
        std::fs::write(
            target.join("package-lock.json"),
            if lock_matches {
                b"canonical lock".as_slice()
            } else {
                b"changed lock".as_slice()
            },
        )
        .unwrap();
        if support_is_symlink {
            std::os::unix::fs::symlink(source.join("node_modules"), target.join("node_modules"))
                .unwrap();
        }

        let failure = fixture
            .runner
            .run(&fixture.job, &fixture.repository, &AtomicBool::new(false))
            .unwrap_err();
        assert_eq!(
            failure.report.code,
            if lock_matches {
                "verification_dependencies_changed"
            } else {
                "verification_dependencies_unavailable"
            }
        );
        assert!(fixture.observations.lock().unwrap().argv.is_empty());
        assert!(fixture.process.recorded_spawns().is_empty());
        assert!(!fixture.scratch().join(attempt_helper::CHECKS).exists());
        assert!(!fixture.receipt_path().exists());
    }
}
