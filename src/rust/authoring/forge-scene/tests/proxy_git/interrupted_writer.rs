//! Drive the installed writer on a bare remote and a real checkout. The process
//! port models a Git writer dying while it holds its index lock.
use super::{git, GitFixture, World};
use forge_clients::{
    fs::{FsConfig, FsService, SystemFsClient},
    git::{GitClient, GitOps},
    process::{ProcessError, ProcessRequest, ProcessResponse, SystemProcessClient},
};
use forge_core::{io_client::IoClient, task::Task};
use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use forge_work::worker::workspace_sync::{
    writer_oom_stopped, CheckoutReceipt, WorkspaceJobOrder, WorkspaceWriterTask, WriterMessage,
};
use serde_json::{json, Value};
use std::{fs, path::Path};
use uuid::Uuid;

struct InterruptedGit(std::path::PathBuf);
impl IoClient for InterruptedGit {
    type Request = ProcessRequest;
    type Response = ProcessResponse;
    type Error = ProcessError;
    fn execute(&self, q: ProcessRequest) -> Result<ProcessResponse, ProcessError> {
        if q.argv.iter().any(|arg| arg == "fetch") {
            fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(self.0.join(".git/index.lock"))
                .unwrap();
            return Err(ProcessError::CleanupUnconfirmed(
                "simulated writer termination during Git".into(),
            ));
        }
        SystemProcessClient::default().execute(q)
    }
}
fn run(
    f: &GitFixture,
    dir: &Path,
    io: &dyn GitOps,
    grant: &Value,
) -> Result<WriterMessage, String> {
    run_action(f, dir, io, grant, "prepare")
}
fn run_action(
    f: &GitFixture,
    dir: &Path,
    io: &dyn GitOps,
    grant: &Value,
    action: &str,
) -> Result<WriterMessage, String> {
    let order = WorkspaceJobOrder::read(
        &serde_json::to_vec(grant).unwrap()[..],
        "workspace-job",
        "codex",
        grant["lease"].as_str().unwrap(),
        grant["job_uid"].as_str().unwrap(),
        grant["pod_uid"].as_str().unwrap(),
    )?;
    let filesystem = FsService::from_io(SystemFsClient::new(FsConfig::default()));
    WorkspaceWriterTask {
        git: io,
        fs: &filesystem,
        checkout: &f.repo,
        evidence: dir,
        remote: f.remote.to_str().unwrap(),
        action,
    }
    .run(order)
}
#[derive(Default)]
struct Recovery {
    workspace: World,
    prior: Value,
    exact_stop: bool,
    preserved: bool,
    prepared: Option<CheckoutReceipt>,
}
impl Recovery {
    fn interrupt(&mut self) -> Result<(), String> {
        self.workspace.seed()?;
        let f = self.workspace.fixture.as_ref().unwrap();
        let dir = self.workspace.temp.as_deref().unwrap();
        fs::write(f.repo.join("work-in-progress"), "retain my edits").unwrap();
        self.prior = json!({"lease":Uuid::new_v4(),"job_uid":Uuid::new_v4(),"pod_uid":Uuid::new_v4(),"generation":7});
        let mut order = self.prior.clone();
        order["kind"] = json!("Sync");
        order["assignment"] = json!(f.assignment);
        order["main"] = json!(f.main);
        let result = run(
            f,
            dir,
            &GitClient::with_default_policy(InterruptedGit(f.repo.clone())),
            &order,
        );
        ensure(
            result.is_err() && f.repo.join(".git/index.lock").is_file(),
            "interrupted Git did not leave its lock",
        )?;
        let job = self.prior["job_uid"].as_str().unwrap().parse().unwrap();
        let pod = self.prior["pod_uid"].as_str().unwrap().parse().unwrap();
        let specimen = json!({"apiVersion":"v1","kind":"Pod","metadata":{"namespace":"cicd","uid":pod,
            "ownerReferences":[{"kind":"Job","apiVersion":"batch/v1","uid":job,"controller":true}]},"spec":{"containers":[{"name":"writer"}]},
            "status":{"phase":"Failed","containerStatuses":[{"name":"writer","state":{"terminated":{"reason":"OOMKilled","exitCode":137,"finishedAt":"2026-12-05T07:00:00Z"}}}]}});
        self.exact_stop = writer_oom_stopped(&specimen, "cicd", job, pod)
            && !writer_oom_stopped(&specimen, "cicd", job, Uuid::new_v4());
        Ok(())
    }
    fn recover(&mut self) -> Result<(), String> {
        let f = self.workspace.fixture.as_ref().unwrap();
        let dir = self.workspace.temp.as_deref().unwrap();
        let mut order = json!({"lease":Uuid::new_v4(),"job_uid":Uuid::new_v4(),"pod_uid":Uuid::new_v4(),"generation":8,
            "assignment":f.assignment,"kind":"Sync","main":f.main});
        let lock = f.repo.join(".git/index.lock");
        fs::write(f.repo.join(".git/unrelated.lock"), "other").unwrap();
        let without = run(f, dir, f.git.as_ref(), &order);
        let mut wrong = self.prior.clone();
        wrong["pod_uid"] = json!(Uuid::new_v4());
        order["stopped_predecessor"] = wrong;
        let foreign = run(f, dir, f.git.as_ref(), &order);
        self.preserved = without.is_err()
            && foreign.is_err()
            && lock.is_file()
            && fs::read_to_string(f.repo.join("work-in-progress")).unwrap() == "retain my edits";
        ensure(self.exact_stop, "prior writer does not have OOM stop proof")?;
        order["stopped_predecessor"] = self.prior.clone();
        match run(f, dir, f.git.as_ref(), &order)? {
            WriterMessage::Prepared { checkout } => self.prepared = Some(checkout),
            other => return Err(format!("refused successor {other:?}")),
        };
        Ok(())
    }
    fn checkpoint(&self) -> Result<(), String> {
        let f = self.workspace.fixture.as_ref().unwrap();
        let c = self.prepared.as_ref().unwrap();
        ensure(
            self.preserved
                && !f.repo.join(".git/index.lock").exists()
                && fs::read_to_string(f.repo.join(".git/unrelated.lock")).unwrap() == "other"
                && git(
                    f.git.as_ref(),
                    &f.repo,
                    &["show", &format!("{}:work-in-progress", c.checkpoint)],
                ) == "retain my edits",
            "missing original checkpoint, or a foreign writer or file was affected",
        )
    }
}
#[test]
fn successor_recovers_only_the_exact_interrupted_writers_index_lock() {
    let steps=Steps::<Recovery>::new()
        .given("the K3s supervisor can detect container termination reason OOMKilled for a prior Pod UID",|w,_|w.interrupt())
        .when("the replacement attempt acquires the PVC after OOMKill termination is confirmed",|w,_|w.recover())
        .then("stale Git lockfiles left by the killed container are removed safely before checkout work begins",|w,_|w.checkpoint());
    verify_scenarios(
        include_str!("../../features/forge_k8s_pod_supervisor.feature"),
        &steps,
        &["Confirmed Pod OOMKill cleans up stale workspace locks on the next lease"],
    )
    .unwrap();
}
#[test]
fn dirty_edits_survive_the_interrupted_writer_before_rebase() {
    let steps=Steps::<Recovery>::new()
        .given("the proxy can inspect its persistent workspace for uncommitted edits and stale Git lockfiles",|w,_|w.interrupt())
        .when("the proxy starts synchronization after an interrupted attempt left uncommitted edits or a stale index lock",|w,_|w.recover())
        .then("the proxy clears any orphaned lockfile under its single-pod PVC authority and checkpoints the dirty edits first",|w,_|w.checkpoint())
        .then("rebase begins only after the working tree is clean so no feature work is lost",|w,_|{
            let f=w.workspace.fixture.as_ref().unwrap();let c=w.prepared.as_ref().unwrap();
            ensure(c.candidate!=c.checkpoint && git(f.git.as_ref(),&f.repo,&["status","--porcelain"]).is_empty()
                && git(f.git.as_ref(),&f.repo,&["show","HEAD:work-in-progress"])=="retain my edits"
                && git(f.git.as_ref(),&f.repo,&["merge-base",&f.main,"HEAD"])==f.main,"dirty work was lost or main ancestry differs")
        });
    verify_scenarios(
        include_str!("../../features/agent_proxy_workspace_sync.feature"),
        &steps,
        &["Dirty working tree changes are checkpointed before synchronization starts"],
    )
    .unwrap();
}

/// Git reached a real source conflict; the Pod died before returning the paths
/// or a termination attachment. Its unmerged index is left intact on the PVC.
struct LostRebaseReply;
impl IoClient for LostRebaseReply {
    type Request = ProcessRequest;
    type Response = ProcessResponse;
    type Error = ProcessError;
    fn execute(&self, request: ProcessRequest) -> Result<ProcessResponse, ProcessError> {
        let rebasing = request.argv.iter().any(|arg| arg == "rebase");
        let response = SystemProcessClient::default().execute(request)?;
        if rebasing && !response.status.success() {
            return Err(ProcessError::CleanupUnconfirmed(
                "writer stopped after conflicting rebase".into(),
            ));
        }
        Ok(response)
    }
}

/// Lose the reply after the local atomic ref update, before the replacement
/// can report the conflict to its controller.
struct LostCheckpointReply;
impl IoClient for LostCheckpointReply {
    type Request = ProcessRequest;
    type Response = ProcessResponse;
    type Error = ProcessError;
    fn execute(&self, request: ProcessRequest) -> Result<ProcessResponse, ProcessError> {
        let transfer = request.argv.iter().any(|s| s == "fetch")
            && request
                .argv
                .iter()
                .any(|s| s.contains(":refs/forge/workspace/"));
        let response = SystemProcessClient::default().execute(request)?;
        if transfer && response.status.success() {
            return Err(ProcessError::CleanupUnconfirmed(
                "checkpoint reply lost".into(),
            ));
        }
        Ok(response)
    }
}
#[test]
fn a_confirmed_dead_sync_transfers_the_existing_conflict_and_original_refs_to_the_successors_repair(
) {
    let mut world = World::default();
    world.seed().unwrap();
    let dir = world.temp.as_deref().unwrap();
    let f = world.fixture.as_ref().unwrap();
    // Both main and the local agent independently added this file.
    super::save(
        f.git.as_ref(),
        &f.repo,
        "main-only",
        "independent feature content",
    );
    let checkpoint = git(f.git.as_ref(), &f.repo, &["rev-parse", "HEAD"]);
    let identity = |generation| json!({"lease":Uuid::new_v4(),"pod_uid":Uuid::new_v4(),"job_uid":Uuid::new_v4(),"generation":generation});
    let order = |id: &Value| {
        let mut order = id.clone();
        order["kind"] = json!("Sync");
        order["main"] = json!(f.main);
        order["assignment"] = json!(f.assignment);
        order
    };
    let prior = identity(13);
    assert!(run(
        f,
        dir,
        &GitClient::with_default_policy(LostRebaseReply),
        &order(&prior)
    )
    .is_err());
    let index = git(f.git.as_ref(), &f.repo, &["ls-files", "--unmerged"]);
    assert!(!index.is_empty());
    let next = identity(14);
    let mut request = order(&next);
    let lock = f.repo.join(".git/index.lock");
    fs::write(&lock, b"held by stopped git").unwrap();
    request["stopped_predecessor"] = identity(13);
    assert!(!matches!(
        run(f, dir, f.git.as_ref(), &request),
        Ok(WriterMessage::Conflict { .. })
    ));
    assert!(lock.exists());
    let onto = f.repo.join(".git/rebase-merge/onto");
    let original_onto = fs::read(&onto).unwrap();
    fs::write(&onto, format!("{checkpoint}\n")).unwrap();
    request["stopped_predecessor"] = prior.clone();
    assert!(!matches!(
        run(f, dir, f.git.as_ref(), &request),
        Ok(WriterMessage::Conflict { .. })
    ));
    assert!(lock.exists());
    fs::write(&onto, original_onto).unwrap();
    assert!(run(
        f,
        dir,
        &GitClient::with_default_policy(LostCheckpointReply),
        &request
    )
    .is_err());
    // No subsequent index lock exists. The durable marker pins the original
    // stopped writer and the new order recovers from the lost transfer reply.
    let next = identity(15);
    let request = order(&next);
    let WriterMessage::Conflict { conflict } = run(f, dir, f.git.as_ref(), &request).unwrap()
    else {
        panic!("missing adopted source conflict")
    };
    assert_eq!(conflict.paths, ["main-only"]);
    assert_eq!(conflict.main_revision, f.main);
    assert_eq!(conflict.feature_revision, checkpoint);
    assert!(!lock.exists());
    assert_eq!(
        git(f.git.as_ref(), &f.repo, &["ls-files", "--unmerged"]),
        index
    );
    for field in ["checkpoint", "main", "feature", "remote-ready"] {
        let saved = |id: &Value| {
            git(
                f.git.as_ref(),
                &f.repo,
                &[
                    "rev-parse",
                    &format!(
                        "refs/forge/workspace/{}/{field}",
                        id["lease"].as_str().unwrap()
                    ),
                ],
            )
        };
        assert_eq!(saved(&prior), saved(&next));
    }
    // The normal replacement Repair order continues the adopted namespace.
    fs::write(
        f.repo.join("main-only"),
        "resolved without losing the feature edit",
    )
    .unwrap();
    git(f.git.as_ref(), &f.repo, &["add", "--", "main-only"]);
    let mut repair = order(&identity(16));
    repair["kind"] = json!("Repair");
    repair["repair"] = json!({"task_id":next["lease"],"conflict":conflict});
    let WriterMessage::Prepared { checkout } =
        run_action(f, dir, f.git.as_ref(), &repair, "continue").unwrap()
    else {
        panic!("lost repair checkpoint")
    };
    assert_eq!(checkout.checkpoint, checkpoint);
    assert_eq!(
        git(f.git.as_ref(), &f.repo, &["show", "HEAD:main-only"]),
        "resolved without losing the feature edit"
    );
    assert_eq!(
        git(f.git.as_ref(), &f.repo, &["merge-base", &f.main, "HEAD"]),
        f.main
    );
}

#[test]
fn a_conflicting_merge_amendment_is_owner_repairable_and_abort_restores_its_graph() {
    for abort in [false, true] {
        let mut world = World::default();
        world.seed().unwrap();
        let f = world.fixture.as_ref().unwrap();
        let dir = world.temp.as_deref().unwrap();
        let g = f.git.as_ref();
        git(g, &f.repo, &["switch", "-c", "topic"]);
        super::save(g, &f.repo, "topic-only", "side history");
        git(g, &f.repo, &["switch", "feature/codex"]);
        super::save(g, &f.repo, "first-parent", "first parent history");
        git(g, &f.repo, &["merge", "--no-ff", "--no-commit", "topic"]);
        fs::write(f.repo.join("main-only"), "recorded only at integration").unwrap();
        git(g, &f.repo, &["add", "--", "main-only"]);
        git(
            g,
            &f.repo,
            &["commit", "-qm", "integrate with independent change"],
        );
        let checkpoint = git(g, &f.repo, &["rev-parse", "HEAD"]);
        let branch = git(g, &f.remote, &["rev-parse", "refs/heads/feature/codex"]);
        let identity = |generation| json!({"lease":Uuid::new_v4(),"job_uid":Uuid::new_v4(),"pod_uid":Uuid::new_v4(),"generation":generation});
        let order = |id: &Value, kind| {
            let mut order = id.clone();
            order["kind"] = json!(kind);
            order["assignment"] = json!(f.assignment);
            order["main"] = json!(f.main);
            order
        };
        let first = identity(1);
        let result = run(f, dir, g, &order(&first, "Sync")).unwrap();
        let WriterMessage::Conflict { conflict } = result else {
            panic!("a real source conflict must reach the branch owner: {result:?}")
        };
        assert_eq!(conflict.feature_revision, checkpoint);
        assert_eq!(conflict.main_revision, f.main);
        assert_eq!(conflict.paths, ["main-only"]);
        assert_eq!(git(g, &f.repo, &["rev-parse", "MERGE_HEAD"]), f.main);
        let next = identity(2);
        let mut adopt = order(&next, "Sync");
        adopt["stopped_predecessor"] = first;
        let merge_head = f.repo.join(".git/MERGE_HEAD");
        let pinned = fs::read(&merge_head).unwrap();
        fs::write(&merge_head, format!("{}\n{}\n", f.main, checkpoint)).unwrap();
        assert!(!matches!(
            run(f, dir, g, &adopt),
            Ok(WriterMessage::Conflict { .. })
        ));
        assert_eq!(git(g, &f.repo, &["rev-parse", "HEAD"]), checkpoint);
        fs::write(&merge_head, pinned).unwrap();
        let adopted = run(f, dir, g, &adopt).unwrap();
        assert!(matches!(adopted,WriterMessage::Conflict{conflict: saved} if saved==conflict));
        let mut repair = order(&identity(3), "Repair");
        repair["repair"] = json!({"task_id":next["lease"],"conflict":conflict});
        if abort {
            repair["repair"]["stage"] = json!({"aborting":{"first_error":"owner could not resolve","retry_error":"owner cancelled"}});
            assert!(
                matches!(run_action(f,dir,g,&repair,"abort").unwrap(),WriterMessage::Aborted{checkpoint: saved} if saved==checkpoint)
            );
            assert_eq!(git(g, &f.repo, &["rev-parse", "HEAD"]), checkpoint);
            assert_eq!(
                fs::read_to_string(f.repo.join("main-only")).unwrap(),
                "recorded only at integration"
            );
        } else {
            fs::write(f.repo.join("main-only"), "owner integrated both edits").unwrap();
            git(g, &f.repo, &["add", "--", "main-only"]);
            let resolved = git(g, &f.repo, &["write-tree"]);
            let result = run_action(f, dir, g, &repair, "continue").unwrap();
            let WriterMessage::Prepared { checkout } = result else {
                panic!("repair did not reach verification: {result:?}")
            };
            assert_eq!(checkout.candidate_tree, resolved);
            assert_eq!(checkout.checkpoint, checkpoint);
            assert!(checkout.bundle.is_some());
            assert_eq!(
                fs::read_to_string(f.repo.join("main-only")).unwrap(),
                "owner integrated both edits"
            );
            assert_eq!(
                fs::read_to_string(f.repo.join("topic-only")).unwrap(),
                "side history"
            );
            git(
                g,
                &f.repo,
                &["merge-base", "--is-ancestor", &f.main, &checkout.candidate],
            );
        }
        assert_eq!(git(g, &f.repo, &["status", "--porcelain"]), "");
        assert!(!f.repo.join(".git/MERGE_HEAD").exists());
        assert_eq!(
            git(g, &f.remote, &["rev-parse", "refs/heads/feature/codex"]),
            branch
        );
        assert_eq!(git(g, &f.remote, &["rev-parse", "refs/heads/main"]), f.main);
    }
}
