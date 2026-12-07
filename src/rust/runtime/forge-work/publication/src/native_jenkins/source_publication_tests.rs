use super::*;
use crate::publication::publication_clients::ProcessCommandExecutor;

const ATTEMPT: &str = "10000000-0000-4000-8000-000000000006";
const EVENT: &str = "10000000-0000-4000-8000-000000000007";
const OTHER_EVENT: &str = "10000000-0000-4000-8000-000000000008";

struct SourceFixture {
    life: Fixture,
    repository: PathBuf,
    remote: PathBuf,
    job: Value,
    head: String,
}

impl SourceFixture {
    fn new() -> Self {
        let mut life = Fixture::new();
        let repository = life._scratch.0.join("tested-repository");
        let remote = life._scratch.0.join("fixture-remote.git");
        let remote_string = remote.to_string_lossy().into_owned();
        let git = GitRepositoryProvider::new(
            life.owner.config.clone(),
            Box::new(ProcessCommandExecutor::default()),
            Some(Box::new(move |alias| {
                assert_eq!(alias, "homelab");
                remote_string.clone()
            })),
            None,
        );
        life.owner.git = git;
        let mut fixture = Self {
            life,
            repository,
            remote,
            job: json!({}),
            head: String::new(),
        };
        let repository = fixture.repository.clone();
        let remote = fixture.remote.clone();
        fixture.git(None, &["init", "--quiet", &repository.to_string_lossy()]);
        fixture.git(
            None,
            &["init", "--quiet", "--bare", &remote.to_string_lossy()],
        );
        std::fs::write(repository.join("candidate.txt"), b"reviewed source\n").unwrap();
        fixture.git(Some(&repository), &["add", "--", "candidate.txt"]);
        fixture.git(
            Some(&repository),
            &["commit", "--quiet", "--no-gpg-sign", "-m", "candidate"],
        );
        fixture.head = fixture.git(Some(&repository), &["rev-parse", "HEAD"]);
        let scope = json!({
            "owner_id": "fixture-owner", "task_id": TASK, "attempt_id": ATTEMPT,
            "project_alias": "homelab", "workflow_id": WORKFLOW,
            "correlation_id": CORRELATION, "review_id": REVIEW,
        });
        fixture.job = scope.clone();
        fixture.job["candidate_commit"] = json!(fixture.head);
        let mut context = scope;
        context["active"] = json!(true);
        fixture.life.trace.lock().unwrap().scope_context = Some(context);
        fixture
    }

    fn git(&mut self, repository: Option<&Path>, args: &[&str]) -> String {
        self.life
            .owner
            .git
            .git_text(repository, args, false, 15.0)
            .unwrap_or_else(|error| panic!("local fixture command {args:?} failed: {error}"))
    }

    fn set_renewals(&self, renewals: impl IntoIterator<Item = bool>) {
        self.life.trace.lock().unwrap().renewals = renewals.into_iter().map(Ok).collect();
    }

    fn set_event(&self, id: &str, correlation: &str) {
        self.life
            .trace
            .lock()
            .unwrap()
            .branch_events
            .push_back(json!({
                "event_id": id, "correlation_id": correlation,
            }));
    }

    fn run(&mut self) -> Result<Value, PublicationError> {
        self.life
            .owner
            .publish_source(&self.job, &self.repository, None)
    }

    fn reference(&self) -> String {
        format!("refs/heads/forge/task-{REVIEW}")
    }

    fn remote_head(&mut self) -> Option<String> {
        let remote = self.remote.clone();
        let reference = self.reference();
        self.life
            .owner
            .git
            .git_text(
                Some(&remote),
                &["rev-parse", "--verify", &reference],
                false,
                15.0,
            )
            .ok()
    }

    fn journal(&self) -> PathBuf {
        self.life
            .owner
            .delivery
            .config
            .state_root
            .join("branches")
            .join(format!("{REVIEW}.json"))
    }

    fn event(&self) -> PathBuf {
        self.journal().with_extension("event.json")
    }
}

#[test]
fn source_publication_binds_the_pushed_review_branch_to_one_durable_event() {
    let mut fixture = SourceFixture::new();
    fixture.set_renewals([true, true, true]);
    fixture.set_event(EVENT, CORRELATION);
    fixture.set_event(EVENT, CORRELATION);
    let first = fixture.run().unwrap();

    assert_eq!(first["version"], "forge-native-branch-v1");
    assert_eq!(first["branch"], format!("forge/task-{REVIEW}"));
    assert_eq!(first["candidate_commit"], fixture.head);
    assert_eq!(first["scope"]["workflow_id"], WORKFLOW);
    assert_eq!(first["event_id"], EVENT);
    assert_eq!(
        fixture.remote_head().as_deref(),
        Some(fixture.head.as_str())
    );
    let journal_bytes = std::fs::read(fixture.journal()).unwrap();
    let event_bytes = std::fs::read(fixture.event()).unwrap();
    assert_eq!(
        read_json(&fixture.event(), Some(effective_uid())).unwrap(),
        json!({
            "event_id": EVENT, "correlation_id": CORRELATION,
        })
    );

    assert_eq!(fixture.run().unwrap(), first);
    assert_eq!(std::fs::read(fixture.journal()).unwrap(), journal_bytes);
    assert_eq!(std::fs::read(fixture.event()).unwrap(), event_bytes);
    let trace = fixture.life.trace.lock().unwrap();
    assert_eq!(trace.renew_calls, 3);
    assert!(trace.renewals.is_empty());
    assert!(trace.branch_events.is_empty());
    assert_eq!(trace.branch_receipts.len(), 2);
    assert_eq!(trace.branch_receipts[0], trace.branch_receipts[1]);
    assert!(trace.branch_receipts[0].get("event_id").is_none());
}

#[test]
fn source_publication_preserves_intent_when_it_loses_the_lease_before_push() {
    let mut fixture = SourceFixture::new();
    fixture.set_renewals([true, false, true]);
    assert_eq!(
        fixture.run().unwrap_err().code(),
        "native_branch_scope_inactive"
    );
    assert!(fixture.remote_head().is_none());
    let journal_bytes = std::fs::read(fixture.journal()).unwrap();
    assert!(!fixture.event().exists());

    assert_eq!(
        fixture.run().unwrap_err().code(),
        "native_branch_requires_reconcile"
    );
    assert!(fixture.remote_head().is_none());
    assert_eq!(std::fs::read(fixture.journal()).unwrap(), journal_bytes);
    let trace = fixture.life.trace.lock().unwrap();
    assert_eq!(trace.renew_calls, 3);
    assert!(trace.branch_receipts.is_empty());
}

#[test]
fn source_publication_refuses_remote_identity_without_a_local_journal() {
    let mut fixture = SourceFixture::new();
    let repository = fixture.repository.clone();
    let remote = fixture.remote.clone();
    let reference = fixture.reference();
    fixture.git(
        Some(&repository),
        &[
            "push",
            "--quiet",
            "--",
            &remote.to_string_lossy(),
            &format!("HEAD:{reference}"),
        ],
    );
    fixture.set_renewals([true]);
    assert_eq!(
        fixture.run().unwrap_err().code(),
        "native_branch_identity_changed"
    );
    assert_eq!(
        fixture.remote_head().as_deref(),
        Some(fixture.head.as_str())
    );
    assert!(!fixture.journal().exists());
    assert!(!fixture.event().exists());
    let trace = fixture.life.trace.lock().unwrap();
    assert_eq!(trace.renew_calls, 1);
    assert!(trace.branch_receipts.is_empty());
}

#[test]
fn source_publication_reobserves_unconfirmed_event_and_rejects_later_event_drift() {
    let mut fixture = SourceFixture::new();
    fixture.set_renewals([true, true, true, true]);
    fixture.set_event(EVENT, WORKFLOW);
    fixture.set_event(EVENT, CORRELATION);
    fixture.set_event(OTHER_EVENT, CORRELATION);

    assert_eq!(
        fixture.run().unwrap_err().code(),
        "native_branch_event_unconfirmed"
    );
    assert_eq!(
        fixture.remote_head().as_deref(),
        Some(fixture.head.as_str())
    );
    assert!(fixture.journal().exists());
    assert!(!fixture.event().exists());

    assert_eq!(fixture.run().unwrap()["event_id"], EVENT);
    let saved = std::fs::read(fixture.event()).unwrap();
    assert_eq!(
        fixture.run().unwrap_err().code(),
        "native_branch_event_changed"
    );
    assert_eq!(std::fs::read(fixture.event()).unwrap(), saved);
    assert_eq!(fixture.life.trace.lock().unwrap().branch_receipts.len(), 3);
}

#[test]
fn source_publication_rechecks_the_stopped_candidate_and_scope_before_remote_writes() {
    for change in ["working_tree", "candidate", "scope", "inactive"] {
        let mut fixture = SourceFixture::new();
        let reason = match change {
            "working_tree" => {
                std::fs::write(fixture.repository.join("untracked.txt"), b"unreviewed\n").unwrap();
                fixture.set_renewals([true]);
                "verified_source_changed"
            }
            "candidate" => {
                fixture.job["candidate_commit"] = json!("b".repeat(40));
                fixture.set_renewals([true]);
                "verified_source_changed"
            }
            "scope" => {
                fixture.job["workflow_id"] = json!(CORRELATION);
                "native_ci_scope_changed"
            }
            "inactive" => {
                fixture
                    .life
                    .trace
                    .lock()
                    .unwrap()
                    .scope_context
                    .as_mut()
                    .unwrap()["active"] = json!(false);
                "native_branch_scope_inactive"
            }
            _ => unreachable!(),
        };
        assert_eq!(fixture.run().unwrap_err().code(), reason);
        assert!(fixture.remote_head().is_none());
        assert!(!fixture.journal().exists());
        assert!(!fixture.event().exists());
        assert!(fixture
            .life
            .trace
            .lock()
            .unwrap()
            .branch_receipts
            .is_empty());
    }
}

fn retain_source_publication(fixture: &mut Fixture, branch: &str, native: bool) -> Value {
    fixture.binding["scope"]["owner_id"] = json!("fixture-owner");
    fixture.binding["scope"]["attempt_id"] = json!(ATTEMPT);
    fixture.binding["transport_sha256"] = json!(bind_transport(fixture));
    let head = fixture.binding["request"]["candidate_commit"].clone();
    let mut publication = json!({
        "version": if native { "forge-native-branch-v2" } else { "forge-native-branch-v1" },
        "scope": fixture.binding["scope"],
        "candidate_commit": head,
        "branch_publication_id": REVIEW,
        "branch": branch,
    });
    if native {
        publication["agent_profile"] = json!("codex-primary");
        publication["reservation_epoch"] = json!(18);
    }
    fixture.binding["source_publication"] = publication;
    write_json(&fixture.path("native-binding.json"), &fixture.binding).unwrap();
    std::fs::create_dir_all(fixture.owner.candidates.directory(REVIEW).unwrap()).unwrap();
    fixture
        .owner
        .candidates
        .record(
            &json!({"review_id": REVIEW}),
            &json!({
                "review_id": REVIEW, "task_id": TASK, "candidate_commit": head,
                "checks_passed": true, "native_ci": fixture.binding,
            }),
        )
        .unwrap();
    json!({
        "source_review_id": REVIEW, "review_id": OTHER_EVENT, "task_id": TASK,
        "candidate_commit": head,
    })
}

#[test]
fn publication_job_keeps_the_reviewed_branch_across_continued_review() {
    for native in [false, true] {
        let mut fixture = Fixture::new();
        let task_branch = format!("forge/task-{REVIEW}");
        let branch = if native {
            "feature/codex"
        } else {
            task_branch.as_str()
        };
        let mut job = retain_source_publication(&mut fixture, branch, native);
        let selected = fixture.owner.publication_job(&job).unwrap();
        assert_eq!(selected["branch_publication_id"], REVIEW);
        assert_eq!(selected["review_id"], OTHER_EVENT);
        if native {
            assert_eq!(selected["branch_name"], branch);
            assert_eq!(selected["agent_profile"], "codex-primary");
        } else {
            assert!(selected["branch_name"].is_null());
        }

        job["candidate_commit"] = json!("b".repeat(40));
        assert_eq!(
            fixture.owner.publication_job(&job).unwrap_err().code(),
            "native_branch_identity_changed"
        );
    }
}

const UNRELATED_HEAD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const RESERVATION_EPOCH: i64 = 18;

#[path = "source_reservation_tests.rs"]
mod reservations;
