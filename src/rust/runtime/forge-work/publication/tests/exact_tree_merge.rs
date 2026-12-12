//! Closed Git and REST fixtures for the public exact-tree merge provider.
use forge_work::publication::merge::{merge_sha, GitHubExactTreeMergeProvider, MergeProviderPort};
use forge_work::publication::publication_clients::{
    CommandExecutor, GitHubPullRequestClient, GitRepositoryProvider, ProviderError,
    PublicationError, PublicationResult,
};
use forge_work::publication::publication_config::{parse_config, PublicationConfig};
use forge_work::worker::review_candidate::ReviewedCandidateProvider;
use forge_work::worker::review_job::{gate_manifest_sha256, gate_source_digest};
use forge_work::worker::review_ports::{HostedChecksPort, HostedReportData, ReviewError};
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

const REPOSITORY: &str = "fixture/project";
const REVIEW: &str = "78000000-0000-4000-8000-000000000001";
const WORKFLOW: &str = "78000000-0000-4000-8000-000000000002";
const MERGE: &str = "78000000-0000-4000-8000-000000000003";
const TASK: &str = "78000000-0000-4000-8000-000000000004";
const ATTEMPT: &str = "78000000-0000-4000-8000-000000000005";
const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const TREE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const BASE: &str = "cccccccccccccccccccccccccccccccccccccccc";
const ADVANCED: &str = "dddddddddddddddddddddddddddddddddddddddd";
const DATE: &str = "2026-12-03T12:12:13Z";

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("forge-exact-merge-{}", Uuid::new_v4()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .unwrap();
        Self(path)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn config(path: &Path) -> PublicationConfig {
    let worker = forge_work::worker::config::parse_config(&json!({
        "worker_id":"fixture-worker","owner":"fixture-owner",
        "database":{"host":"/run/postgresql","port":5432,"name":"forge_agent","user":"fixture"},
        "account":{"user":"fixture","uid":1000,"gid":1000,"home":path.join("home")},
        "workspace_root":path.join("workspaces"),"state_root":path.join("state"),
        "projects":{"homelab":path.join("repo")},
        "profiles":{"codex-primary":{"backend":"codex","model":"fixture","modes":["plan"]}},
        "binaries":{"codex":"/usr/bin/false"},"autonomous_projects":["homelab"]
    }))
    .unwrap();
    parse_config(
        &json!({
            "worker_config":path.join("worker.json"),"repositories":{"homelab":REPOSITORY},
            "github_config_dir":path.join("home/.config/gh"), "merge_enabled":true,
            "hosted_provider":"jenkins", "jenkins_delivery_config":path.join("jenkins.json"),
        }),
        &worker,
        None,
    )
    .unwrap()
}

struct Step {
    argv: Vec<String>,
    input: Option<Value>,
    response: PublicationResult<Vec<u8>>,
}

#[derive(Clone, Default)]
struct Commands(Arc<Mutex<VecDeque<Step>>>);

impl Commands {
    fn git(&self, repo: &Path, args: &[&str], response: PublicationResult<Vec<u8>>) {
        let mut argv = [
            "/usr/bin/git",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "commit.gpgSign=false",
            "-c",
            "credential.helper=",
            "-C",
        ]
        .map(str::to_string)
        .to_vec();
        argv.push(repo.to_string_lossy().into_owned());
        argv.extend(args.iter().map(|arg| arg.to_string()));
        self.0.lock().unwrap().push_back(Step {
            argv,
            input: None,
            response,
        });
    }

    fn gh(
        &self,
        verb: &str,
        endpoint: &str,
        input: Option<Value>,
        response: PublicationResult<Value>,
    ) {
        let mut argv = [
            "/usr/bin/gh",
            "api",
            "--hostname",
            "github.com",
            "--method",
            verb,
            "--header",
            "Accept: application/vnd.github+json",
        ]
        .map(str::to_string)
        .to_vec();
        argv.push(match endpoint {
            "" => format!("repos/{REPOSITORY}"),
            "graphql" => "graphql".into(),
            path => format!("repos/{REPOSITORY}/{path}"),
        });
        if input.is_some() {
            argv.extend(["--input".to_string(), "-".to_string()]);
        }
        let response = response.map(|value| serde_json::to_vec(&value).unwrap());
        self.0.lock().unwrap().push_back(Step {
            argv,
            input,
            response,
        });
    }
}

impl CommandExecutor for Commands {
    fn execute(
        &mut self,
        argv: &[String],
        _env: &[(String, String)],
        cwd: Option<&Path>,
        input: Option<&[u8]>,
        timeout: f64,
    ) -> PublicationResult<Vec<u8>> {
        assert!(cwd.is_none());
        assert_eq!(timeout, 60.0);
        let expected = self
            .0
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected merge command {argv:?}"));
        assert_eq!(expected.argv, argv);
        assert_eq!(
            expected.input,
            input.map(|bytes| serde_json::from_slice(bytes).unwrap())
        );
        expected.response
    }
}

struct Checks(Arc<Mutex<VecDeque<&'static str>>>);
impl HostedChecksPort for Checks {
    fn observe(&mut self, job: &Value) -> Result<HostedReportData, ReviewError> {
        assert_eq!(job["candidate_commit"], HEAD);
        let status = self
            .0
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected hosted observation");
        Ok(HostedReportData {
            status: status.to_string(),
            checks: Vec::new(),
            findings: Vec::new(),
            summary: "fixture hosted response".to_string(),
            toolchain: "fixture".to_string(),
        })
    }
}

struct Fixture {
    _scratch: Scratch,
    repo: PathBuf,
    job: Value,
    commands: Commands,
    hosted: Arc<Mutex<VecDeque<&'static str>>>,
    provider: GitHubExactTreeMergeProvider,
}

impl Fixture {
    fn new() -> Self {
        let scratch = Scratch::new();
        let config = config(&scratch.0);
        let commands = Commands::default();
        let git =
            || GitRepositoryProvider::new(config.clone(), Box::new(commands.clone()), None, None);
        let mut candidates = ReviewedCandidateProvider::new(
            config.state_root(),
            json!(config.checks),
            json!(config.required_hosted_checks),
            config.jenkins_verification_profile.clone(),
            config.worker.projects.iter().cloned().collect(),
            Box::new(git()),
            None,
        );
        let repo = candidates.directory(REVIEW).unwrap().join("repository");
        std::fs::create_dir_all(&repo).unwrap();
        let source = gate_source_digest(&BTreeMap::new(), &config.jenkins_verification_profile);
        let gate = gate_manifest_sha256(
            &json!(config.checks),
            &json!(config.required_hosted_checks),
            Some(&source),
        );
        let job = json!({
            "project_alias":"homelab","branch_name":"feature/codex","pr_url":format!("https://github.com/{REPOSITORY}/pull/41"),
            "review_id":REVIEW,"workflow_id":WORKFLOW,"merge_id":MERGE,"task_id":TASK,
            "candidate_commit":HEAD,"gate_manifest_sha256":gate,
            "required_hosted_checks":config.required_hosted_checks.iter().map(|row|row[2].as_str()).collect::<Vec<_>>(),
        });
        candidates
            .record(
                &job,
                &json!({
                    "review_id":REVIEW,"task_id":TASK,"attempt_id":ATTEMPT,
                    "gate_manifest_sha256":gate,"gate_source_sha256":source,"candidate_commit":HEAD,
                    "workspace_digest":"e".repeat(64),"checks_passed":true,
                }),
            )
            .unwrap();
        let hosted = Arc::new(Mutex::new(VecDeque::new()));
        let provider = GitHubExactTreeMergeProvider {
            config: config.clone(),
            client: GitHubPullRequestClient::new(config.clone(), Box::new(commands.clone())),
            git: git(),
            candidates,
            hosted: Box::new(Checks(hosted.clone())),
            require_clear_main: None,
            now: Box::new(|| DATE.to_string()),
        };
        Self {
            _scratch: scratch,
            repo,
            job,
            commands,
            hosted,
            provider,
        }
    }

    fn pr(&self, state: &str, ref_name: &str) {
        self.commands.gh(
            "GET",
            "pulls/41",
            None,
            Ok(json!({
                "number":41,"state":state,"merged_at":null,"html_url":self.job["pr_url"],
                "base":{"ref":"main","repo":{"full_name":REPOSITORY}},
                "head":{"ref":ref_name,"sha":HEAD,"repo":{"full_name":REPOSITORY}},
            })),
        );
    }

    fn candidate(&self, remote_tree: &str) {
        self.commands.git(
            &self.repo,
            &["rev-parse", "HEAD"],
            Ok(HEAD.as_bytes().to_vec()),
        );
        self.commands.git(
            &self.repo,
            &["status", "--porcelain", "--untracked-files=all"],
            Ok(vec![]),
        );
        self.commands.git(
            &self.repo,
            &["ls-tree", "-r", "--full-tree", "-z", HEAD],
            Ok(vec![]),
        );
        self.commands.git(
            &self.repo,
            &["rev-parse", &format!("{HEAD}^{{tree}}")],
            Ok(TREE.as_bytes().to_vec()),
        );
        self.commands.gh(
            "GET",
            &format!("git/commits/{HEAD}"),
            None,
            Ok(json!({"sha":HEAD,"tree":{"sha":remote_tree}})),
        );
    }

    fn main(&self, sha: &str) {
        self.commands.gh(
            "GET",
            "git/ref/heads/main",
            None,
            Ok(json!({"ref":"refs/heads/main","object":{"type":"commit","sha":sha}})),
        );
    }

    fn before_write(&self, main: &str) {
        self.pr("open", "feature/codex");
        self.hosted.lock().unwrap().push_back("passed");
        self.candidate(TREE);
        self.main(main);
    }

    fn prepare(&mut self) -> Value {
        self.before_write(BASE);
        self.commands.git(
            &self.repo,
            &["merge-base", "--is-ancestor", BASE, HEAD],
            Ok(vec![]),
        );
        self.provider.prepare(&self.job).unwrap()
    }

    fn merge_commit_response(&self, intent: &Value, parents: Value) {
        self.commands.gh(
            "POST",
            "git/commits",
            Some(intent["commit_payload"].clone()),
            Ok(json!({
                "sha":intent["merge_commit"],"tree":{"sha":TREE},"parents":parents,
            })),
        );
    }

    fn update_main(&self, intent: &Value, response: PublicationResult<Value>) {
        let commit = &intent["merge_commit"];
        self.commands.gh(
            "GET",
            "",
            None,
            Ok(json!({"full_name":REPOSITORY,"node_id":"repo-node"})),
        );
        self.commands.gh("POST","graphql",Some(json!({"query":"mutation ForgeUpdateMain($input:UpdateRefsInput!){updateRefs(input:$input){clientMutationId}}","variables":{"input":{
            "clientMutationId":commit,"repositoryId":"repo-node","refUpdates":[{
                "name":"refs/heads/main","beforeOid":BASE,"afterOid":commit,"force":false
            }]
        }}})),response.map(|_|json!({"data":{"updateRefs":{"clientMutationId":commit}}})));
    }

    fn object(&self, oid: &str, object: Value) {
        self.commands.gh("POST","graphql",Some(json!({"query":"query ForgeMergeObject($owner:String!,$repo:String!,$oid:GitObjectID!){repository(owner:$owner,name:$repo){nameWithOwner object(oid:$oid){__typename oid}}}","variables":{"owner":"fixture","repo":"project","oid":oid}})),
            Ok(json!({"data":{"repository":{"nameWithOwner":REPOSITORY,"object":object}}})));
    }

    fn compare(&self, intent: &Value, status: &str, merge_base: &str) {
        let merge = intent["merge_commit"].as_str().unwrap();
        self.object(merge, json!({"__typename":"Commit","oid":merge}));
        self.commands.gh(
            "GET",
            &format!("compare/{merge}...{ADVANCED}"),
            None,
            Ok(json!({
                "status":status,"base_commit":{"sha":merge},"merge_base_commit":{"sha":merge_base},
            })),
        );
    }

    fn complete(&self) {
        assert!(self.commands.0.lock().unwrap().is_empty());
        assert!(self.hosted.lock().unwrap().is_empty());
    }
}

fn check(error: ProviderError, code: &str) {
    assert!(
        matches!(error,ProviderError::Publication(ref error) if error.code()==code),
        "{error:?}"
    );
}

fn allow() -> Result<(), PublicationError> {
    Ok(())
}

#[test]
fn frozen_exact_tree_is_rechecked_then_merged_by_nonforcing_reference_update() {
    let mut fixture = Fixture::new();
    let intent = fixture.prepare();
    assert_eq!(intent["candidate_tree"], TREE);
    assert_eq!(intent["candidate_commit"], HEAD);
    assert_eq!(intent["expected_main"], BASE);
    assert_eq!(intent["commit_payload"]["parents"], json!([BASE, HEAD]));
    assert_eq!(intent["commit_payload"]["author"]["date"], DATE);
    assert_eq!(
        intent["merge_commit"],
        merge_sha(&intent["commit_payload"]).unwrap()
    );
    assert_eq!(
        fixture
            .provider
            .validate_intent(&fixture.job, &intent)
            .unwrap(),
        intent
    );

    fixture.before_write(BASE);
    fixture.merge_commit_response(&intent, json!([{"sha":BASE},{"sha":HEAD}]));
    fixture.update_main(&intent, Ok(json!({})));
    fixture.main(intent["merge_commit"].as_str().unwrap());
    fixture
        .provider
        .apply(&fixture.job, &intent, &allow)
        .unwrap();
    fixture.complete();
}

#[test]
fn changed_local_or_remote_source_and_main_never_authorize_mutation() {
    let mut fixture = Fixture::new();
    let intent = fixture.prepare();
    fixture.before_write(ADVANCED);
    check(
        fixture
            .provider
            .apply(&fixture.job, &intent, &allow)
            .unwrap_err(),
        "merge_main_requires_reverification",
    );

    fixture.pr("open", "feature/codex");
    fixture.hosted.lock().unwrap().push_back("passed");
    fixture.candidate(ADVANCED);
    check(
        fixture
            .provider
            .apply(&fixture.job, &intent, &allow)
            .unwrap_err(),
        "merge_remote_candidate_changed",
    );

    fixture.pr("open", "feature/codex");
    fixture.hosted.lock().unwrap().push_back("passed");
    fixture.commands.git(
        &fixture.repo,
        &["rev-parse", "HEAD"],
        Ok(HEAD.as_bytes().to_vec()),
    );
    fixture.commands.git(
        &fixture.repo,
        &["status", "--porcelain", "--untracked-files=all"],
        Ok(b"?? local-only\n".to_vec()),
    );
    check(
        fixture
            .provider
            .apply(&fixture.job, &intent, &allow)
            .unwrap_err(),
        "verified_source_changed",
    );
    fixture.complete();
}

#[test]
fn missing_independent_gates_closed_pr_or_duplicate_check_names_stop_before_acquisition() {
    let mut fixture = Fixture::new();
    fixture.pr("closed", "feature/codex");
    check(
        fixture.provider.prepare(&fixture.job).unwrap_err(),
        "merge_pull_request_changed",
    );
    fixture.pr("open", "feature/other");
    check(
        fixture.provider.prepare(&fixture.job).unwrap_err(),
        "pull_request_identity_changed",
    );
    fixture.pr("open", "feature/codex");
    fixture.hosted.lock().unwrap().push_back("pending");
    check(
        fixture.provider.prepare(&fixture.job).unwrap_err(),
        "merge_hosted_checks_not_green",
    );

    let mut job = fixture.job.clone();
    let checks = job["required_hosted_checks"].as_array_mut().unwrap();
    checks.push(checks[0].clone());
    fixture.pr("open", "feature/codex");
    check(
        fixture.provider.prepare(&job).unwrap_err(),
        "merge_hosted_checks_not_green",
    );
    fixture.complete();
}

#[test]
fn response_requires_exact_parent_rows_before_writing_main() {
    for parents in [
        json!([{"sha":HEAD},{"sha":BASE}]),
        json!([{"sha":BASE},null,{"sha":HEAD}]),
    ] {
        let mut fixture = Fixture::new();
        let intent = fixture.prepare();
        fixture.before_write(BASE);
        fixture.merge_commit_response(&intent, parents);
        check(
            fixture
                .provider
                .apply(&fixture.job, &intent, &allow)
                .unwrap_err(),
            "merge_commit_response_changed",
        );
        fixture.complete();
    }
}

#[test]
fn lease_loss_after_commit_creation_cannot_move_main() {
    let mut fixture = Fixture::new();
    let intent = fixture.prepare();
    fixture.before_write(BASE);
    fixture.merge_commit_response(&intent, json!([{"sha":BASE},{"sha":HEAD}]));
    let renewals = std::sync::atomic::AtomicUsize::new(0);
    let require = || {
        if renewals.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= 2 {
            Err(PublicationError::new("merge_lease_lost"))
        } else {
            Ok(())
        }
    };
    check(
        fixture
            .provider
            .apply(&fixture.job, &intent, &require)
            .unwrap_err(),
        "merge_lease_lost",
    );
    fixture.complete();
}

#[test]
fn acknowledgement_loss_requires_descendant_proof_and_does_not_repeat_a_write() {
    let mut fixture = Fixture::new();
    let intent = fixture.prepare();
    let merge = intent["merge_commit"].as_str().unwrap();
    fixture.before_write(BASE);
    fixture.merge_commit_response(&intent, json!([{"sha":BASE},{"sha":HEAD}]));
    fixture.update_main(
        &intent,
        Err(PublicationError::new("uncertain_reference_ack")),
    );
    check(
        fixture
            .provider
            .apply(&fixture.job, &intent, &allow)
            .unwrap_err(),
        "uncertain_reference_ack",
    );

    fixture.main(BASE);
    assert!(!fixture.provider.reconcile(&fixture.job, &intent).unwrap());
    fixture.main(ADVANCED);
    fixture.compare(&intent, "ahead", BASE);
    check(
        fixture
            .provider
            .reconcile(&fixture.job, &intent)
            .unwrap_err(),
        "merge_comparison_unconfirmed",
    );
    for (status, common) in [("diverged", BASE), ("behind", ADVANCED)] {
        fixture.main(ADVANCED);
        fixture.compare(&intent, status, common);
        assert!(!fixture.provider.reconcile(&fixture.job, &intent).unwrap());
    }
    fixture.main(ADVANCED);
    fixture.compare(&intent, "ahead", merge);
    assert!(fixture.provider.reconcile(&fixture.job, &intent).unwrap());
    fixture.complete();
}

#[test]
fn durable_intent_rejects_body_shape_parent_metadata_or_id_drift_at_admission() {
    let mut fixture = Fixture::new();
    let intent = fixture.prepare();
    for (field, value) in [
        ("unexpected", json!(true)),
        ("merge_commit", json!(ADVANCED)),
        ("gate_manifest_sha256", json!("f".repeat(64))),
    ] {
        let mut altered = intent.clone();
        altered[field] = value;
        check(
            fixture
                .provider
                .apply(&fixture.job, &altered, &allow)
                .unwrap_err(),
            "merge_intent_changed",
        );
    }
    let mut altered = intent;
    altered["commit_payload"]["author"]["name"] = json!("Other author");
    check(
        fixture
            .provider
            .apply(&fixture.job, &altered, &allow)
            .unwrap_err(),
        "merge_intent_changed",
    );
    fixture.complete();
}

#[test]
fn absent_planned_commit_after_main_advances_is_an_observed_non_merge() {
    let mut f = Fixture::new();
    let intent = f.prepare();
    f.main(ADVANCED);
    f.object(intent["merge_commit"].as_str().unwrap(), Value::Null);
    assert!(!f.provider.reconcile(&f.job, &intent).unwrap());
    f.complete();
}

#[test]
fn order_three_quarantine_holds_native_main_before_ref_update() {
    let mut fixture = Fixture::new();
    let intent = fixture.prepare();
    fixture.before_write(BASE);
    fixture.merge_commit_response(&intent, json!([{"sha":BASE},{"sha":HEAD}]));
    fixture.provider.require_clear_main = Some(Box::new(|job| {
        assert_eq!(job["project_alias"], "homelab");
        Err(PublicationError::new("main_quarantined"))
    }));
    check(
        fixture
            .provider
            .apply(&fixture.job, &intent, &allow)
            .unwrap_err(),
        "main_quarantined",
    );
    fixture.complete();
}
