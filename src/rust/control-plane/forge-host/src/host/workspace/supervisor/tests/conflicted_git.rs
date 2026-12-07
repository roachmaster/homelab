//! Run the projected writer against a real conflicting Git remote when the simulated
//! kubelet sees its grant. Supervisor, proxy, local health socket and checkout use
//! their normal consumers. The database transport and Kubernetes API are fixtures.
use super::*;
use crate::workspace_wake::{CoordinatorHealth, Request};
use forge_clients::{
    fs::{FsConfig, FsService, SystemFsClient},
    git::GitClient,
};
use forge_core::{bootstrap::Registry, provider::Factory};
use forge_postgres::boot::register_workspace_store_with;
use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use forge_work::worker::workspace_sync::{
    write_termination, WorkspaceJobOrder, WorkspaceWriterTask,
};
use std::{
    fs,
    os::unix::net::UnixListener,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

struct Repositories {
    root: PathBuf,
    remote: PathBuf,
    main: String,
    feature: String,
}
impl Drop for Repositories {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
fn git(dir: &Path, args: &[&str]) -> String {
    let mut configured = vec![
        "-c",
        "user.name=fixture",
        "-c",
        "user.email=fixture@forge.invalid",
    ];
    configured.extend_from_slice(args);
    String::from_utf8(GitClient::default().run_bytes(dir, &configured).unwrap())
        .unwrap()
        .trim()
        .into()
}
impl Repositories {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "forge-owner-restart-{}",
            forge_mcp::db::util::token_hex(12)
        ));
        fs::create_dir(&root).unwrap();
        let remote = root.join("origin.git");
        git(
            &root,
            &["init", "--bare", "--initial-branch=main", "origin.git"],
        );
        git(&root, &["clone", "origin.git", "seed"]);
        let seed = root.join("seed");
        let commit = |contents: &str| {
            fs::write(seed.join("shared"), contents).unwrap();
            git(&seed, &["add", "shared"]);
            git(&seed, &["commit", "-qm", contents]);
            git(&seed, &["rev-parse", "HEAD"])
        };
        commit("base");
        git(&seed, &["push", "origin", "main"]);
        git(&seed, &["switch", "-c", "feature/grok"]);
        let feature = commit("feature change");
        git(&seed, &["push", "origin", "feature/grok"]);
        git(&seed, &["switch", "main"]);
        let main = commit("main change");
        git(&seed, &["push", "origin", "main"]);
        fs::create_dir(root.join("fence")).unwrap();
        Self {
            root,
            remote,
            main,
            feature,
        }
    }
}

#[derive(Clone)]
struct Node {
    interrupt_abort: Arc<AtomicBool>,
    wire: Wire,
    repos: Arc<Repositories>,
}
impl IoClient for Node {
    type Request = ApiRequest;
    type Response = ApiReply;
    type Error = String;
    fn execute(&self, request: ApiRequest) -> Result<ApiReply, String> {
        let project = matches!(&request,ApiRequest::Replace(path,_) if path==MAP);
        let reply = self.wire.execute(request)?;
        if project && reply.status == 200 {
            let mut objects = self.wire.0.lock().unwrap();
            let bytes = objects.map["data"]["order.json"]
                .as_str()
                .unwrap()
                .as_bytes();
            let pod = objects.pod.as_ref().unwrap();
            let labels = &pod["metadata"]["labels"];
            let label = |key: &str| labels[key].as_str().unwrap();
            let job_uid = pod["metadata"]["ownerReferences"][0]["uid"]
                .as_str()
                .unwrap();
            let pod_uid = pod["metadata"]["uid"].as_str().unwrap();
            let order = WorkspaceJobOrder::read(
                bytes,
                "workspace-job",
                label("forge.thedevex.com/workspace-agent"),
                label("forge.thedevex.com/workspace-lease"),
                job_uid,
                pod_uid,
            )?;
            let outcome = WorkspaceWriterTask {
                git: &GitClient::default(),
                fs: &FsService::from_io(SystemFsClient::new(FsConfig::default())),
                checkout: &self.repos.root.join("checkout"),
                evidence: &self.repos.root.join("fence"),
                remote: self.repos.remote.to_str().unwrap(),
                action: pod["metadata"]["annotations"]["forge.thedevex.com/workspace-action"]
                    .as_str()
                    .unwrap(),
            }
            .run(order)?;
            // The pod dies after Git restored the checkpoint but before it can attest completion.
            if matches!(
                &outcome,
                forge_work::worker::workspace_sync::WriterMessage::Aborted { .. }
            ) && self.interrupt_abort.swap(false, Ordering::SeqCst)
            {
                let mut killed = done("writer", None);
                killed["state"]["terminated"]["exitCode"] = json!(137);
                killed["state"]["terminated"]["reason"] = json!("OOMKilled");
                objects.pod.as_mut().unwrap()["status"] = json!({"phase":"Failed","containerStatuses":[killed],"initContainerStatuses":[done("verify-writer",None)]});
                return Ok(reply);
            }
            let (mut attachment, mut termination) = (Vec::new(), Vec::new());
            write_termination(&outcome, &mut attachment, &mut termination)?;
            let record = serde_json::from_slice(&termination).map_err(|e| e.to_string())?;
            objects.pod.as_mut().unwrap()["status"] = json!({"phase":"Succeeded","containerStatuses":[done("writer",Some(&record))],"initContainerStatuses":[done("verify-writer",None)]});
        }
        Ok(reply)
    }
}

struct Environment {
    interrupt_abort: Arc<AtomicBool>,
    repos: Arc<Repositories>,
    db: Arc<WorkspaceDatabase>,
    wire: Wire,
    listener: UnixListener,
    socket: PathBuf,
}
impl Environment {
    fn new() -> Self {
        let repos = Arc::new(Repositories::new());
        let wire = Wire::default();
        wire.0.lock().unwrap().map = json!({"kind":"ConfigMap","metadata":{"namespace":"cicd","name":"forge-grok-writer-grant","resourceVersion":"1"}});
        let db = Arc::new(WorkspaceDatabase::assigned(grok_assignment()));
        db.desire(Target {
            sequence: 1,
            revision: repos.main.clone(),
        });
        #[cfg(target_os = "macos")]
        let socket = {
            static NEXT_SOCK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let seq = NEXT_SOCK.fetch_add(1, Ordering::Relaxed);
            PathBuf::from(format!("/tmp/fg-cg-{}-{seq}.sock", std::process::id()))
        };
        #[cfg(not(target_os = "macos"))]
        let socket = repos.root.join("turn.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        Self {
            interrupt_abort: Default::default(),
            repos,
            db,
            wire,
            listener,
            socket,
        }
    }
    fn exchange(
        &self,
        health: &mut CoordinatorHealth,
        proxy: &impl Task<Input = ()>,
        request: Request,
    ) -> Result<bool, String> {
        std::thread::scope(|s| {
            let caller = s.spawn(|| request.send(&self.socket));
            health
                .handle(self.listener.accept().map_err(|e| e.to_string())?.0, proxy)
                .map_err(|e| e.to_string())?;
            caller.join().unwrap().map_err(|e| e.to_string())
        })
    }
    fn poll_writer(&self) -> Result<(), String> {
        let sessions = DatabaseSessionFactory::with_transport(
            PgConfig {
                user: "forge_workspace_supervisor".into(),
                ..PgConfig::new("mission-control")
            },
            Arc::new(SupervisorWire(self.db.clone())),
        );
        let supervisor = compose(
            sessions,
            Cluster {
                api: Node {
                    interrupt_abort: self.interrupt_abort.clone(),
                    repos: self.repos.clone(),
                    wire: self.wire.clone(),
                },
                template: Arc::new(template()),
                reports: self.repos.root.clone(),
            },
        )?;
        ensure(
            supervisor.run(())?.delivered == 1,
            "missing projected writer grant",
        )?;
        ensure(
            supervisor.run(())?.recorded == 1,
            "missing stopped writer observation",
        )
    }
}

impl Drop for Environment {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket);
    }
}

#[derive(Default)]
struct World {
    env: Option<Environment>,
    before: Value,
    after: Value,
    ready: bool,
    held: bool,
}
impl World {
    fn start(&mut self) -> Result<(), String> {
        let e = self.env.take().unwrap_or_else(Environment::new);
        let assignment = grok_assignment();
        let proxy = installed_workspace_proxy_with(
            assignment.clone(),
            assignment.coordinator_id()?,
            e.db.clone(),
        )?;
        let mut health = CoordinatorHealth::default();
        ensure(
            e.exchange(&mut health, &proxy, Request::Turn)?,
            "startup did not schedule sync",
        )?;
        e.poll_writer()?;
        for _ in 0..2 {
            ensure(
                e.exchange(&mut health, &proxy, Request::Turn)?,
                "repair turn failed",
            )?;
        }
        self.ready = e.exchange(&mut health, &proxy, Request::Readiness)?;
        self.before = e.db.committed_state().ok_or("missing persisted repair")?;
        self.held = self.ordinary_held(&e)?;
        self.env = Some(e);
        Ok(())
    }
    fn ordinary_held(&self, e: &Environment) -> Result<bool, String> {
        let store = Registry::new()
            .register(register_workspace_store_with(
                grok_assignment(),
                OTHER.parse().unwrap(),
                e.db.clone(),
            )?)
            .map_err(|e| e.to_string())?
            .freeze()
            .map_err(|e| e.to_string())?
            .into_factories()
            .1
            .create()
            .unwrap();
        Ok(!store.acquire_feature("10000000-0000-4000-8000-000000000028".parse().unwrap())?)
    }
    fn restart(&mut self) -> Result<(), String> {
        let e = self.env.as_ref().unwrap();
        let a = grok_assignment();
        let proxy = installed_workspace_proxy_with(a.clone(), a.coordinator_id()?, e.db.clone())?;
        let mut health = CoordinatorHealth::default();
        ensure(
            !e.exchange(&mut health, &proxy, Request::Readiness)?,
            "replacement advertised an unobserved turn",
        )?;
        for _ in 0..2 {
            ensure(
                e.exchange(&mut health, &proxy, Request::Turn)?,
                "replacement lost its repair",
            )?;
        }
        self.ready = e.exchange(&mut health, &proxy, Request::Readiness)?;
        self.after =
            e.db.committed_state()
                .ok_or("missing repair after restart")?;
        Ok(())
    }
    fn exhaust(&mut self) -> Result<(), String> {
        let e = self.env.as_ref().unwrap();
        let a = grok_assignment();
        let proxy = installed_workspace_proxy_with(a.clone(), a.coordinator_id()?, e.db.clone())?;
        let mut health = CoordinatorHealth::default();
        for action in ["continue", "continue", "abort"] {
            e.poll_writer()?;
            let grant: Value = serde_json::from_str(
                e.wire.0.lock().unwrap().map["data"]["order.json"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap();
            ensure(
                grant["repair"]["task_id"] == self.before["repair"]["task_id"],
                "repair identity changed",
            )?;
            let observed = e.wire.0.lock().unwrap().pod.clone().unwrap();
            ensure(
                observed["metadata"]["annotations"]["forge.thedevex.com/workspace-action"]
                    == action,
                "incorrect repair action",
            )?;
            for _ in 0..2 {
                ensure(
                    e.exchange(&mut health, &proxy, Request::Turn)?,
                    "lost repair turn",
                )?;
            }
        }
        self.after = e.db.committed_state().ok_or("missing terminal state")?;
        self.ready = e.exchange(&mut health, &proxy, Request::Readiness)?;
        Ok(())
    }
    fn owner(&self) -> Result<(), String> {
        let e = self.env.as_ref().unwrap();
        let orders = e.db.orders();
        let repairs: Vec<_> = orders.values().filter(|o| o["kind"] == "Repair").collect();
        ensure(repairs.len() == 1, "multiple repair orders")?;
        let intent = repairs[0].clone();
        let r = &intent["repair"];
        ensure(
            intent["assignment"] == json!(grok_assignment())
                && orders
                    .values()
                    .any(|o| o["kind"] == "Sync" && o["lease"] == r["task_id"])
                && r["conflict"]["paths"] == json!(["shared"])
                && r["conflict"]["feature_revision"] == e.repos.feature
                && r["conflict"]["main_revision"] == e.repos.main
                && self.before["repair"] == *r,
            format!("repair lost branch, conflict paths or input revisions: {intent}"),
        )
    }
}

#[test]
fn the_installed_proxy_stays_ready_and_resumes_the_conflicted_git_writer_after_restart() {
    let steps=Steps::<World>::new()
        .given("a rebase onto main can stop on a source conflict in the agent's workspace",|w,_|{
            w.env=Some(Environment::new()); Ok(())
        })
        .when("the proxy detects a rebase conflict during synchronization",|w,_|w.start())
        .then("the proxy pod stays healthy for status, heartbeats, and repair execution",|w,_|ensure(w.ready,"repair turns did not renew coordinator health"))
        .then("exactly one conflict-resolution assignment is queued for the proxy's own agent rather than the orchestrator",|w,_|w.owner())
        .then("the workspace remains in the conflicted rebase state while new ordinary feature claims for that branch are deferred",|w,_|{
            let checkout=w.env.as_ref().unwrap().repos.root.join("checkout");
            ensure(w.held && checkout.join(".git/rebase-merge").is_dir() && git(&checkout,&["diff","--diff-filter=U","--name-only"])=="shared","feature work acquired the conflicted checkout or the conflict was discarded")
        })
        .given("the proxy can bound automatic conflict repair to one retry and record the pre-rebase branch tip",|w,_|w.start())
        .when("the owning agent's initial conflict repair fails and the single retry also fails",|w,_|w.exhaust())
        .then("the proxy aborts the in-progress rebase and restores the clean pre-rebase branch checkout",|w,_|{
            let repos=&w.env.as_ref().unwrap().repos;
            let checkout=repos.root.join("checkout");
            ensure(git(&checkout,&["rev-parse","HEAD"])==repos.feature && git(&checkout,&["branch","--show-current"])=="feature/grok" &&
                !checkout.join(".git/rebase-merge").exists() && git(&checkout,&["status","--porcelain"]).is_empty(),"checkpoint or clean branch was not restored")
        })
        .then("the proxy stays running with the repair surfaced in a terminal failed state",|w,_|{
            let failed=&w.after["repair"]["stage"]["failed"];
            ensure(w.ready && failed["restored"]==w.before["repair"]["conflict"]["feature_revision"] &&
                ["first_error","retry_error"].iter().all(|s|failed[s].as_str().is_some_and(|v|!v.is_empty())) && w.after["writer"].is_null(),"terminal repair is missing its evidence")
        })
        .then("ordinary feature publication on that branch remains held with no further automatic retry",|w,_|{
            let e=w.env.as_ref().unwrap();
            let orders=e.db.orders();
            ensure(w.ordinary_held(e)? && orders.len()==4 && e.wire.0.lock().unwrap().creates==4 &&
                git(&e.repos.remote,&["rev-parse","refs/heads/feature/grok"])==e.repos.feature,"unexpected retry, lease or push")
        })
        .given("the proxy can persist active conflict-repair state across pod restarts",|w,_|w.start())
        .when("the proxy pod restarts while a conflict repair is already in progress",|w,_|w.restart())
        .then("the replacement pod comes up healthy and resumes the existing repair assignment for the owning agent",|w,_|{
            w.owner()?;ensure(w.ready && w.after["writer"]==w.before["writer"] && w.before["writer"].get("Repair").is_some(),"replacement did not hold the prior repair lease")
        })
        .then("synchronization does not restart from scratch or create a duplicate repair assignment",|w,_|{
            let e=w.env.as_ref().unwrap();
            ensure(w.before==w.after && e.db.orders().len()==2 && e.wire.0.lock().unwrap().creates==1 &&
                git(&e.repos.root.join("checkout"),&["diff","--diff-filter=U","--name-only"])=="shared",
                "replayed turn reset Git or duplicated durable orders")
        });
    let source = include_str!(
        "../../../../../../../authoring/forge-scene/features/agent_proxy_workspace_sync.feature"
    );
    assert_eq!(
        verify_scenarios(
            source,
            &steps,
            &[
                "A conflict is assigned to the proxy's own agent while ordinary work waits",
                "A restart during repair resumes the same assignment without restarting sync",
                "A failed repair is retried once and then aborts back to the pre-rebase checkout"
            ]
        )
        .unwrap()
        .scenarios,
        3
    );
}

#[test]
fn an_interrupted_abort_requires_a_new_fenced_writer_to_attest_the_same_clean_checkpoint() {
    let mut w = World::default();
    w.start().unwrap();
    w.env
        .as_ref()
        .unwrap()
        .interrupt_abort
        .store(true, Ordering::SeqCst);
    w.exhaust().unwrap();
    let e = w.env.as_ref().unwrap();
    let interrupted = w.after.clone();
    assert_eq!(interrupted["abort_ooms"], 1);
    assert!(interrupted["repair"]["stage"].get("aborting").is_some());
    assert_eq!(
        interrupted["repair"]["task_id"],
        w.before["repair"]["task_id"]
    );
    assert!(w.ordinary_held(e).unwrap());
    let before = e.db.orders();
    let aborts: Vec<_> = before
        .values()
        .filter(|row| row["repair"]["stage"].get("aborting").is_some())
        .collect();
    assert_eq!(aborts.len(), 2);
    assert_ne!(aborts[0]["lease"], aborts[1]["lease"]);
    assert_eq!(aborts[0]["repair"], aborts[1]["repair"]);
    let a = grok_assignment();
    // A replacement coordinator recovers the outstanding abort, without launching another repair.
    let proxy =
        installed_workspace_proxy_with(a.clone(), a.coordinator_id().unwrap(), e.db.clone())
            .unwrap();
    let mut health = CoordinatorHealth::default();
    e.poll_writer().unwrap();
    for _ in 0..3 {
        assert!(e.exchange(&mut health, &proxy, Request::Turn).unwrap());
    }
    let terminal = e.db.committed_state().unwrap();
    assert!(terminal["writer"].is_null());
    assert_eq!(
        terminal["repair"]["stage"]["failed"]["restored"],
        e.repos.feature
    );
    assert_eq!(
        git(&e.repos.root.join("checkout"), &["status", "--porcelain"]),
        ""
    );
    assert_eq!(
        git(&e.repos.root.join("checkout"), &["rev-parse", "HEAD"]),
        e.repos.feature
    );
    assert_eq!(e.db.orders(), before);
    assert_eq!(e.wire.0.lock().unwrap().creates, 5);
}
