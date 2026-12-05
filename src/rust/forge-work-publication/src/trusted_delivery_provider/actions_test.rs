use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use super::*;
use crate::publication_clients::{CommandExecutor, PublicationError, PublicationResult};
use crate::trusted_delivery::{DeliveryConfig, DeliveryResult, ForgeJenkinsPort};

struct NoopExec;

impl CommandExecutor for NoopExec {
    fn execute(
        &mut self,
        _argv: &[String],
        _env: &[(String, String)],
        _cwd: Option<&Path>,
        _data: Option<&[u8]>,
        _timeout_seconds: f64,
    ) -> PublicationResult<Vec<u8>> {
        Ok(Vec::new())
    }
}

struct MockMergeExec {
    head_sha: String,
    commands: Arc<Mutex<Vec<Vec<String>>>>,
}

impl CommandExecutor for MockMergeExec {
    fn execute(
        &mut self,
        argv: &[String],
        _env: &[(String, String)],
        _cwd: Option<&Path>,
        _data: Option<&[u8]>,
        _timeout_seconds: f64,
    ) -> PublicationResult<Vec<u8>> {
        self.commands.lock().unwrap().push(argv.to_vec());
        if argv.iter().any(|arg| arg == "api") {
            return Ok(serde_json::to_vec(&json!({
                "ref": "refs/heads/main",
                "object": {"type": "commit", "sha": self.head_sha},
            }))
            .unwrap());
        }
        if argv.iter().any(|arg| arg == "rev-parse") {
            return Ok(self.head_sha.as_bytes().to_vec());
        }
        Err(PublicationError::new("unexpected_external_command"))
    }
}

fn sample_config() -> DeliveryConfig {
    let raw = json!({
        "owner": "owner-1",
        "worker_id": "worker-1",
        "database": {
            "host": "/var/run/postgresql",
            "port": 5432,
            "name": "forge_agent",
            "user": "forge_coding_reconciler"
        },
        "projects": {
            "homelab": {
                "repository": "lrocha/homelab",
                "canonical_repo": "/tmp/homelab"
            }
        },
        "state_root": "/tmp/state",
        "spool_root": "/tmp/spool",
        "results_root": "/tmp/results",
        "github_config_dir": "/tmp/gh",
        "jenkins_binary": "/usr/bin/jenkins",
        "jenkins_binary_sha256": "a".repeat(64),
        "jenkins_config": "/tmp/jenkins.json",
        "verifier": "/tmp/verify.py"
    });
    DeliveryConfig::parse(&raw).expect("sample delivery config parses")
}

fn port_with_head(head_sha: &str, commands: Arc<Mutex<Vec<Vec<String>>>>) -> TrustedDeliveryPort {
    let config = sample_config();
    let jenkins = ForgeJenkinsPort::new(config.clone(), Box::new(NoopExec), None);
    let exec = Box::new(MockMergeExec {
        head_sha: head_sha.to_string(),
        commands,
    });
    TrustedDeliveryPort::new(config, jenkins, exec, None)
}

fn merge_request(commit: &str, tree: &str, verification: Value) -> Value {
    json!({
        "project_alias": "homelab",
        "workflow_id": "11111111-1111-4111-8111-111111111111",
        "candidate_commit": commit,
        "candidate_tree": tree,
        "integration_base": commit,
        "gate_manifest_sha256": "e".repeat(64),
        "verification": verification,
    })
}

fn lease_ok() -> DeliveryResult<()> {
    Ok(())
}

#[test]
fn merge_rejects_unconfirmed_cleanup_with_zero_pushes() {
    let commit = "a".repeat(40);
    let tree = "b".repeat(40);
    let gate = "e".repeat(64);
    for cleanup in [None, Some(false)] {
        let commands = Arc::new(Mutex::new(Vec::new()));
        let mut port = port_with_head(&commit, Arc::clone(&commands));
        let mut verification = json!({
            "result": "SUCCESS",
            "candidate_commit": commit,
            "candidate_tree": tree,
            "gate_manifest_sha256": gate,
        });
        if let Some(flag) = cleanup {
            verification["cleanup_confirmed"] = json!(flag);
        }
        let err = port
            .merge(&merge_request(&commit, &tree, verification), &lease_ok)
            .expect_err("merge must reject verification lacking cleanup_confirmed: true");
        assert!(
            err.to_string()
                .contains("Merge lacks an exact-source successful verification"),
            "unexpected error: {err}"
        );
        assert!(
            commands
                .lock()
                .unwrap()
                .iter()
                .all(|argv| !argv.iter().any(|arg| arg == "push")),
            "no git push may run when cleanup_confirmed != true"
        );
    }
}

#[test]
fn merge_accepts_confirmed_cleanup() {
    let commit = "a".repeat(40);
    let tree = "b".repeat(40);
    let gate = "e".repeat(64);
    let commands = Arc::new(Mutex::new(Vec::new()));
    let mut port = port_with_head(&commit, Arc::clone(&commands));
    let verification = json!({
        "result": "SUCCESS",
        "candidate_commit": commit,
        "candidate_tree": tree,
        "gate_manifest_sha256": gate,
        "cleanup_confirmed": true,
    });
    let outcome = port
        .merge(&merge_request(&commit, &tree, verification), &lease_ok)
        .expect("merge accepts verified cleanup_confirmed: true");
    assert_eq!(outcome["status"], json!("merged"));
}

const BASE: &str = "1111111111111111111111111111111111111111";
const CANDIDATE: &str = "2222222222222222222222222222222222222222";
const TREE: &str = "3333333333333333333333333333333333333333";
const ADVANCED: &str = "4444444444444444444444444444444444444444";
const ACTION: &str = "20000000-0000-4000-8000-000000000001";
const PREPARE: &str = "20000000-0000-4000-8000-000000000002";
const CANCEL: &str = "20000000-0000-4000-8000-000000000003";
const CORRELATION: &str = "20000000-0000-4000-8000-000000000004";
const REMOTE: &str = "https://github.com/lrocha/homelab.git";

#[derive(Debug)]
struct CommandStep {
    argv: Vec<String>,
    input: Option<Vec<u8>>,
    timeout: f64,
    response: PublicationResult<Vec<u8>>,
}

#[derive(Clone, Default)]
struct Commands(Arc<Mutex<std::collections::VecDeque<CommandStep>>>);

impl CommandExecutor for Commands {
    fn execute(
        &mut self,
        argv: &[String],
        env: &[(String, String)],
        cwd: Option<&Path>,
        data: Option<&[u8]>,
        timeout_seconds: f64,
    ) -> PublicationResult<Vec<u8>> {
        let step = self.0.lock().unwrap().pop_front();
        let Some(step) = step else {
            panic!("unexpected command {argv:?}");
        };
        assert_eq!(argv, step.argv);
        assert_eq!(data, step.input.as_deref());
        assert_eq!(timeout_seconds, step.timeout);
        assert!(cwd.is_none());
        assert!(env
            .iter()
            .any(|(key, value)| key == "PATH" && value == "/usr/bin:/bin"));
        step.response
    }
}

struct DeliveryFixture {
    root: PathBuf,
    port: TrustedDeliveryPort,
    commands: Commands,
}

impl DeliveryFixture {
    fn new() -> Self {
        use std::os::unix::fs::DirBuilderExt;
        let root =
            std::env::temp_dir().join(format!("forge-delivery-fixture-{}", uuid::Uuid::new_v4()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&root)
            .unwrap();
        let mut config = sample_config();
        config.state_root = root.join("state");
        config.spool_root = root.join("spool");
        config.results_root = root.join("results");
        config.github_config_dir = root.join("gh");
        config.projects.get_mut("homelab").unwrap().canonical_repo = root.join("repo");
        config.jenkins_binary = root.join("jenkins-binary");
        config.jenkins_config = root.join("jenkins.json");
        let binary = b"pinned Jenkins command fixture, never executed";
        std::fs::write(&config.jenkins_binary, binary).unwrap();
        std::fs::set_permissions(
            &config.jenkins_binary,
            std::os::unix::fs::PermissionsExt::from_mode(0o600),
        )
        .unwrap();
        config.jenkins_binary_sha256 = sha256_hex(binary);
        let commands = Commands::default();
        let jenkins = ForgeJenkinsPort::new(config.clone(), Box::new(commands.clone()), None);
        let port = TrustedDeliveryPort::new(config, jenkins, Box::new(commands.clone()), None);
        Self {
            root,
            port,
            commands,
        }
    }

    fn enqueue(&self, step: CommandStep) {
        self.commands.0.lock().unwrap().push_back(step);
    }

    fn assert_finished(&self) {
        let queue = self.commands.0.lock().unwrap();
        assert!(queue.is_empty(), "unexecuted fixture commands: {queue:?}");
    }

    fn git(
        &self,
        repo: Option<&Path>,
        args: &[&str],
        input: Option<&[u8]>,
        response: PublicationResult<Vec<u8>>,
    ) {
        let mut argv = vec!["/usr/bin/git".into()];
        if let Some(repo) = repo {
            argv.extend(["-C".into(), repo.display().to_string()]);
        }
        argv.extend(args.iter().map(|arg| (*arg).into()));
        self.enqueue(CommandStep {
            argv,
            input: input.map(<[u8]>::to_vec),
            response,
            timeout: 45.0,
        });
    }

    fn canonical(&self) -> &Path {
        &self.port.config.projects["homelab"].canonical_repo
    }

    fn update_main(&self) {
        self.api(
            "GET",
            "",
            None,
            json!({"full_name":"lrocha/homelab","node_id":"repo-node"}),
        );
        self.api("POST","graphql",Some(json!({"query":"mutation ForgeUpdateMain($input:UpdateRefsInput!){updateRefs(input:$input){clientMutationId}}","variables":{"input":{
            "clientMutationId":CANDIDATE,"repositoryId":"repo-node","refUpdates":[{
                "name":"refs/heads/main","beforeOid":BASE,"afterOid":CANDIDATE,"force":false
            }]
        }}})),json!({"data":{"updateRefs":{"clientMutationId":CANDIDATE}}}));
    }

    fn api(&self, method: &str, path: &str, input: Option<Value>, response: Value) {
        let mut argv = vec![
            "/usr/bin/gh".into(),
            "api".into(),
            "--method".into(),
            method.into(),
            match path {
                "" => "repos/lrocha/homelab".into(),
                "graphql" => "graphql".into(),
                suffix => format!("repos/lrocha/homelab/{suffix}"),
            },
        ];
        if input.is_some() {
            argv.extend(["--input".into(), "-".into()]);
        }
        self.enqueue(CommandStep {
            argv,
            input: input.as_ref().map(canonical_bytes),
            response: Ok(serde_json::to_vec(&response).unwrap()),
            timeout: 30.0,
        });
    }

    fn main_ref(&self, head: &str) {
        self.api(
            "GET",
            "git/ref/heads/main",
            None,
            json!({
                "ref": "refs/heads/main", "object": {"type":"commit", "sha":head},
            }),
        );
    }

    fn main(&self, head: &str) {
        self.main_ref(head);
        self.git(
            Some(self.canonical()),
            &["rev-parse", "--verify", &format!("{head}^{{commit}}")],
            None,
            Ok(head.as_bytes().to_vec()),
        );
    }

    fn fetch_main(&self, commit: &str) {
        self.git(
            Some(self.canonical()),
            &[
                "-c",
                "credential.helper=!/usr/bin/gh auth git-credential",
                "fetch",
                "--quiet",
                "--no-tags",
                "--no-write-fetch-head",
                "--",
                REMOTE,
                commit,
            ],
            None,
            Ok(vec![]),
        );
    }

    fn branch_heads(&self, repo: &Path, output: &str) {
        self.git(
            Some(repo),
            &[
                "-c",
                "credential.helper=!/usr/bin/gh auth git-credential",
                "ls-remote",
                "--heads",
                "--",
                REMOTE,
            ],
            None,
            Ok(output.as_bytes().to_vec()),
        );
    }

    fn jenkins(&self, action: &str, args: &[&str], response: PublicationResult<Vec<u8>>) {
        let mut argv = vec![
            self.port.config.jenkins_binary.display().to_string(),
            "--jenkins-config".into(),
            self.port.config.jenkins_config.display().to_string(),
            format!("jenkins.{action}"),
        ];
        argv.extend(args.iter().map(|arg| (*arg).into()));
        self.enqueue(CommandStep {
            argv,
            input: None,
            response,
            timeout: 20.0,
        });
    }

    fn observation(&self, queue: Vec<Value>, builds: Vec<Value>) {
        self.jenkins(
            "queue-list",
            &[],
            Ok(serde_json::to_vec(&json!({"items":queue})).unwrap()),
        );
        self.jenkins(
            "recent-builds",
            &[&self.port.config.jenkins_job, "50"],
            Ok(serde_json::to_vec(&json!({"builds":builds})).unwrap()),
        );
    }

    fn action_path(&self, name: &str) -> PathBuf {
        self.port
            .config
            .state_root
            .join("actions")
            .join(ACTION)
            .join(name)
    }

    fn preparation_fetch(&self, remote_main: &str) -> PathBuf {
        let repo = self.action_path("quarantine");
        self.git(
            None,
            &["init", "--bare", &repo.display().to_string()],
            None,
            Ok(vec![]),
        );
        self.main(remote_main);
        self.git(
            Some(&repo),
            &[
                "-c",
                "credential.helper=!/usr/bin/gh auth git-credential",
                "fetch",
                "--quiet",
                "--no-tags",
                "--no-recurse-submodules",
                "--",
                REMOTE,
                remote_main,
                CANDIDATE,
                BASE,
            ],
            None,
            Ok(vec![]),
        );
        repo
    }

    fn preparation_ancestry(&self, repo: &Path, remote_main: &str) {
        self.git(
            Some(repo),
            &["rev-parse", &format!("{CANDIDATE}^{{tree}}")],
            None,
            Ok(TREE.as_bytes().to_vec()),
        );
        for descendant in [CANDIDATE, remote_main] {
            self.git(
                Some(repo),
                &["merge-base", "--all", BASE, descendant],
                None,
                Ok(BASE.as_bytes().to_vec()),
            );
        }
    }
}

impl Drop for DeliveryFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn valid_merge() -> Value {
    let verification = json!({
        "result": "SUCCESS", "candidate_commit": CANDIDATE, "candidate_tree": TREE,
        "gate_manifest_sha256": "e".repeat(64), "cleanup_confirmed": true,
    });
    let mut request = merge_request(CANDIDATE, TREE, verification);
    request["integration_base"] = json!(BASE);
    request["prepare_action_id"] = json!(PREPARE);
    request
}

fn preparation_request() -> Value {
    json!({
        "action_id": ACTION, "workflow_id": PREPARE, "project_alias": "homelab",
        "source_task_id": CORRELATION, "source_assignment_id": CANCEL,
        "source_sha256": "e".repeat(64),
        "candidate_commit": CANDIDATE, "candidate_tree": TREE, "base_revision": BASE,
    })
}

fn verify_request() -> Value {
    json!({
        "action_id": ACTION, "workflow_id": PREPARE, "project_alias": "homelab",
        "candidate_commit": CANDIDATE, "candidate_tree": TREE, "integration_base": BASE,
        "gate_manifest_sha256": "e".repeat(64), "correlation_id": CORRELATION,
        "prepare_action_id": PREPARE,
    })
}

fn cancel_request() -> Value {
    json!({
        "action_id": CANCEL, "workflow_id": PREPARE, "project_alias": "homelab",
        "target_kind": "verify", "target_action_id": ACTION, "target_request": verify_request(),
    })
}

#[test]
fn source_head_fetches_only_the_observed_object_and_rechecks_local_identity() {
    for verified in [BASE, ADVANCED] {
        let mut fixture = DeliveryFixture::new();
        fixture.main_ref(BASE);
        let argument = format!("{BASE}^{{commit}}");
        fixture.git(
            Some(fixture.canonical()),
            &["rev-parse", "--verify", &argument],
            None,
            Err(PublicationError::new("fixture_object_missing")),
        );
        fixture.fetch_main(BASE);
        fixture.git(
            Some(fixture.canonical()),
            &["rev-parse", "--verify", &argument],
            None,
            Ok(verified.as_bytes().to_vec()),
        );
        let result = fixture.port.source_head("homelab");
        if verified == BASE {
            assert_eq!(result.unwrap(), BASE);
        } else {
            assert_eq!(
                result.unwrap_err().to_string(),
                "Configured source object identity changed"
            );
        }
        fixture.assert_finished();
    }
}

#[test]
fn source_head_rejects_a_noncommit_or_wrong_remote_ref_before_git() {
    for (reference, kind) in [("refs/heads/main", "tag"), ("refs/heads/side", "commit")] {
        let mut fixture = DeliveryFixture::new();
        fixture.api(
            "GET",
            "git/ref/heads/main",
            None,
            json!({"ref":reference, "object":{"type":kind,"sha":BASE}}),
        );
        assert_eq!(
            fixture.port.source_head("homelab").unwrap_err().to_string(),
            "Invalid source ref"
        );
        fixture.assert_finished();
    }
    let mut fixture = DeliveryFixture::new();
    assert_eq!(
        fixture.port.source_head("foreign").unwrap_err().to_string(),
        "Unconfigured source project"
    );
    fixture.assert_finished();
}

#[test]
fn preparation_rejects_author_tree_drift_and_unrelated_ancestry_before_writing_the_binding() {
    for drift_tree in [true, false] {
        let mut fixture = DeliveryFixture::new();
        let repo = fixture.preparation_fetch(BASE);
        let observed = if drift_tree { ADVANCED } else { TREE };
        fixture.git(
            Some(&repo),
            &["rev-parse", &format!("{CANDIDATE}^{{tree}}")],
            None,
            Ok(observed.as_bytes().to_vec()),
        );
        if !drift_tree {
            fixture.git(
                Some(&repo),
                &["merge-base", "--all", BASE, CANDIDATE],
                None,
                Ok(ADVANCED.as_bytes().to_vec()),
            );
        }
        let error = fixture
            .port
            .prepare_candidate(&preparation_request(), &lease_ok)
            .unwrap_err();
        let expected = if drift_tree {
            "Author candidate tree mismatch"
        } else {
            "Author candidate and trusted main must descend from the supplied base"
        };
        assert_eq!(error.to_string(), expected);
        assert!(!fixture.action_path("integration.json").exists());
        assert!(!fixture.action_path("candidate.bundle").exists());
        fixture.assert_finished();
    }
}

#[test]
fn preparation_distinguishes_a_merge_conflict_from_bad_or_unavailable_observation() {
    for (reply, expected_error) in [
        (Ok(format!("0\0{TREE}\0").into_bytes()), None),
        (
            Ok(b"partial".to_vec()),
            Some("Malformed trusted merge observation"),
        ),
        (
            Ok(format!("1\0{TREE}\0unresolved\0").into_bytes()),
            Some("Ambiguous trusted merge observation"),
        ),
        (
            Err(PublicationError::new("fixture_git_unavailable")),
            Some("fixture_git_unavailable"),
        ),
    ] {
        let mut fixture = DeliveryFixture::new();
        let repo = fixture.preparation_fetch(ADVANCED);
        fixture.preparation_ancestry(&repo, ADVANCED);
        fixture.git(
            Some(&repo),
            &[
                "-c",
                "core.hooksPath=/dev/null",
                "merge-tree",
                "--write-tree",
                "--stdin",
                "--no-messages",
            ],
            Some(format!("{ADVANCED} {CANDIDATE}\n").as_bytes()),
            reply,
        );
        let result = fixture
            .port
            .prepare_candidate(&preparation_request(), &lease_ok);
        if let Some(expected) = expected_error {
            assert_eq!(result.unwrap_err().to_string(), expected);
        } else {
            let conflict = result.unwrap();
            assert_eq!(conflict["status"], "main_changed");
            assert_eq!(conflict["reason"], "source_conflict");
            assert_eq!(conflict["expected_main"], ADVANCED);
        }
        assert!(!fixture.action_path("integration.json").exists());
        assert!(!fixture.action_path("prepared.json").exists());
        fixture.assert_finished();
    }
}

#[test]
fn branch_resolution_checks_remote_ancestry_and_leaves_ambiguous_candidates_detached() {
    let mut fixture = DeliveryFixture::new();
    let repo = fixture.root.join("quarantine");
    let heads = format!("{CANDIDATE}\trefs/heads/feature/codex\n{CANDIDATE}\trefs/heads/forge/external-candidate-ephemeral\n");
    fixture.branch_heads(&repo, &heads);
    let scoped = fixture
        .port
        .resolve_branch_scope(&repo, REMOTE, BASE, CANDIDATE, CANDIDATE, None, &lease_ok)
        .unwrap();
    assert_eq!(
        scoped,
        (
            Some("feature/codex".into()),
            format!("branch/{}", canonical_branch_slug("feature/codex").unwrap()),
        )
    );
    fixture.branch_heads(
        &repo,
        &format!("{heads}{CANDIDATE}\trefs/heads/feature/agy\n"),
    );
    assert_eq!(
        fixture
            .port
            .resolve_branch_scope(&repo, REMOTE, BASE, CANDIDATE, CANDIDATE, None, &lease_ok)
            .unwrap(),
        (None, "detached".into())
    );
    fixture.branch_heads(&repo, &format!("{ADVANCED}\trefs/heads/feature/codex\n"));
    fixture.git(
        Some(&repo),
        &[
            "-c",
            "credential.helper=!/usr/bin/gh auth git-credential",
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-recurse-submodules",
            "--",
            REMOTE,
            ADVANCED,
        ],
        None,
        Ok(vec![]),
    );
    fixture.git(
        Some(&repo),
        &["merge-base", "--is-ancestor", CANDIDATE, ADVANCED],
        None,
        Err(PublicationError::new("fixture_no_ancestry")),
    );
    let error = fixture
        .port
        .resolve_branch_scope(
            &repo,
            REMOTE,
            BASE,
            CANDIDATE,
            CANDIDATE,
            Some("feature/codex"),
            &lease_ok,
        )
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "Candidate commit is not on requested source branch"
    );
    fixture.assert_finished();
}

#[test]
fn verify_rejects_branch_scope_and_profile_mismatches_before_spool_creation() {
    for (extra, value, expected) in [
        (
            "branch_scope",
            Value::Null,
            "CI submission requires a trusted branch_scope or source_branch",
        ),
        (
            "source_branch",
            json!("feature/codex"),
            "CI submission branch_scope does not match source_branch",
        ),
        (
            "verification_profile",
            json!("forge-sdlc-jenkins-v2"),
            "CI verification profile changed",
        ),
    ] {
        let mut fixture = DeliveryFixture::new();
        let mut request = verify_request();
        request["branch_scope"] = json!("detached");
        request[extra] = value;
        assert_eq!(
            fixture
                .port
                .verify(&request, &lease_ok)
                .unwrap_err()
                .to_string(),
            expected
        );
        assert!(!fixture.port.config.spool_root.exists());
        assert!(!fixture.action_path("jenkins.json").exists());
        fixture.assert_finished();
    }
}

#[test]
fn merge_rejects_gate_identity_mismatches_before_any_publication_command() {
    for field in [
        "candidate_commit",
        "candidate_tree",
        "gate_manifest_sha256",
        "result",
    ] {
        let mut fixture = DeliveryFixture::new();
        fixture.main(BASE);
        let mut request = valid_merge();
        request["verification"][field] = json!("mismatch");
        let error = fixture.port.merge(&request, &lease_ok).unwrap_err();
        assert_eq!(
            error.to_string(),
            "Merge lacks an exact-source successful verification"
        );
        fixture.assert_finished();
    }
}

#[test]
fn merge_reobserves_advanced_main_before_deciding_replay_or_new_review() {
    for already_merged in [false, true] {
        let mut fixture = DeliveryFixture::new();
        fixture.main(ADVANCED);
        fixture.fetch_main(ADVANCED);
        fixture.git(
            Some(fixture.canonical()),
            &[
                "rev-list",
                "--max-count=1",
                "--count",
                CANDIDATE,
                "--not",
                ADVANCED,
            ],
            None,
            Ok(if already_merged {
                b"0\n".to_vec()
            } else {
                b"1\n".to_vec()
            }),
        );
        let outcome = fixture.port.merge(&valid_merge(), &lease_ok).unwrap();
        assert_eq!(
            outcome["status"],
            if already_merged {
                "merged"
            } else {
                "main_changed"
            }
        );
        assert_eq!(outcome["receipt"]["observed_main"], ADVANCED);
        assert_eq!(outcome["receipt"]["candidate_commit"], CANDIDATE);
        fixture.assert_finished();
    }
}

#[test]
fn merge_checks_remote_candidate_and_reobserves_main_after_publishing_the_reviewed_ref() {
    for outcome in [
        "remote_changed",
        "main_changed",
        "pending",
        "merged",
        "invalid_readback",
    ] {
        let mut fixture = DeliveryFixture::new();
        fixture.main(BASE);
        fixture.git(
            Some(fixture.canonical()),
            &["rev-parse", &format!("{CANDIDATE}^{{tree}}")],
            None,
            Ok(TREE.as_bytes().to_vec()),
        );
        fixture.git(
            Some(fixture.canonical()),
            &[
                "-c",
                "credential.helper=!/usr/bin/gh auth git-credential",
                "push",
                "--porcelain",
                "--no-verify",
                "--",
                REMOTE,
                &format!("{CANDIDATE}:refs/heads/forge/external-candidate-{PREPARE}"),
            ],
            None,
            Ok(vec![]),
        );
        let remote_tree = if outcome == "remote_changed" {
            ADVANCED
        } else {
            TREE
        };
        fixture.api(
            "GET",
            &format!("git/commits/{CANDIDATE}"),
            None,
            json!({"sha": CANDIDATE, "tree":{"sha":remote_tree}}),
        );
        if outcome != "remote_changed" {
            fixture.main(if outcome == "main_changed" {
                ADVANCED
            } else {
                BASE
            });
        }
        if matches!(outcome, "pending" | "merged" | "invalid_readback") {
            fixture.update_main();
            if outcome == "invalid_readback" {
                fixture.api("GET", "git/ref/heads/main", None, json!({"ref":"wrong"}));
            } else {
                fixture.main(if outcome == "merged" { CANDIDATE } else { BASE });
            }
        }
        let result = fixture.port.merge(&valid_merge(), &lease_ok);
        if outcome == "remote_changed" {
            assert_eq!(
                result.unwrap_err().to_string(),
                "Remote candidate identity changed"
            );
        } else {
            assert_eq!(
                result.unwrap()["status"],
                if outcome == "invalid_readback" {
                    "pending"
                } else {
                    outcome
                }
            );
        }
        fixture.assert_finished();
    }
}

#[path = "verification_workflow_tests.rs"]
mod verification_workflow_tests;

#[test]
fn cancellation_preserves_uncertain_submission_until_jenkins_proves_queue_removal() {
    let mut fixture = DeliveryFixture::new();
    let submission = fixture.port.config.spool_root.join(ACTION);
    std::fs::create_dir_all(&submission).unwrap();
    durable_json(
        &fixture.action_path("jenkins.json"),
        &json!({"post_started":true,"queue_id":7}),
        0o600,
    )
    .unwrap();
    let target = verify_request();
    let parameters = fixture.port.parameters(&target).unwrap();
    let job = fixture.port.config.jenkins_job.clone();
    fixture.observation(
        vec![json!({"id":7,"parameters":parameters,"job":job})],
        vec![],
    );
    fixture.jenkins("cancel", &["7"], Ok(b"cancelled=true\n".to_vec()));
    let pending = fixture.port.cancel(&cancel_request(), &lease_ok).unwrap();
    assert_eq!(pending["status"], "pending");
    assert_eq!(pending["receipt"]["queue_id"], 7);
    let marker: Value =
        serde_json::from_slice(&std::fs::read(submission.join("cancelled")).unwrap()).unwrap();
    assert_eq!(marker["cancel_action_id"], CANCEL);
    fixture.assert_finished();

    for (ack, status) in [("false", "pending"), ("true", "cancelled")] {
        fixture.observation(vec![], vec![]);
        fixture.jenkins(
            "queue",
            &["7"],
            Ok(format!("queue_id=7\ncancelled={ack}\nbuild_number=not_reported\n").into_bytes()),
        );
        let receipt = fixture.port.cancel(&cancel_request(), &lease_ok).unwrap();
        assert_eq!(receipt["status"], status);
        if status == "cancelled" {
            assert_eq!(receipt["receipt"]["process_started"], false);
            assert_eq!(receipt["receipt"]["target_action_id"], ACTION);
        }
        fixture.assert_finished();
    }
}

#[test]
fn cancellation_does_not_infer_cleanup_from_a_finished_jenkins_build() {
    let mut fixture = DeliveryFixture::new();
    let parameter = fixture.port.parameters(&verify_request()).unwrap();
    let job = fixture.port.config.jenkins_job.clone();
    fixture.observation(
        vec![],
        vec![json!({"number":13,"queue_id":7,"building":true,"parameters":parameter})],
    );
    fixture.jenkins(
        "stop-build",
        &[&job, "13"],
        Ok(b"stop_requested=true\n".to_vec()),
    );
    let stopping = fixture.port.cancel(&cancel_request(), &lease_ok).unwrap();
    assert_eq!(stopping["status"], "pending");
    assert_eq!(stopping["receipt"]["build_number"], 13);

    fixture.observation(
        vec![],
        vec![json!({"number":13,"queue_id":7,"building":false,"parameters":parameter})],
    );
    let stopped = fixture.port.cancel(&cancel_request(), &lease_ok).unwrap();
    assert_eq!(stopped["status"], "pending");
    assert!(stopped["receipt"]["cleanup_confirmed"].is_null());
    assert_eq!(
        stopped["summary"],
        "Jenkins stopped; waiting for the trusted process cleanup receipt."
    );
    fixture.assert_finished();
}

#[path = "candidate_workflow_tests.rs"]
mod candidate_workflow_tests;

#[path = "worker_flow_tests.rs"]
mod worker_flow_tests;

#[path = "release_baseline_tests.rs"]
mod release_baseline;

#[path = "merge_line_coverage_tests.rs"]
mod line_coverage;
