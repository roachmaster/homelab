use super::*;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};

#[test]
fn slugs_and_scopes() {
    assert_eq!(
        crate::worker::config_profile::canonical_profile_slug("Muse-Primary").unwrap(),
        "muse-primary"
    );
    let slug = canonical_branch_slug("feature/muse").unwrap();
    assert!(slug.starts_with("feature-muse-"));
    assert_eq!(slug.len(), "feature-muse-".len() + 16);
    assert_eq!(branch_scope_for_branch("main").unwrap(), "main");
    assert!(branch_scope_for_branch("feature/muse")
        .unwrap()
        .starts_with("branch/feature-muse-"));
    assert!(validate_branch_policy("ephemeral-task-v1").is_ok());
    assert!(validate_branch_policy("other").is_err());
}

#[test]
fn policy_rejects_duplicate_branches() {
    let mut profiles = BTreeMap::new();
    profiles.insert("a-primary".to_string(), "forge/agent/same".to_string());
    profiles.insert("b-primary".to_string(), "forge/agent/same".to_string());
    assert!(AgentBranchPolicy::new(
        PERSISTENT_BRANCH_POLICY,
        profiles,
        BTreeMap::new(),
        HashSet::new()
    )
    .is_err());
    let mut profiles = BTreeMap::new();
    profiles.insert("muse-primary".to_string(), "feature/muse".to_string());
    let policy = AgentBranchPolicy::new(
        PERSISTENT_BRANCH_POLICY,
        profiles,
        BTreeMap::new(),
        HashSet::new(),
    )
    .unwrap();
    assert_eq!(
        policy
            .resolve_branch("homelab", "muse-primary", false)
            .unwrap(),
        "feature/muse"
    );
    assert_eq!(
        policy
            .resolve_branch("homelab", "codex-primary", false)
            .unwrap(),
        "forge/agent/codex-primary"
    );
}

const PROJECT: &str = "homelab";
const PROFILE: &str = "codex-author";
const BRANCH: &str = "feature/codex";
const TASK: &str = "11111111-1111-1111-1111-111111111111";
const ROOT_TASK: &str = "22222222-2222-2222-2222-222222222222";
const WORKFLOW: &str = "33333333-3333-3333-3333-333333333333";
const REVIEW: &str = "44444444-4444-4444-4444-444444444444";
const PUBLICATION: &str = "55555555-5555-5555-5555-555555555555";
const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const CANDIDATE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const PR: &str = "https://forge.example.invalid/homelab/pull/17";

type StoreCall = (&'static str, Value);

#[derive(Default)]
struct ScriptedStore {
    calls: Vec<StoreCall>,
    replies: std::collections::VecDeque<Value>,
}

impl ScriptedStore {
    fn reply(&mut self, verb: &'static str, args: Value) -> Result<Value, BranchError> {
        self.calls.push((verb, args));
        Ok(self
            .replies
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected store call: {verb}")))
    }

    fn optional_reply(
        &mut self,
        verb: &'static str,
        args: Value,
    ) -> Result<Option<Value>, BranchError> {
        let value = self.reply(verb, args)?;
        Ok((!value.is_null()).then_some(value))
    }
}

impl BranchProviderPort for ScriptedStore {
    fn task_branch_scope(
        &mut self,
        project: &str,
        task: &str,
    ) -> Result<Option<Value>, BranchError> {
        self.optional_reply("task_scope", json!([project, task]))
    }

    fn agent_branch_acquire(
        &mut self,
        project: &str,
        profile: &str,
        branch: &str,
        cache_scope: &str,
        scope_kind: &str,
        scope_id: &str,
        root_task: &str,
        task: &str,
        review: Option<&str>,
        publication: Option<&str>,
    ) -> Result<Value, BranchError> {
        self.reply(
            "acquire",
            json!([
                project,
                profile,
                branch,
                cache_scope,
                scope_kind,
                scope_id,
                root_task,
                task,
                review,
                publication
            ]),
        )
    }

    fn agent_branch_verify_owner(
        &mut self,
        project: &str,
        profile: &str,
        scope_kind: &str,
        scope_id: &str,
        epoch: i64,
    ) -> Result<Value, BranchError> {
        self.reply(
            "verify",
            json!([project, profile, scope_kind, scope_id, epoch]),
        )
    }

    fn agent_branch_get(
        &mut self,
        project: &str,
        profile: &str,
    ) -> Result<Option<Value>, BranchError> {
        self.optional_reply("get", json!([project, profile]))
    }

    fn agent_branch_record_publication(
        &mut self,
        project: &str,
        profile: &str,
        scope_kind: &str,
        scope_id: &str,
        epoch: i64,
        candidate: Option<&str>,
        pr: Option<&str>,
        publication: Option<&str>,
    ) -> Result<Value, BranchError> {
        self.reply(
            "publication",
            json!([
                project,
                profile,
                scope_kind,
                scope_id,
                epoch,
                candidate,
                pr,
                publication
            ]),
        )
    }

    fn agent_branch_upsert(
        &mut self,
        project: &str,
        profile: &str,
        branch: &str,
        cache_scope: &str,
        head: Option<&str>,
        fetched_main: Option<&str>,
        fetched_main_at: Option<&str>,
        sync: Option<&str>,
        conflicts: Option<Vec<String>>,
        cache: Option<&str>,
        task: Option<&str>,
        correlation: Option<&str>,
    ) -> Result<Value, BranchError> {
        self.reply(
            "upsert",
            json!([
                project,
                profile,
                branch,
                cache_scope,
                head,
                fetched_main,
                fetched_main_at,
                sync,
                conflicts,
                cache,
                task,
                correlation
            ]),
        )
    }

    fn agent_branch_set_blocker(
        &mut self,
        project: &str,
        profile: &str,
        scope_kind: &str,
        scope_id: &str,
        epoch: i64,
        blocker: Option<&str>,
    ) -> Result<Value, BranchError> {
        self.reply(
            "blocker",
            json!([project, profile, scope_kind, scope_id, epoch, blocker]),
        )
    }

    fn agent_branch_release(
        &mut self,
        project: &str,
        profile: &str,
        scope_kind: &str,
        scope_id: &str,
        epoch: i64,
        reason: &str,
        no_open_pr: bool,
        merge: Option<&str>,
    ) -> Result<Value, BranchError> {
        self.reply(
            "release",
            json!([project, profile, scope_kind, scope_id, epoch, reason, no_open_pr, merge]),
        )
    }

    fn agent_branch_reconcilable_reservations(
        &mut self,
    ) -> Result<Option<Vec<Value>>, BranchError> {
        let value = self.optional_reply("reconcilable", json!([]))?;
        Ok(value.map(|rows| rows.as_array().expect("fixture reservation rows").clone()))
    }
}

fn provider(replies: Vec<Value>) -> AgentBranchProvider<ScriptedStore> {
    AgentBranchProvider::new(
        AgentBranchPolicy::new(
            PERSISTENT_BRANCH_POLICY,
            BTreeMap::from([(PROFILE.into(), BRANCH.into())]),
            BTreeMap::new(),
            HashSet::new(),
        )
        .unwrap(),
        ScriptedStore {
            calls: Vec::new(),
            replies: replies.into(),
        },
    )
}

fn workflow_job() -> Value {
    json!({
        "project_alias": PROJECT,
        "agent_profile": PROFILE,
        "task_id": TASK,
        "workflow_id": WORKFLOW,
        "root_task_id": ROOT_TASK,
        "review_id": REVIEW,
        "publication_id": PUBLICATION,
        "pr_url": PR,
        "candidate_commit": CANDIDATE,
    })
}

fn active_row() -> Value {
    json!({
        "project_alias": PROJECT,
        "agent_profile": PROFILE,
        "branch_name": BRANCH,
        "branch_scope": branch_scope_for_branch(BRANCH).unwrap(),
        "reservation_status": "active",
        "active_scope_kind": "native_workflow",
        "active_scope_id": WORKFLOW,
        "active_task_id": TASK,
        "reservation_epoch": 12,
        "head_commit_sha": HEAD,
        "active_candidate_commit": CANDIDATE,
        "active_pr_url": PR,
    })
}

#[test]
fn task_scope_uses_the_repair_root_and_queries_the_store_only_for_unassigned_jobs() {
    let stored_scope = json!({"scope_kind":"external_workflow","scope_id":WORKFLOW});
    let mut provider = provider(vec![stored_scope.clone(), json!("not-a-scope")]);
    let mut job = workflow_job();
    job["repair_root_task_id"] = json!(REVIEW);
    job["correlation_id"] = json!(PUBLICATION);
    assert_eq!(
        provider.resolve_scope_for_job(&job).unwrap(),
        Some(json!({
            "project_alias": PROJECT, "agent_profile": PROFILE, "task_id": TASK,
            "scope_kind": "native_workflow", "scope_id": WORKFLOW, "root_task_id": REVIEW,
            "workflow_id": WORKFLOW, "correlation_id": PUBLICATION,
        }))
    );
    job["workflow_id"] = Value::Null;
    let repair_scope = provider.resolve_scope_for_job(&job).unwrap().unwrap();
    assert_eq!(repair_scope["scope_kind"], "standalone_task");
    assert_eq!(repair_scope["scope_id"], REVIEW);
    assert_eq!(repair_scope["root_task_id"], REVIEW);

    job["repair_root_task_id"] = json!("");
    let own_scope = provider.resolve_scope_for_job(&job).unwrap().unwrap();
    assert_eq!(own_scope["scope_id"], TASK);
    assert_eq!(own_scope["root_task_id"], TASK);
    for job in [
        json!(false),
        json!({"project_alias": PROJECT}),
        json!({"project_alias": PROJECT, "task_id": TASK, "agent_profile": ""}),
    ] {
        assert_eq!(provider.resolve_scope_for_job(&job).unwrap(), None);
    }
    assert!(provider.store.calls.is_empty());

    job["agent_profile"] = Value::Null;
    assert_eq!(
        provider.resolve_scope_for_job(&job).unwrap(),
        Some(stored_scope)
    );
    assert_eq!(provider.resolve_scope_for_job(&job).unwrap(), None);
    assert_eq!(
        provider.store.calls,
        vec![("task_scope", json!([PROJECT, TASK])); 2]
    );
}

#[test]
fn acquisition_carries_the_exact_scope_and_caller_selected_receipts() {
    let mut reply = active_row();
    reply["acquired"] = json!(true);
    reply["reentrant"] = json!(true);
    let mut malformed = reply.clone();
    malformed["reservation_epoch"] = Value::Null;
    let mut provider = provider(vec![reply, malformed]);
    let job = workflow_job();
    let reservation = provider
        .acquire(&job, Some(ROOT_TASK), None)
        .unwrap()
        .unwrap();
    let cache_scope = branch_scope_for_branch(BRANCH).unwrap();

    assert_eq!(reservation.branch_name, BRANCH);
    assert_eq!(reservation.branch_scope, cache_scope);
    assert_eq!(reservation.root_task_id, ROOT_TASK);
    assert_eq!(reservation.reservation_epoch, 12);
    assert_eq!(reservation.head_commit_sha.as_deref(), Some(HEAD));
    assert_eq!(
        reservation.active_candidate_commit.as_deref(),
        Some(CANDIDATE)
    );
    assert_eq!(reservation.active_pr_url.as_deref(), Some(PR));
    assert!(reservation.reentrant);
    assert_eq!(
        provider.acquire(&job, None, Some(WORKFLOW)).unwrap_err(),
        BranchError::Store("reservation_epoch missing".into())
    );
    assert_eq!(
        provider.store.calls,
        [
            (
                "acquire",
                json!([
                    PROJECT,
                    PROFILE,
                    BRANCH,
                    cache_scope,
                    "native_workflow",
                    WORKFLOW,
                    ROOT_TASK,
                    TASK,
                    ROOT_TASK,
                    PUBLICATION
                ])
            ),
            (
                "acquire",
                json!([
                    PROJECT,
                    PROFILE,
                    BRANCH,
                    cache_scope,
                    "native_workflow",
                    WORKFLOW,
                    ROOT_TASK,
                    TASK,
                    REVIEW,
                    WORKFLOW
                ])
            ),
        ]
    );

    provider.policy.policy = EPHEMERAL_BRANCH_POLICY.into();
    assert!(provider.acquire(&job, None, None).unwrap().is_none());
    assert_eq!(provider.store.calls.len(), 2);
}

#[test]
fn acquisition_conflict_and_lost_epoch_preserve_the_current_owner() {
    let mut competing = active_row();
    competing["acquired"] = json!(false);
    competing["active_scope_id"] = json!(REVIEW);
    competing["reservation_blocker"] = json!("open_pr_awaiting_closure");
    let mut provider = provider(vec![
        competing.clone(),
        active_row(),
        competing,
        json!({"valid":true,"reservation_epoch":12}),
    ]);
    let job = workflow_job();
    let BranchError::Conflict(conflict) = provider.acquire(&job, None, None).unwrap_err() else {
        panic!("expected ownership conflict")
    };
    assert_eq!(conflict.code, "branch_ownership_conflict");
    assert_eq!(
        conflict.active_scope_kind.as_deref(),
        Some("native_workflow")
    );
    assert_eq!(conflict.active_scope_id.as_deref(), Some(REVIEW));
    assert_eq!(conflict.active_task_id.as_deref(), Some(TASK));
    assert_eq!(conflict.active_pr_url.as_deref(), Some(PR));
    assert_eq!(conflict.reservation_epoch, Some(12));
    assert_eq!(
        conflict.reservation_blocker.as_deref(),
        Some("open_pr_awaiting_closure")
    );

    let reservation = provider.verify_merge_owner(&job).unwrap().unwrap();
    let BranchError::Conflict(conflict) = provider.verify_owner(&reservation).unwrap_err() else {
        panic!("expected lost ownership")
    };
    assert_eq!(conflict.code, "branch_ownership_lost");
    assert_eq!(conflict.active_scope_id.as_deref(), Some(REVIEW));
    assert_eq!(conflict.reservation_epoch, Some(12));
    assert_eq!(provider.verify_owner(&reservation).unwrap()["valid"], true);
    assert_eq!(
        &provider.store.calls[2..],
        &vec![
            (
                "verify",
                json!([PROJECT, PROFILE, "native_workflow", WORKFLOW, 12])
            );
            2
        ]
    );
}

#[test]
fn merge_authority_requires_the_active_scope_pr_and_candidate() {
    let mut wrong_scope = active_row();
    wrong_scope["active_scope_id"] = json!(REVIEW);
    let mut wrong_pr = active_row();
    wrong_pr["active_pr_url"] = json!("https://forge.example.invalid/homelab/pull/18");
    let mut wrong_candidate = active_row();
    wrong_candidate["active_candidate_commit"] = json!(HEAD);
    let mut provider = provider(vec![
        Value::Null,
        wrong_scope,
        wrong_pr,
        wrong_candidate,
        active_row(),
    ]);
    let job = workflow_job();
    for expected in [
        "Persistent branch is not actively reserved for merge",
        "Persistent branch owned by another workflow during merge",
        "Persistent branch active PR mismatch during merge",
        "Persistent branch active candidate commit mismatch during merge",
    ] {
        let BranchError::Conflict(conflict) = provider.verify_merge_owner(&job).unwrap_err() else {
            panic!("expected merge ownership conflict")
        };
        assert_eq!(conflict.message, expected);
    }
    let reservation = provider.verify_merge_owner(&job).unwrap().unwrap();
    assert!(reservation.reentrant);
    assert_eq!(reservation.scope_id, WORKFLOW);
    assert_eq!(reservation.active_pr_url.as_deref(), Some(PR));
    assert_eq!(
        reservation.active_candidate_commit.as_deref(),
        Some(CANDIDATE)
    );
    assert_eq!(
        provider.store.calls,
        vec![("get", json!([PROJECT, PROFILE])); 5]
    );
}

#[test]
fn publication_keeps_scope_epoch_and_refuses_release_without_remote_confirmation() {
    let mut provider = provider(vec![
        active_row(),
        json!({"recorded":true}),
        json!({"updated":true}),
        json!({"released":true}),
    ]);
    let reservation = provider
        .verify_merge_owner(&workflow_job())
        .unwrap()
        .unwrap();
    let publication = provider
        .record_publication(&reservation, Some(CANDIDATE), Some(PR), Some(PUBLICATION))
        .unwrap();
    assert_eq!(publication["recorded"], true);
    let sync = provider
        .record_sync(
            PROJECT,
            PROFILE,
            BRANCH,
            Some(CANDIDATE),
            Some(HEAD),
            Some("2026-11-29T17:00:00Z"),
            Some("conflict"),
            Some(vec!["src/lib.rs".into()]),
            Some("miss"),
            Some(TASK),
            Some(REVIEW),
        )
        .unwrap();
    assert_eq!(sync["updated"], true);

    let BranchError::Conflict(conflict) = provider
        .release(&reservation, "merged", false, Some(CANDIDATE))
        .unwrap_err()
    else {
        panic!("expected release to wait for remote PR confirmation")
    };
    assert_eq!(conflict.code, "open_pr_awaiting_closure");
    assert!(matches!(
        provider.release(&reservation, "retry", true, None),
        Err(BranchError::Value(_))
    ));
    assert_eq!(
        provider
            .release(&reservation, "merged", true, Some(CANDIDATE))
            .unwrap()["released"],
        true
    );
    assert_eq!(
        provider.store.calls,
        [
            ("get", json!([PROJECT, PROFILE])),
            (
                "publication",
                json!([
                    PROJECT,
                    PROFILE,
                    "native_workflow",
                    WORKFLOW,
                    12,
                    CANDIDATE,
                    PR,
                    PUBLICATION
                ])
            ),
            (
                "upsert",
                json!([
                    PROJECT,
                    PROFILE,
                    BRANCH,
                    branch_scope_for_branch(BRANCH).unwrap(),
                    CANDIDATE,
                    HEAD,
                    "2026-11-29T17:00:00Z",
                    "conflict",
                    ["src/lib.rs"],
                    "miss",
                    TASK,
                    REVIEW
                ])
            ),
            (
                "release",
                json!([
                    PROJECT,
                    PROFILE,
                    "native_workflow",
                    WORKFLOW,
                    12,
                    "merged",
                    true,
                    CANDIDATE
                ])
            ),
        ]
    );
}

struct ScriptedPullRequests {
    calls: Vec<Value>,
    responses: std::collections::VecDeque<Result<Vec<Value>, BranchError>>,
}

impl PullRequestsPort for ScriptedPullRequests {
    fn list_open(&mut self, job: &Value) -> Result<Vec<Value>, BranchError> {
        self.calls.push(job.clone());
        self.responses.pop_front().expect("unexpected PR lookup")
    }
}

#[test]
fn reconciliation_waits_for_open_prs_and_fences_releases_to_the_stored_epoch() {
    let row = active_row();
    let mut ignored = row.clone();
    ignored["project_alias"] = json!("unconfigured");
    let mut waiting = row.clone();
    waiting["reservation_blocker"] = json!("open_pr_awaiting_closure");
    waiting["reservation_epoch"] = json!(13);
    let mut terminal = waiting.clone();
    terminal["reservation_epoch"] = json!(14);
    let mut provider = provider(vec![
        json!([ignored, row.clone(), waiting, row, terminal]),
        json!({"blocked":true}),
        json!({"released":true}),
    ]);
    let open = vec![json!({"url":PR})];
    let mut pulls = ScriptedPullRequests {
        calls: Vec::new(),
        responses: [
            Ok(open.clone()),
            Ok(open),
            Err(BranchError::Store("remote probe unavailable".into())),
            Ok(Vec::new()),
        ]
        .into(),
    };
    let summary = provider
        .reconcile_reservations(&mut pulls, &HashSet::from([PROJECT.into()]))
        .unwrap();

    assert_eq!(
        summary,
        json!({"checked":4,"released":1,"blocked":2,"errors":1})
    );
    assert_eq!(
        pulls.calls,
        vec![json!({"project_alias":PROJECT,"agent_profile":PROFILE,"branch_name":BRANCH}); 4]
    );
    assert_eq!(
        provider.store.calls,
        [
            ("reconcilable", json!([])),
            (
                "blocker",
                json!([
                    PROJECT,
                    PROFILE,
                    "native_workflow",
                    WORKFLOW,
                    12,
                    "open_pr_awaiting_closure"
                ])
            ),
            (
                "release",
                json!([
                    PROJECT,
                    PROFILE,
                    "native_workflow",
                    WORKFLOW,
                    14,
                    "reconciled_terminal",
                    true,
                    null
                ])
            ),
        ]
    );
}
