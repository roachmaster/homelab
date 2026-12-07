use super::*;
use crate::publication::publication_clients::PublicationResult;
use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex};

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OTHER_HEAD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const REPOSITORY: &str = "fixture/project";
const PR_URL: &str = "https://github.com/fixture/project/pull/24";
const PR_API: &str = "repos/fixture/project/pulls/24";
const WORKFLOW: &str = "Rust";
const WORKFLOW_PATH: &str = ".github/workflows/rust.yml";

#[derive(Debug)]
struct Exchange {
    path: String,
    timeout_seconds: u32,
    result: PublicationResult<Vec<u8>>,
}

#[derive(Clone)]
struct GhScript(Arc<Mutex<VecDeque<Exchange>>>);

impl GhScript {
    fn assert_exhausted(&self) {
        let remaining = self.0.lock().unwrap();
        assert!(
            remaining.is_empty(),
            "unobserved GitHub requests: {remaining:?}"
        );
    }
}

impl CommandExecutor for GhScript {
    fn execute(
        &mut self,
        argv: &[String],
        env: &[(String, String)],
        cwd: Option<&Path>,
        data: Option<&[u8]>,
        timeout_seconds: f64,
    ) -> PublicationResult<Vec<u8>> {
        let step = self
            .0
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| panic!("unscripted GitHub command: {argv:?}"));
        assert_eq!(
            argv,
            [
                "/usr/bin/gh",
                "api",
                "--hostname",
                "github.com",
                "--method",
                "GET",
                "--header",
                "Accept: application/vnd.github+json",
                step.path.as_str(),
            ]
        );
        assert_eq!(timeout_seconds, f64::from(step.timeout_seconds));
        assert!(cwd.is_none());
        assert!(data.is_none());
        assert!(env
            .iter()
            .any(|(key, value)| { key == "GH_CONFIG_DIR" && value == "/srv/home/.config/gh" }));
        step.result
    }
}

fn fixture(
    checks: &[&str],
    exchanges: impl IntoIterator<Item = Exchange>,
) -> (GitHubHostedChecksProvider, GhScript) {
    let worker = crate::worker::config::parse_config(&json!({
        "worker_id": "fixture-worker",
        "owner": "fixture-owner",
        "database": {
            "host": "/run/postgresql",
            "port": 5432,
            "name": "forge_agent",
            "user": "fixture",
        },
        "account": {"user": "fixture", "uid": 1000, "gid": 1000, "home": "/srv/home"},
        "workspace_root": "/srv/workspaces",
        "state_root": "/srv/state",
        "projects": {"homelab": "/srv/source"},
        "profiles": {"codex-primary": {"backend": "codex", "model": "fixture", "modes": ["plan"]}},
        "binaries": {"codex": "/usr/bin/false"},
        "autonomous_projects": ["homelab"],
    }))
    .unwrap();
    let required: Vec<_> = checks
        .iter()
        .map(|check| [WORKFLOW_PATH, WORKFLOW, *check])
        .collect();
    let config = crate::publication::publication_config::parse_config(
        &json!({
            "worker_config": "/srv/worker.json",
            "repositories": {"homelab": REPOSITORY},
            "github_config_dir": "/srv/home/.config/gh",
            "required_hosted_checks": required,
        }),
        &worker,
        None,
    )
    .unwrap();
    let commands = GhScript(Arc::new(Mutex::new(exchanges.into_iter().collect())));
    let provider = GitHubHostedChecksProvider::new(
        config,
        Box::new(commands.clone()),
        Box::new(commands.clone()),
    );
    (provider, commands)
}

fn request() -> Value {
    json!({
        "project_alias": "homelab",
        "target_publication_id": "11111111-1111-4111-8111-111111111111",
        "candidate_commit": HEAD,
        "branch_name": "feature/codex",
        "pr_url": PR_URL,
    })
}

fn pull_request(head: &str) -> Value {
    json!({
        "number": 24,
        "html_url": PR_URL,
        "state": "open",
        "merged_at": null,
        "head": {"ref": "feature/codex", "sha": head, "repo": {"full_name": REPOSITORY}},
        "base": {"ref": "main", "repo": {"full_name": REPOSITORY}},
    })
}

fn workflow(id: i64, attempt: i64) -> Value {
    json!({
        "id": id,
        "run_attempt": attempt,
        "name": WORKFLOW,
        "path": WORKFLOW_PATH,
        "event": "pull_request",
        "head_sha": HEAD,
        "repository": {"full_name": REPOSITORY},
        "status": "completed",
        "conclusion": "success",
    })
}

fn check(run_id: i64, id: i64, name: &str, conclusion: &str) -> Value {
    json!({
        "run_id": run_id,
        "id": id,
        "name": name,
        "head_sha": HEAD,
        "status": "completed",
        "conclusion": conclusion,
    })
}

fn api(path: impl Into<String>, response: Value) -> Exchange {
    Exchange {
        path: path.into(),
        timeout_seconds: 60,
        result: Ok(serde_json::to_vec(&response).unwrap()),
    }
}

fn pr_runs(response: Value) -> Exchange {
    api(
        format!("repos/{REPOSITORY}/actions/runs?head_sha={HEAD}&event=pull_request&per_page=100"),
        response,
    )
}

fn observed_runs(runs: Vec<Value>) -> Exchange {
    pr_runs(json!({"total_count": runs.len(), "workflow_runs": runs}))
}

fn all_runs(runs: Vec<Value>) -> Exchange {
    api(
        format!("repos/{REPOSITORY}/actions/runs?head_sha={HEAD}&per_page=100"),
        json!({"total_count": runs.len(), "workflow_runs": runs}),
    )
}

fn jobs(run_id: i64, response: Value) -> Exchange {
    api(
        format!("repos/{REPOSITORY}/actions/runs/{run_id}/jobs?filter=latest&per_page=100"),
        response,
    )
}

fn observed_jobs(run_id: i64, items: Vec<Value>) -> Exchange {
    jobs(run_id, json!({"total_count": items.len(), "jobs": items}))
}

fn logs(id: i64, result: PublicationResult<Vec<u8>>) -> Exchange {
    Exchange {
        path: format!("repos/{REPOSITORY}/actions/jobs/{id}/logs"),
        timeout_seconds: 120,
        result,
    }
}

fn assert_error(
    provider: &mut GitHubHostedChecksProvider,
    job: &Value,
    commands: &GhScript,
    code: &str,
) {
    match provider.observe(job) {
        Ok(_) => panic!("expected the hosted check observer to return {code}"),
        Err(error) => assert_eq!(error, ReviewError::Code(code.into())),
    }
    commands.assert_exhausted();
}

#[test]
fn rustc_versions_scan_like_the_regex() {
    assert_eq!(
        last_rustc_version(b"noise rustc 1.85.0 more\nrustc 1.86.1\n"),
        Some("1.86.1".to_string())
    );
    assert_eq!(
        last_rustc_version(b"rustc1.2.3 xrustc 9.9.9 _rustc 9.9.9 rustc 1.x rustc 1.2"),
        None
    );
    assert_eq!(last_rustc_version(b"nothing"), None);
}

#[test]
fn the_latest_pr_run_satisfies_multiple_checks_with_one_job_listing() {
    let mut previous_attempt = workflow(17, 1);
    previous_attempt["name"] = json!("Old workflow name");
    let (mut provider, commands) = fixture(
        &["lint", "test"],
        [
            api(PR_API, pull_request(HEAD)),
            pr_runs(json!({
                "total_count": 3,
                "workflow_runs": [previous_attempt, workflow(17, 2), workflow(16, 5)]
            })),
            observed_jobs(
                17,
                vec![
                    check(17, 801, "lint", "success"),
                    check(17, 802, "test", "success"),
                ],
            ),
            api(PR_API, pull_request(HEAD)),
        ],
    );
    let report = provider.observe_inner(&request()).unwrap();
    assert_eq!(report.status, "passed");
    assert_eq!(report.toolchain, "Not reported");
    assert!(report.findings.is_empty());
    assert_eq!(
        report.checks,
        [
            json!({"name": "lint", "status": "success", "head_sha": HEAD}),
            json!({"name": "test", "status": "success", "head_sha": HEAD}),
        ]
    );
    let evidence = json!([
        {"name": "lint", "status": "success", "head_sha": HEAD, "run_id": 17, "job_id": 801},
        {"name": "test", "status": "success", "head_sha": HEAD, "run_id": 17, "job_id": 802},
    ]);
    assert_eq!(
        report.evidence_digest,
        format!("{:x}", Sha256::digest(evidence.to_string().as_bytes()))
    );
    commands.assert_exhausted();
}

#[test]
fn a_running_required_job_keeps_the_aggregate_pending() {
    let mut running = check(17, 802, "test", "success");
    running["conclusion"] = Value::Null;
    running["status"] = json!("in_progress");
    let mut run = workflow(17, 1);
    run["conclusion"] = Value::Null;
    run["status"] = json!("in_progress");
    let (mut provider, commands) = fixture(
        &["lint", "test"],
        [
            api(PR_API, pull_request(HEAD)),
            observed_runs(vec![run]),
            observed_jobs(17, vec![check(17, 801, "lint", "success"), running]),
            api(PR_API, pull_request(HEAD)),
        ],
    );
    let report = provider.observe(&request()).unwrap();
    assert_eq!(report.status, "pending");
    assert_eq!(report.checks[0]["status"], "success");
    assert_eq!(report.checks[1]["status"], "pending");
    assert!(report.findings.is_empty());
    commands.assert_exhausted();
}

#[test]
fn a_successful_push_cannot_satisfy_a_required_pull_request_check() {
    let mut push = workflow(18, 1);
    push["event"] = json!("push");
    let (mut provider, commands) = fixture(
        &["test"],
        [
            api(PR_API, pull_request(HEAD)),
            observed_runs(Vec::new()),
            all_runs(vec![push]),
            api(PR_API, pull_request(HEAD)),
        ],
    );
    let report = provider.observe(&request()).unwrap();
    assert_eq!(report.status, "pending");
    assert_eq!(report.checks[0]["status"], "pending");
    assert!(report.findings.is_empty());
    commands.assert_exhausted();
}

#[test]
fn a_failed_push_without_jobs_reports_workflow_validation_failure() {
    let mut invalid = workflow(17, 1);
    invalid["event"] = json!("push");
    invalid["conclusion"] = json!("failure");
    let mut unrelated = invalid.clone();
    unrelated["id"] = json!(18);
    unrelated["head_sha"] = json!(OTHER_HEAD);
    let (mut provider, commands) = fixture(
        &["test"],
        [
            api(PR_API, pull_request(HEAD)),
            observed_runs(Vec::new()),
            all_runs(vec![unrelated, invalid]),
            observed_jobs(17, Vec::new()),
            api(PR_API, pull_request(HEAD)),
        ],
    );
    let report = provider.observe(&request()).unwrap();
    assert_eq!(report.status, "failed");
    assert_eq!(report.checks[0]["status"], "failure");
    assert_eq!(report.findings.len(), 1);
    assert_eq!(
        report.findings[0]["diagnostic_code"],
        "workflow_validation_failed"
    );
    assert_eq!(report.findings[0]["path"], WORKFLOW_PATH);
    assert!(report.findings[0]["reproduction"]
        .as_str()
        .unwrap()
        .ends_with("/actions/runs/17"));
    commands.assert_exhausted();
}

#[test]
fn failed_check_reports_the_bounded_log_tail_and_latest_rustc() {
    let mut log = b"error[E0000]: discarded stale diagnostic\n".to_vec();
    log.extend(std::iter::repeat_n(b' ', 32768));
    log.extend_from_slice(
        b"\nrustc 1.86.0\nrustc\t1.87.2\nerror[E0308]: mismatched types\n --> src/lib.rs:7:2\n",
    );
    let digest = format!("{:x}", Sha256::digest(&log));
    let (mut provider, commands) = fixture(
        &["test"],
        [
            api(PR_API, pull_request(HEAD)),
            observed_runs(vec![workflow(17, 1)]),
            observed_jobs(17, vec![check(17, 802, "test", "failure")]),
            logs(802, Ok(log)),
            api(PR_API, pull_request(HEAD)),
        ],
    );
    let report = provider.observe(&request()).unwrap();
    assert_eq!(report.status, "failed");
    assert_eq!(report.checks[0]["status"], "failure");
    assert_eq!(report.toolchain, "rustc 1.87.2");
    assert_eq!(report.findings.len(), 1);
    let finding = &report.findings[0];
    assert_eq!(finding["check_id"], "test");
    assert_eq!(finding["diagnostic_code"], "E0308");
    assert_eq!(finding["summary"], "error[E0308]: mismatched types");
    assert_eq!(finding["path"], "src/lib.rs");
    assert_eq!(finding["evidence_digest"], digest);
    assert!(finding["finding_id"]
        .as_str()
        .unwrap()
        .starts_with("hosted-"));
    commands.assert_exhausted();
}

#[test]
fn unavailable_logs_preserve_cancelled_and_skipped_check_failures() {
    let unavailable_digest = format!(
        "{:x}",
        Sha256::digest(b"Hosted check failed; its bounded diagnostic log is unavailable.")
    );
    let (mut provider, commands) = fixture(
        &["lint", "test"],
        [
            api(PR_API, pull_request(HEAD)),
            observed_runs(vec![workflow(17, 1)]),
            observed_jobs(
                17,
                vec![
                    check(17, 801, "lint", "cancelled"),
                    check(17, 802, "test", "skipped"),
                ],
            ),
            logs(801, Err(PublicationError::new("fixture_log_unavailable"))),
            logs(802, Err(PublicationError::new("fixture_log_unavailable"))),
            api(PR_API, pull_request(HEAD)),
        ],
    );
    let report = provider.observe(&request()).unwrap();
    assert_eq!(report.status, "failed");
    assert_eq!(report.checks[0]["status"], "cancelled");
    assert_eq!(report.checks[1]["status"], "skipped");
    assert_eq!(report.findings.len(), 2);
    assert_eq!(report.toolchain, "Not reported");
    for finding in report.findings {
        assert_eq!(finding["evidence_digest"], unavailable_digest);
        assert_eq!(finding["diagnostic_code"], "verification_failed");
    }
    commands.assert_exhausted();
}

#[test]
fn changed_workflow_or_missing_completed_job_cannot_pass() {
    let mut wrong_name = workflow(17, 1);
    wrong_name["name"] = json!("Renamed workflow");
    let (mut provider, commands) = fixture(
        &["lint", "test"],
        [
            api(PR_API, pull_request(HEAD)),
            pr_runs(json!({"total_count": 1, "workflow_runs": [wrong_name]})),
            observed_jobs(17, vec![check(17, 801, "lint", "success")]),
            logs(801, Ok(Vec::new())),
            api(PR_API, pull_request(HEAD)),
        ],
    );
    let report = provider.observe(&request()).unwrap();
    assert_eq!(report.status, "failed");
    assert_eq!(report.checks[0]["status"], "failure");
    assert_eq!(report.checks[1]["status"], "failure");
    assert_eq!(report.findings.len(), 2);
    for finding in report.findings {
        assert_eq!(finding["diagnostic_code"], "required_workflow_identity");
    }
    commands.assert_exhausted();
}

#[test]
fn invalid_review_subjects_are_rejected_before_any_command() {
    for (field, invalid, error) in [
        (
            "candidate_commit",
            json!("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"),
            "invalid_hosted_review_head",
        ),
        (
            "project_alias",
            json!("ungranted"),
            "invalid_hosted_review_target",
        ),
        (
            "target_publication_id",
            Value::Null,
            "invalid_publication_identity",
        ),
        (
            "pr_url",
            json!("https://github.com/fixture/other/pull/24"),
            "invalid_hosted_review_target",
        ),
        (
            "pr_url",
            json!("https://github.com/fixture/project/pull/024"),
            "invalid_hosted_review_target",
        ),
        (
            "pr_url",
            json!("https://github.com/fixture/project/pull/0"),
            "invalid_hosted_review_target",
        ),
    ] {
        let (mut provider, commands) = fixture(&["test"], []);
        let mut job = request();
        job[field] = invalid;
        assert_error(&mut provider, &job, &commands, error);
    }
}

#[test]
fn an_initial_closed_pull_request_stops_before_run_observation() {
    let mut pr = pull_request(HEAD);
    pr["state"] = json!("closed");
    let (mut provider, commands) = fixture(&["test"], [api(PR_API, pr)]);
    assert_error(
        &mut provider,
        &request(),
        &commands,
        "hosted_review_target_closed",
    );
}

#[test]
fn a_concurrent_pull_request_head_change_discards_green_observations() {
    let (mut provider, commands) = fixture(
        &["test"],
        [
            api(PR_API, pull_request(HEAD)),
            observed_runs(vec![workflow(17, 1)]),
            observed_jobs(17, vec![check(17, 801, "test", "success")]),
            api(PR_API, pull_request(OTHER_HEAD)),
        ],
    );
    assert_error(
        &mut provider,
        &request(),
        &commands,
        "pull_request_identity_changed",
    );
}

#[test]
fn a_pull_request_closed_during_observation_cannot_pass_on_the_same_head() {
    for merged_at in [Value::Null, json!("2026-12-02T22:00:00Z")] {
        let mut closed = pull_request(HEAD);
        closed["state"] = json!("closed");
        closed["merged_at"] = merged_at;
        let (mut provider, commands) = fixture(
            &["test"],
            [
                api(PR_API, pull_request(HEAD)),
                observed_runs(vec![workflow(17, 1)]),
                observed_jobs(17, vec![check(17, 801, "test", "success")]),
                api(PR_API, closed),
            ],
        );
        assert_error(
            &mut provider,
            &request(),
            &commands,
            "hosted_review_target_closed",
        );
    }
}

#[test]
fn run_observations_reject_truncated_history_and_unbound_identity() {
    let mut foreign = workflow(17, 1);
    foreign["event"] = json!("push");
    for (listing, error) in [
        (
            json!({"total_count": 101, "workflow_runs": []}),
            "hosted_run_history_unavailable",
        ),
        (
            json!({"total_count": 1, "workflow_runs": null}),
            "hosted_run_history_unavailable",
        ),
        (
            json!({"total_count": 1, "workflow_runs": [foreign]}),
            "hosted_run_identity_changed",
        ),
    ] {
        let (mut provider, commands) = fixture(
            &["test"],
            [api(PR_API, pull_request(HEAD)), pr_runs(listing)],
        );
        assert_error(&mut provider, &request(), &commands, error);
    }
}

#[test]
fn job_observations_reject_truncated_history_unbound_identity_and_duplicate_names() {
    for (response, error) in [
        (
            jobs(17, json!({"total_count": 101, "jobs": []})),
            "hosted_job_history_unavailable",
        ),
        (
            observed_jobs(17, vec![check(18, 801, "test", "success")]),
            "hosted_job_identity_changed",
        ),
        (
            observed_jobs(
                17,
                vec![
                    check(17, 801, "test", "success"),
                    check(17, 802, "test", "success"),
                ],
            ),
            "duplicate_hosted_check_identity",
        ),
    ] {
        let (mut provider, commands) = fixture(
            &["test"],
            [
                api(PR_API, pull_request(HEAD)),
                observed_runs(vec![workflow(17, 1)]),
                response,
            ],
        );
        assert_error(&mut provider, &request(), &commands, error);
    }
}
