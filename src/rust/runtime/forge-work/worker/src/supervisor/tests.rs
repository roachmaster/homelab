use super::super::helpers::{execution, failed};
use super::*;
use crate::worker::cli_argv::{
    agy_argv, agy_settings_json, grok_argv, muse_argv, CHILD_STATE, CHILD_WORKSPACE,
};
use crate::worker::config::WorkerConfig;
use crate::worker::grok_policy::{GROK_CONFIG, GROK_MANAGED_POLICY};
use crate::worker::policy::AGY_POLICY_ID;
use crate::worker::ports_runtime::{CommandPort, ConsumerCachePort};
use crate::worker::supervisor::{unit_name, utc_now, valid_unit};
use std::path::{Path, PathBuf};

#[test]
fn unit_names() {
    let id = "12345678-1234-1234-1234-123456789012";
    assert_eq!(
        unit_name(id).unwrap(),
        "forge-coding-12345678123412341234123456789012"
    );
    assert!(valid_unit("forge-coding-12345678123412341234123456789012"));
    assert!(!valid_unit("forge-coding-XYZ"));
    assert!(unit_name("12345678-1234-1234-1234-12345678901A").is_err());
}

#[test]
fn utc_now_shape() {
    let now = utc_now();
    assert!(now.ends_with('Z'));
    assert_eq!(now.len(), 27);
}

const ATTEMPT: &str = "22222222-2222-2222-2222-222222222222";
const BROWSER: &str = "src/rust/applications/forge-portal-web/tests/browser";

struct NoCommands;

impl CommandPort for NoCommands {
    fn run(&mut self, argv: &[String], _: u64) -> Result<(i32, Vec<u8>), WorkerError> {
        panic!("argv construction must not run commands: {argv:?}");
    }
}

#[derive(Clone)]
struct CacheFixture {
    calls: std::sync::Arc<std::sync::Mutex<Vec<(PathBuf, PathBuf)>>>,
    binding: (PathBuf, PathBuf),
    unavailable: bool,
}

impl ConsumerCachePort for CacheFixture {
    fn prepare(
        &mut self,
        workspace: &crate::worker::workspace::WorkspaceLease,
        scratch: &Path,
    ) -> Result<Vec<(PathBuf, PathBuf)>, WorkerError> {
        self.calls
            .lock()
            .unwrap()
            .push((workspace.path.clone(), scratch.to_path_buf()));
        if self.unavailable {
            return Err(WorkerError::protocol("fixture cache receipt mismatch"));
        }
        Ok(vec![self.binding.clone()])
    }
}

struct SandboxFixture {
    root: PathBuf,
    config: WorkerConfig,
    lease: Lease,
    invocation: Invocation,
}

impl SandboxFixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("forge-supervisor-{}", uuid::Uuid::new_v4()));
        let cwd = root.join("workspaces/task");
        let git_directory = cwd.join(".git");
        let repository = root.join("source");
        let state = root.join("state");
        let scratch = state.join("attempts").join(ATTEMPT);
        let home = root.join("home");
        for path in [&git_directory, &repository, &scratch, &home] {
            std::fs::create_dir_all(path).unwrap();
        }
        let config = crate::worker::config::parse_config(&serde_json::json!({
            "worker_id": "worker-fixture",
            "owner": "forge",
            "database": {
                "host": root.join("database"),
                "port": 5432,
                "name": "forge_agent",
                "user": "forge_coding_worker"
            },
            "account": {"user":"forgeqa","uid":1001,"gid":1001,"home":home},
            "workspace_root": root.join("workspaces"),
            "state_root": state,
            "projects": {"homelab": repository},
            "profiles": {
                "agy-author": {
                    "backend": "antigravity",
                    "model": "fixture-model",
                    "modes": ["plan"]
                }
            },
            "binaries": {"antigravity": root.join("bin/agy")},
            "allow_implement": true,
            "grok_transport": "headless-v1"
        }))
        .unwrap();
        let lease = Lease {
            task_id: "11111111-1111-1111-1111-111111111111".into(),
            project_alias: "homelab".into(),
            base_revision: "a".repeat(40),
            mode: "implement".into(),
            agent_profile: "agy-author".into(),
            prompt: "fixture prompt".into(),
            acceptance_criteria: "fixture criteria".into(),
            recipe: serde_json::json!({"model":"fixture-model"}),
            attempt_id: ATTEMPT.into(),
            attempt_token: "33333333-3333-3333-3333-333333333333".into(),
            worker_id: "worker-fixture".into(),
            incarnation: "44444444-4444-4444-4444-444444444444".into(),
            lease_expires_at: "2026-11-29T17:00:00Z".into(),
            deadline_at: "2026-11-29T18:00:00Z".into(),
            unit_name: unit_name(ATTEMPT).unwrap(),
            task_kind: "feature".into(),
            defect: None,
            resume_workspace_digest: None,
            resume_attempt_id: None,
            plan_decision_id: None,
            feedback_id: None,
            feedback_sha256: None,
            repair_source_review_id: None,
            repair_candidate_commit: None,
            scope_plan_decision_id: None,
            parent_task_id: None,
            workflow_id: None,
            workflow_review_id: None,
            review_target_sha256: None,
            workflow_feedback_review_id: None,
            workflow_feedback_sha256: None,
        };
        let invocation = Invocation {
            argv: vec![
                root.join("bin/check").display().to_string(),
                "--fixture".into(),
            ],
            stdin: Vec::new(),
            backend: "verification".into(),
            cwd: cwd.clone(),
            scratch,
            workspace: crate::worker::workspace::WorkspaceLease {
                path: cwd,
                repository: repository.clone(),
                git_directory,
                task_id: lease.task_id.clone(),
                base_revision: lease.base_revision.clone(),
                source_repository: Some(repository),
                execution_branch: None,
            },
            implement: true,
            session: None,
            plan_file: None,
            readonly_files: Vec::new(),
            external_sandbox: false,
            native_auth: None,
            transport: None,
        };
        Self {
            root,
            config,
            lease,
            invocation,
        }
    }

    fn supervisor(&self, cache: Option<CacheFixture>) -> SystemdSupervisor {
        let mut supervisor = SystemdSupervisor::new(
            self.config.clone(),
            Box::new(NoCommands),
            cache.map(|cache| Box::new(cache) as Box<dyn ConsumerCachePort + Send>),
        );
        supervisor.euid = 1001;
        supervisor
    }

    fn cache(&self) -> CacheFixture {
        CacheFixture {
            calls: Default::default(),
            binding: (
                self.root.join("cache/cargo-target"),
                Path::new(CHILD_STATE).join("cargo-target"),
            ),
            unavailable: false,
        }
    }

    fn stage_browser_dependencies(&self) {
        for root in [&self.invocation.cwd, &self.invocation.workspace.repository] {
            let browser = root.join(BROWSER);
            std::fs::create_dir_all(browser.join("node_modules")).unwrap();
            std::fs::write(browser.join("package-lock.json"), b"{}\n").unwrap();
        }
    }
}

impl Drop for SandboxFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn property<'a>(argv: &'a [String], name: &str) -> &'a str {
    let prefix = format!("--property={name}=");
    argv.iter()
        .find_map(|argument| argument.strip_prefix(&prefix))
        .unwrap_or_else(|| panic!("missing property {name}"))
}

fn bind(source: &Path, target: &Path) -> String {
    format!("{}:{}", source.display(), target.display())
}

#[test]
fn verification_mounts_exact_browser_inputs_and_keeps_git_read_only() {
    let fixture = SandboxFixture::new();
    fixture.stage_browser_dependencies();
    let home = &fixture.config.account.home;
    let stable = home.join(".rustup/toolchains/stable-fixture/bin");
    let nightly = home.join(".rustup/toolchains/nightly-fixture/bin");
    let registry = home.join(".cargo/registry");
    for path in [&stable, &nightly, &registry] {
        std::fs::create_dir_all(path).unwrap();
    }
    let cache = fixture.cache();
    let argv = fixture
        .supervisor(Some(cache.clone()))
        .argv(&fixture.lease, &fixture.invocation)
        .unwrap();

    assert_eq!(
        &argv[..4],
        ["/usr/bin/sudo", "-n", "--", "/usr/bin/systemd-run"]
    );
    assert!(argv.ends_with(&fixture.invocation.argv));
    assert!(argv.windows(2).any(|pair| pair == ["/usr/bin/env", "-i"]));
    assert!(argv.iter().any(|arg| arg == "--reuid=1001"));
    assert!(argv.iter().any(|arg| arg == "--regid=1001"));
    assert_eq!(property(&argv, "PrivateNetwork"), "yes");
    assert_eq!(property(&argv, "ProtectControlGroups"), "yes");

    let git = &fixture.invocation.workspace.git_directory;
    let browser_path = Path::new(BROWSER).join("node_modules");
    let readonly = property(&argv, "BindReadOnlyPaths");
    for mount in [
        bind(git, &Path::new(CHILD_WORKSPACE).join(".git")),
        bind(
            &fixture.invocation.workspace.repository.join(&browser_path),
            &Path::new(CHILD_WORKSPACE).join(&browser_path),
        ),
        bind(
            &registry,
            &Path::new(CHILD_STATE).join("cargo-home/registry"),
        ),
        home.join(".rustup/toolchains").display().to_string(),
    ] {
        assert!(readonly.split_whitespace().any(|entry| entry == mount));
    }
    let writable = property(&argv, "BindPaths");
    let cache_mount = bind(&cache.binding.0, &cache.binding.1);
    assert!(writable
        .split_whitespace()
        .any(|entry| entry == cache_mount));
    assert_eq!(
        property(&argv, "ReadWritePaths"),
        format!("{CHILD_STATE} {CHILD_WORKSPACE}")
    );
    assert_eq!(
        property(&argv, "ReadOnlyPaths"),
        format!("-{CHILD_WORKSPACE}/.git")
    );
    let path = argv.iter().find(|arg| arg.starts_with("PATH=")).unwrap();
    assert!(path.starts_with(&format!("PATH={}:", stable.display())));
    assert!(!path.contains(&nightly.display().to_string()));
    assert!(argv
        .iter()
        .any(|arg| arg == &format!("HOME={CHILD_STATE}/home")));
    assert_eq!(
        *cache.calls.lock().unwrap(),
        [(
            fixture.invocation.cwd.clone(),
            fixture.invocation.scratch.clone()
        )]
    );
}

#[test]
fn verification_rejects_a_drifted_browser_lockfile_and_a_symlinked_target() {
    let fixture = SandboxFixture::new();
    fixture.stage_browser_dependencies();
    let browser = fixture.invocation.cwd.join(BROWSER);
    let lock = browser.join("package-lock.json");
    let mut supervisor = fixture.supervisor(None);
    let drift = failed("Verification browser dependencies do not match the committed lockfile.");

    std::fs::write(&lock, b"{\"changed\": true}\n").unwrap();
    assert_eq!(
        supervisor.argv(&fixture.lease, &fixture.invocation),
        Err(drift.clone())
    );

    std::fs::write(&lock, b"{}\n").unwrap();
    let target = browser.join("node_modules");
    std::fs::remove_dir(&target).unwrap();
    std::os::unix::fs::symlink(
        fixture
            .invocation
            .workspace
            .repository
            .join(BROWSER)
            .join("node_modules"),
        target,
    )
    .unwrap();
    assert_eq!(
        supervisor.argv(&fixture.lease, &fixture.invocation),
        Err(drift)
    );
}

#[test]
fn planning_keeps_the_workspace_and_context_read_only_without_acquiring_a_cache() {
    let mut fixture = SandboxFixture::new();
    fixture.lease.mode = "plan".into();
    fixture.invocation.implement = false;
    fixture.invocation.backend = "muse".into();
    fixture.invocation.argv = muse_argv(
        &fixture.root.join("bin/muse"),
        "fixture-model",
        Path::new(CHILD_WORKSPACE),
        &Path::new(CHILD_STATE).join("prompt.txt"),
        false,
    );
    let plan = fixture.invocation.scratch.join("approved-plan.md");
    let feedback = fixture.invocation.scratch.join("review-feedback.json");
    std::fs::write(&plan, b"approved fixture").unwrap();
    std::fs::write(&feedback, b"{}").unwrap();
    fixture.invocation.plan_file = Some(plan.clone());
    fixture.invocation.readonly_files = vec![feedback.clone()];
    let cache = fixture.cache();
    let mut supervisor = fixture.supervisor(Some(cache.clone()));
    let argv = supervisor
        .argv(&fixture.lease, &fixture.invocation)
        .unwrap();

    assert_eq!(property(&argv, "ReadWritePaths"), CHILD_STATE);
    let readonly = property(&argv, "BindReadOnlyPaths");
    for (source, target) in [
        (&fixture.invocation.cwd, PathBuf::from(CHILD_WORKSPACE)),
        (&plan, Path::new(CHILD_STATE).join("approved-plan.md")),
        (
            &feedback,
            Path::new(CHILD_STATE).join("review-feedback.json"),
        ),
    ] {
        assert!(readonly
            .split_whitespace()
            .any(|entry| entry == bind(source, &target)));
    }
    assert!(argv.iter().any(|arg| arg == "GIT_OPTIONAL_LOCKS=0"));
    assert!(argv.iter().any(|arg| arg == "--disable-write"));
    assert!(cache.calls.lock().unwrap().is_empty());

    std::fs::remove_file(&feedback).unwrap();
    std::os::unix::fs::symlink(&plan, &feedback).unwrap();
    assert_eq!(
        supervisor.argv(&fixture.lease, &fixture.invocation),
        Err(failed("The immutable execution context is unavailable."))
    );
    assert!(cache.calls.lock().unwrap().is_empty());
}

#[test]
fn missing_cache_receipt_requires_reconciliation_for_an_implementation() {
    let fixture = SandboxFixture::new();
    let mut cache = fixture.cache();
    cache.unavailable = true;

    assert_eq!(
        fixture
            .supervisor(Some(cache.clone()))
            .argv(&fixture.lease, &fixture.invocation),
        Err(execution(
            "needs_reconcile",
            "Consumer build output requires reconciliation before execution."
        ))
    );
    assert_eq!(
        *cache.calls.lock().unwrap(),
        [(
            fixture.invocation.cwd.clone(),
            fixture.invocation.scratch.clone()
        )]
    );
}

#[test]
fn unattended_antigravity_requires_the_pinned_recipe_and_immutable_settings() {
    use std::os::unix::fs::PermissionsExt;

    let mut fixture = SandboxFixture::new();
    fixture.config.resource_profile = AGY_POLICY_ID.into();
    fixture.lease.mode = "plan".into();
    fixture.lease.recipe = serde_json::json!({
        "version": 2,
        "backend": "antigravity",
        "model": "fixture-model",
        "resource_profile": AGY_POLICY_ID,
        "mode": "plan",
        "generation_token_limit": null,
        "policy_digest": fixture.config.policy_digest(),
    });
    fixture.invocation.implement = false;
    fixture.invocation.backend = "antigravity".into();
    fixture.invocation.argv = agy_argv(
        &fixture.root.join("bin/agy"),
        "fixture-model",
        false,
        true,
        None,
    );
    let settings = fixture.invocation.scratch.join("settings.json");
    std::fs::write(&settings, agy_settings_json(&fixture.config, false, true)).unwrap();
    std::fs::set_permissions(&settings, std::fs::Permissions::from_mode(0o400)).unwrap();
    let mut supervisor = fixture.supervisor(None);
    supervisor.euid = nix::unistd::geteuid().as_raw();
    let argv = supervisor
        .argv(&fixture.lease, &fixture.invocation)
        .unwrap();

    assert!(property(&argv, "BindReadOnlyPaths")
        .split_whitespace()
        .any(|entry| { entry == bind(&settings, &Path::new(CHILD_STATE).join("settings.json")) }));
    std::fs::set_permissions(&settings, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        supervisor.argv(&fixture.lease, &fixture.invocation),
        Err(failed(
            "Unattended Antigravity settings do not match the immutable policy."
        ))
    );
    fixture.lease.recipe["policy_digest"] = serde_json::json!("f".repeat(64));
    assert_eq!(
        supervisor.argv(&fixture.lease, &fixture.invocation),
        Err(failed(
            "Unattended Antigravity invocation does not match its pinned policy."
        ))
    );
}

#[test]
fn headless_grok_binds_only_the_staged_execution_policy() {
    let mut fixture = SandboxFixture::new();
    fixture.invocation.backend = "grok".into();
    let scratch = &fixture.invocation.scratch;
    let grok_home = scratch.join("home/.grok");
    let policy = grok_home.join("managed_config.toml");
    std::fs::create_dir_all(&grok_home).unwrap();
    std::fs::write(grok_home.join("config.toml"), GROK_CONFIG).unwrap();
    std::fs::write(&policy, GROK_MANAGED_POLICY).unwrap();
    fixture.invocation.argv = grok_argv(
        &fixture.root.join("bin/grok"),
        "fixture-model",
        Path::new(CHILD_WORKSPACE),
        &Path::new(CHILD_STATE).join("prompt.txt"),
        ATTEMPT,
        &Path::new(CHILD_STATE).join("grok-leader.sock"),
        true,
    );
    let mut supervisor = fixture.supervisor(None);
    let argv = supervisor
        .argv(&fixture.lease, &fixture.invocation)
        .unwrap();
    assert!(property(&argv, "BindReadOnlyPaths")
        .split_whitespace()
        .any(|entry| {
            entry
                == bind(
                    &policy,
                    &Path::new(CHILD_STATE).join("home/.grok/managed_config.toml"),
                )
        }));
    assert!(argv
        .iter()
        .any(|arg| arg == "GROK_CONFIG_PATH=/run/forge-coding-attempt/home/.grok/config.toml"));
    assert!(argv.iter().any(|arg| arg == "GROK_SHARED_DAEMON=0"));

    let mut altered = GROK_MANAGED_POLICY.as_bytes().to_vec();
    altered[0] ^= 1;
    std::fs::write(&policy, altered).unwrap();
    assert_eq!(
        supervisor.argv(&fixture.lease, &fixture.invocation),
        Err(failed(
            "The immutable Grok execution policy is unavailable."
        ))
    );
}
