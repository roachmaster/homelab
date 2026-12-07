use super::*;
use crate::worker::config::parse_config;
use crate::worker::process_exec::EnvPolicy;
use serde_json::json;
use std::collections::VecDeque;
use std::fs;
use std::os::unix::fs::{symlink, DirBuilderExt, PermissionsExt};
use std::sync::Mutex;

const CHILD_WORKSPACE: &str = "/run/forge-fixture-workspace";
const CACHED_TARGETS: [(&str, &str); 3] = [
    (
        "src/rust/portal/forge-remote-https/target",
        "consumer-target-forge-remote-https",
    ),
    (
        "src/rust/portal/forge-ide/target",
        "consumer-target-forge-ide",
    ),
    (
        "src/rust/kernel/forge-template/target",
        "consumer-target-forge-template",
    ),
];
const UNVERIFIED: &str = "Consumer cache preparation could not be verified.";
const RECONCILE: &str = "Existing consumer output requires reconciliation.";
const DIRECTORY_REQUIRED: &str = "Consumer cache mountpoints must be directories without links.";
const GIT_PROOF: &str = "Consumer mountpoints must be Git-ignored and untracked.";

struct WorkspaceFixture {
    root: PathBuf,
    workspace: WorkspaceLease,
    scratch: PathBuf,
}

impl WorkspaceFixture {
    fn new() -> Self {
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("forge-consumer-cache-{}", uuid::Uuid::new_v4()));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let workspace = root.join("worktree");
        let scratch = root.join("scratch");
        let repository = root.join("canonical");
        for path in [&workspace, &scratch, &repository] {
            fs::create_dir(path).unwrap();
        }
        for (relative, _) in CACHED_TARGETS {
            fs::create_dir_all(workspace.join(relative).parent().unwrap()).unwrap();
        }
        Self {
            root,
            workspace: WorkspaceLease {
                git_directory: workspace.join(".git"),
                path: workspace,
                repository,
                task_id: "fixture".into(),
                base_revision: "a".repeat(40),
                source_repository: None,
                execution_branch: None,
            },
            scratch,
        }
    }

    fn real_git(&self, args: &[&str]) {
        let (code, output) = git(&SystemProcessExec, &self.workspace.path, args).unwrap();
        assert_eq!(
            code,
            0,
            "fixture Git {args:?}: {}",
            String::from_utf8_lossy(&output)
        );
    }

    fn initialize_git(&self) {
        self.real_git(&["init", "--quiet", "--template="]);
        self.ignore_targets();
    }

    fn ignore_targets(&self) {
        let contents = CACHED_TARGETS
            .iter()
            .map(|(target, _)| format!("/{target}/\n"))
            .collect::<String>();
        fs::write(self.workspace.path.join(".gitignore"), contents).unwrap();
    }

    fn target(&self, index: usize) -> PathBuf {
        self.workspace.path.join(CACHED_TARGETS[index].0)
    }

    fn cache(&self, index: usize) -> PathBuf {
        self.scratch.join(CACHED_TARGETS[index].1)
    }

    fn expected_pairs(&self, child: &Path) -> Vec<(PathBuf, PathBuf)> {
        CACHED_TARGETS
            .iter()
            .map(|(target, cache)| (self.scratch.join(cache), child.join(target)))
            .collect()
    }

    fn assert_no_mounts(&self) {
        for index in 0..CACHED_TARGETS.len() {
            assert!(!self.target(index).exists());
            assert!(!self.cache(index).exists());
        }
    }

    fn config(&self, projects: serde_json::Value) -> WorkerConfig {
        parse_config(&json!({
            "worker_id": "consumer-fixture",
            "owner": "forge",
            "database": {"host": self.root.join("socket"), "port": 5432, "name": "forge_agent", "user": "forge_coding_worker"},
            "account": {"user": "forgeqa", "uid": 1001, "gid": 1001, "home": self.root.join("home")},
            "workspace_root": self.root.join("workspaces"),
            "state_root": self.root.join("state"),
            "projects": projects,
            "profiles": {"codex-author": {"backend": "codex", "model": "fixture", "modes": ["plan", "implement"]}},
            "binaries": {"codex": self.root.join("codex")},
            "allow_implement": true,
        })).unwrap()
    }
}

impl Drop for WorkspaceFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn provider() -> ConsumerCacheProvider {
    ConsumerCacheProvider::new(PathBuf::from(CHILD_WORKSPACE)).unwrap()
}

fn reported(message: &str) -> WorkerError {
    WorkerError::Protocol(message.into())
}

type CacheResult = Result<Vec<(PathBuf, PathBuf)>, WorkerError>;

fn reject(result: CacheResult, message: &str) {
    assert_eq!(result.unwrap_err(), reported(message));
}

struct ExpectedGit {
    args: Vec<String>,
    response: Result<ProcessOutput, WorkerError>,
    arrived_output: Option<PathBuf>,
}

impl ExpectedGit {
    fn output(args: &[&str], exit_code: i32, stdout: Vec<u8>) -> Self {
        Self {
            args: args.iter().map(|arg| (*arg).into()).collect(),
            response: Ok(ProcessOutput {
                exit_code,
                stdout,
                stderr: Vec::new(),
            }),
            arrived_output: None,
        }
    }

    fn listed(target: &str) -> Self {
        Self::output(&["ls-files", "-z", "--", target], 0, Vec::new())
    }

    fn ignored(target: &str) -> Self {
        Self::output(
            &["check-ignore", "--quiet", "--", &format!("{target}/")],
            0,
            Vec::new(),
        )
    }
}

struct ScriptedGit {
    root: PathBuf,
    expected: Mutex<VecDeque<ExpectedGit>>,
}

impl ScriptedGit {
    fn new(fixture: &WorkspaceFixture, steps: impl IntoIterator<Item = ExpectedGit>) -> Self {
        Self {
            root: fixture.workspace.path.clone(),
            expected: Mutex::new(steps.into_iter().collect()),
        }
    }

    fn assert_complete(&self) {
        assert!(
            self.expected.lock().unwrap().is_empty(),
            "unused Git checks"
        );
    }
}

impl IoClient for ScriptedGit {
    type Request = ProcessRequest;
    type Response = ProcessOutput;
    type Error = WorkerError;

    fn execute(&self, request: ProcessRequest) -> Result<ProcessOutput, WorkerError> {
        let expected = self
            .expected
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected Git check {:?}", request.argv));
        let mut argv = vec![
            "/usr/bin/git".into(),
            "-C".into(),
            self.root.to_string_lossy().into_owned(),
        ];
        argv.extend(expected.args);
        assert_eq!(request.argv, argv);
        assert_eq!(request.timeout_seconds, 15);
        assert_eq!(request.stdin, None);
        assert_eq!(
            request.env,
            EnvPolicy::Cleared {
                retain: ["PATH", "LANG", "LC_ALL", "SYSTEMROOT"]
                    .map(String::from)
                    .to_vec(),
                set: vec![
                    ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
                    ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
                    ("GIT_OPTIONAL_LOCKS".into(), "0".into()),
                    ("GIT_TERMINAL_PROMPT".into(), "0".into()),
                ],
            }
        );
        if let Some(path) = expected.arrived_output {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "another writer's output").unwrap();
        }
        expected.response
    }
}

#[test]
fn prepare_admits_three_real_git_ignored_targets_and_reuses_empty_directories() {
    let f = WorkspaceFixture::new();
    f.initialize_git();
    let mut provider = provider();
    f.assert_no_mounts();

    let first = provider.prepare(&f.workspace, &f.scratch).unwrap();
    let second = provider.prepare(&f.workspace, &f.scratch).unwrap();

    assert_eq!(first, f.expected_pairs(Path::new(CHILD_WORKSPACE)));
    assert_eq!(second, first);
    for index in 0..CACHED_TARGETS.len() {
        for directory in [f.target(index), f.cache(index)] {
            assert!(directory.is_dir());
            assert_eq!(
                fs::metadata(&directory).unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(fs::read_dir(directory).unwrap().count(), 0);
        }
    }
    assert_eq!(
        fs::read_dir(&f.scratch).unwrap().count(),
        CACHED_TARGETS.len()
    );
}

#[test]
fn real_git_checks_reject_tracked_or_unignored_destination_before_any_mount_is_created() {
    for tracked in [false, true] {
        let f = WorkspaceFixture::new();
        f.initialize_git();
        let (last_target, _) = CACHED_TARGETS[2];
        if tracked {
            let index_entry = format!("{last_target}/known-output");
            fs::create_dir(f.target(2)).unwrap();
            let output = f.workspace.path.join(&index_entry);
            fs::write(&output, "tracked contents").unwrap();
            f.real_git(&["add", "-f", "--", &index_entry]);
            fs::remove_file(output).unwrap();
        } else {
            let earlier = CACHED_TARGETS[..2]
                .iter()
                .map(|(target, _)| format!("/{target}/\n"))
                .collect::<String>();
            fs::write(f.workspace.path.join(".gitignore"), earlier).unwrap();
        }

        reject(provider().prepare(&f.workspace, &f.scratch), GIT_PROOF);

        for index in 0..2 {
            assert!(!f.target(index).exists());
        }
        assert_eq!(fs::read_dir(&f.scratch).unwrap().count(), 0);
        assert_eq!(f.target(2).exists(), tracked);
    }
}

#[test]
fn admission_preflights_all_destinations_without_moving_nonempty_output() {
    for scratch_output in [false, true] {
        let f = WorkspaceFixture::new();
        let last = if scratch_output {
            f.cache(2)
        } else {
            f.target(2)
        };
        fs::create_dir(&last).unwrap();
        let retained = last.join("previous-build");
        fs::write(&retained, "previous output").unwrap();
        let steps = CACHED_TARGETS[..2]
            .iter()
            .flat_map(|(target, _)| [ExpectedGit::listed(target), ExpectedGit::ignored(target)]);
        let processes = ScriptedGit::new(&f, steps);

        reject(
            provider().prepare_pairs(&f.workspace, &f.scratch, &processes),
            RECONCILE,
        );

        assert_eq!(fs::read_to_string(retained).unwrap(), "previous output");
        for index in 0..2 {
            assert!(!f.target(index).exists());
            assert!(!f.cache(index).exists());
        }
        assert_eq!(f.target(2).exists(), !scratch_output);
        assert_eq!(f.cache(2).exists(), scratch_output);
        processes.assert_complete();
    }
}

#[test]
fn process_errors_and_bad_exit_statuses_leave_mounts_unprepared() {
    let f = WorkspaceFixture::new();
    let (first, _) = CACHED_TARGETS[0];
    let mut transport = ExpectedGit::listed(first);
    transport.response = Err(WorkerError::Protocol("git timed out".into()));
    let process = ScriptedGit::new(&f, [transport]);
    reject(
        provider().prepare_pairs(&f.workspace, &f.scratch, &process),
        UNVERIFIED,
    );
    process.assert_complete();
    f.assert_no_mounts();

    for check_list in [false, true] {
        let steps = [
            ExpectedGit::output(
                &["ls-files", "-z", "--", first],
                if check_list { 128 } else { 0 },
                Vec::new(),
            ),
            ExpectedGit::output(
                &["check-ignore", "--quiet", "--", &format!("{first}/")],
                if check_list { 0 } else { 1 },
                Vec::new(),
            ),
        ];
        let process = ScriptedGit::new(&f, steps);
        reject(
            provider().prepare_pairs(&f.workspace, &f.scratch, &process),
            GIT_PROOF,
        );
        process.assert_complete();
        f.assert_no_mounts();
    }
}

#[test]
fn a_late_output_is_rechecked_before_mount_preparation_and_left_in_place() {
    for scratch_output in [false, true] {
        let f = WorkspaceFixture::new();
        let existing = if scratch_output {
            f.cache(0)
        } else {
            f.target(0)
        };
        let output = existing.join("arrived");
        let mut steps = CACHED_TARGETS
            .iter()
            .flat_map(|(target, _)| [ExpectedGit::listed(target), ExpectedGit::ignored(target)])
            .collect::<Vec<_>>();
        steps.last_mut().unwrap().arrived_output = Some(output.clone());
        let process = ScriptedGit::new(&f, steps);

        reject(
            provider().prepare_pairs(&f.workspace, &f.scratch, &process),
            RECONCILE,
        );

        assert_eq!(
            fs::read_to_string(output).unwrap(),
            "another writer's output"
        );
        for index in 1..CACHED_TARGETS.len() {
            assert!(!f.target(index).exists());
            assert!(!f.cache(index).exists());
        }
        process.assert_complete();
    }
}

#[test]
fn cache_rejects_escaping_paths_and_scratch_inside_the_source_tree() {
    let f = WorkspaceFixture::new();
    let process = ScriptedGit::new(&f, []);
    for bad in [
        PathBuf::from("relative-child"),
        PathBuf::from("/run/../escaped-child"),
    ] {
        let error = ConsumerCacheProvider::new(bad)
            .err()
            .expect("invalid child root");
        assert_eq!(
            error,
            reported("Consumer cache paths must be absolute and contained.")
        );
    }
    let containment = "Consumer caches must be outside the source workspace.";
    for scratch in [
        &f.root,
        &f.workspace.path,
        &f.workspace.path.join("within-source"),
    ] {
        reject(
            provider().prepare_pairs(&f.workspace, scratch, &process),
            containment,
        );
    }
    let mut escaped = f.workspace.clone();
    escaped.path = f.workspace.path.join("../worktree");
    reject(
        provider().prepare_pairs(&escaped, &f.scratch, &process),
        "Consumer cache paths must be absolute and contained.",
    );
    process.assert_complete();
    f.assert_no_mounts();
}

#[test]
fn workspace_and_scratch_paths_must_open_without_following_symlinks() {
    let f = WorkspaceFixture::new();
    let process = ScriptedGit::new(&f, []);
    let linked = f.root.join("workspace-link");
    symlink(&f.workspace.path, &linked).unwrap();
    let mut lease = f.workspace.clone();
    lease.path = linked;
    reject(
        provider().prepare_pairs(&lease, &f.scratch, &process),
        UNVERIFIED,
    );
    let linked_scratch = f.root.join("scratch-link");
    symlink(&f.scratch, &linked_scratch).unwrap();
    reject(
        provider().prepare_pairs(&f.workspace, &linked_scratch, &process),
        UNVERIFIED,
    );

    let target_parent = f.target(0).parent().unwrap().to_path_buf();
    let actual_parent = f.root.join("foreign-parent");
    fs::rename(&target_parent, &actual_parent).unwrap();
    symlink(&actual_parent, &target_parent).unwrap();
    reject(
        provider().prepare_pairs(&f.workspace, &f.scratch, &process),
        UNVERIFIED,
    );

    assert_eq!(fs::read_dir(actual_parent).unwrap().count(), 0);
    process.assert_complete();
    f.assert_no_mounts();
}

#[test]
fn cache_mountpoints_cannot_be_symlinks_or_files() {
    for is_link in [false, true] {
        for source_target in [false, true] {
            let f = WorkspaceFixture::new();
            let process = ScriptedGit::new(&f, []);
            let offending = if source_target {
                f.target(0)
            } else {
                f.cache(0)
            };
            if is_link {
                symlink(&f.workspace.repository, &offending).unwrap();
            } else {
                fs::write(&offending, "untouched").unwrap();
            }

            reject(
                provider().prepare_pairs(&f.workspace, &f.scratch, &process),
                DIRECTORY_REQUIRED,
            );

            if is_link {
                assert!(offending.is_symlink());
                assert_eq!(fs::read_link(offending).unwrap(), f.workspace.repository);
            } else {
                assert_eq!(fs::read_to_string(offending).unwrap(), "untouched");
            }
            assert!(!f.target(1).exists());
            assert!(!f.cache(1).exists());
            process.assert_complete();
        }
    }
}

#[test]
fn configured_provider_grants_cache_mounts_only_to_the_homelab_source() {
    let f = WorkspaceFixture::new();
    let other = f.root.join("other-canonical");
    let config = f.config(json!({"homelab": f.workspace.repository, "other": other}));
    let mut scoped = configured_consumer_caches(&config).unwrap();
    assert_eq!(
        scoped.repositories,
        BTreeSet::from([f.workspace.repository.clone()])
    );
    let without_home = f.config(json!({"other": other}));
    let mut ungranted = configured_consumer_caches(&without_home).unwrap();

    let mut other_lease = f.workspace.clone();
    other_lease.source_repository = Some(other.clone());
    assert!(scoped
        .prepare(&other_lease, Path::new("invalid-scratch"))
        .unwrap()
        .is_empty());
    assert!(ungranted
        .prepare(&f.workspace, Path::new("invalid-scratch"))
        .unwrap()
        .is_empty());
    f.assert_no_mounts();

    f.initialize_git();
    let mut through_worktree = f.workspace.clone();
    through_worktree.repository = other;
    through_worktree.source_repository = Some(f.workspace.repository.clone());
    let mounts = scoped.prepare(&through_worktree, &f.scratch).unwrap();

    assert_eq!(
        mounts,
        f.expected_pairs(Path::new("/run/forge-coding-workspace"))
    );
    assert_eq!(scoped.prepare(&f.workspace, &f.scratch).unwrap(), mounts);
}
