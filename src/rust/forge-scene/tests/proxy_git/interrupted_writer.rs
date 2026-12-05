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
use forge_work_worker::workspace_sync::{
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
        action: "prepare",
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
