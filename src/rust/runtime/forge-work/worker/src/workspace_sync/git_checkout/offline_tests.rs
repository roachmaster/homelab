//! Offline tests driving `WorkspaceCheckout` (`git_checkout.rs` and
//! `projection.rs`) over scripted `GitOps` and `FsOps` doubles.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::Mutex;
use std::time::Duration;

use forge_clients::fs::{FsError, FsRequest, FsResponse, FsService};
use forge_clients::git::{GitError, GitOps, GitPolicy};
use forge_clients::process::{
    EnvPolicy, ProcessRequest, StdinPolicy, StdioPolicy, TeardownPolicy, TimeoutPolicy,
};
use forge_core::io_client::IoClient;
use uuid::Uuid;

use crate::worker::workspace_sync::{
    Assignment, CheckoutError, CheckoutReceipt, Repair, SyncAttempt, SyncScope, WorkspaceCheckout,
};

struct DispatchGit {
    policy: GitPolicy,
    calls: Mutex<Vec<String>>,
    handler: Box<dyn Fn(&str) -> Result<Vec<u8>, GitError> + Send + Sync>,
    bundle: Mutex<Vec<u8>>,
}

impl DispatchGit {
    fn new(
        bundle: Vec<u8>,
        handler: impl Fn(&str) -> Result<Vec<u8>, GitError> + Send + Sync + 'static,
    ) -> Self {
        Self {
            policy: GitPolicy::default(),
            calls: Mutex::new(Vec::new()),
            handler: Box::new(handler),
            bundle: Mutex::new(bundle),
        }
    }
}

impl GitOps for DispatchGit {
    fn policy(&self) -> &GitPolicy {
        &self.policy
    }
    fn build_request(
        &self,
        _repo: &Path,
        args: &[&str],
        _timeout_override: Option<Duration>,
    ) -> ProcessRequest {
        ProcessRequest {
            argv: args.iter().map(|s| (*s).to_string()).collect(),
            cwd: Some(PathBuf::from("/tmp")),
            env: EnvPolicy::Inherit,
            stdin: StdinPolicy::Null,
            stdio: StdioPolicy::Capture {
                max_stdout: None,
                max_stderr: None,
                discard_stderr: false,
            },
            timeout: TimeoutPolicy::Bounded(Duration::from_secs(5)),
            teardown: TeardownPolicy::KillChild,
            credentials: None,
        }
    }
    fn run_bytes(&self, _repo: &Path, args: &[&str]) -> Result<Vec<u8>, GitError> {
        let joined = args.join(" ");
        self.calls.lock().unwrap().push(joined.clone());
        (self.handler)(&joined)
    }
    fn workspace_bundle(&self, _repo: &Path, _branch: &str) -> Result<Vec<u8>, GitError> {
        Ok(self.bundle.lock().unwrap().clone())
    }
    fn run_bytes_with_timeout(
        &self,
        repo: &Path,
        args: &[&str],
        _timeout: Duration,
    ) -> Result<Vec<u8>, GitError> {
        self.run_bytes(repo, args)
    }
}

struct ScriptedFs {
    symlinks: BTreeMap<PathBuf, bool>,
    exists: BTreeMap<PathBuf, bool>,
    dirs: BTreeMap<PathBuf, bool>,
    dir_entries: BTreeMap<PathBuf, Vec<String>>,
    lens: BTreeMap<PathBuf, u64>,
    bytes: BTreeMap<PathBuf, Vec<u8>>,
}

impl ScriptedFs {
    fn service(ws: &Path) -> FsService {
        let mut s = Self {
            symlinks: BTreeMap::new(),
            exists: BTreeMap::new(),
            dirs: BTreeMap::new(),
            dir_entries: BTreeMap::new(),
            lens: BTreeMap::new(),
            bytes: BTreeMap::new(),
        };
        s.exists.insert(ws.to_path_buf(), true);
        s.dirs.insert(ws.to_path_buf(), true);
        s.dir_entries
            .insert(ws.to_path_buf(), vec![".git".to_string()]);
        s.dirs.insert(ws.join(".git"), true);
        FsService::from_io(s)
    }
}

impl IoClient for ScriptedFs {
    type Request = FsRequest;
    type Response = FsResponse;
    type Error = FsError;

    fn execute(&self, request: FsRequest) -> Result<FsResponse, FsError> {
        Ok(match request {
            FsRequest::IsSymlink(p) => FsResponse::Bool(*self.symlinks.get(&p).unwrap_or(&false)),
            FsRequest::Exists(p) => FsResponse::Bool(*self.exists.get(&p).unwrap_or(&false)),
            FsRequest::IsDir(p) => FsResponse::Bool(*self.dirs.get(&p).unwrap_or(&false)),
            FsRequest::IsFile(p) => FsResponse::Bool(self.bytes.contains_key(&p)),
            FsRequest::ListDir(p) => {
                FsResponse::Entries(self.dir_entries.get(&p).cloned().unwrap_or_default())
            }
            FsRequest::FileLen(p) => FsResponse::Len(*self.lens.get(&p).unwrap_or(&0)),
            FsRequest::ReadBytes(p) => {
                FsResponse::Bytes(self.bytes.get(&p).cloned().unwrap_or_default())
            }
            FsRequest::WriteBytes { .. }
            | FsRequest::CreateDirAll(_)
            | FsRequest::RemoveFile(_) => FsResponse::Unit,
            other => panic!("unexpected fs request: {other:?}"),
        })
    }
}

struct AcceptGate;
impl IoClient for AcceptGate {
    type Request = CheckoutReceipt;
    type Response = ();
    type Error = String;
    fn execute(&self, _req: CheckoutReceipt) -> Result<(), String> {
        Ok(())
    }
}

fn sample_scope() -> SyncScope {
    SyncScope {
        owner: "forge-owner".into(),
        project: "homelab".into(),
        agent: "agy".into(),
    }
}

fn sample_assignment() -> Assignment {
    Assignment {
        scope: sample_scope(),
        namespace: "homelab".into(),
        claim: "claim-1".into(),
        branch: "feature/agy".into(),
    }
}

fn oid(ch: char) -> String {
    ch.to_string().repeat(40)
}

#[test]
fn git_checkout_prepare_and_publish_verified_work_offline() {
    let ws = PathBuf::from("/tmp/forge-checkout-offline");
    let assignment = sample_assignment();
    let fs = ScriptedFs::service(&ws);

    let main_oid = oid('1');
    let remote_oid = oid('2');
    let ckpt_oid = oid('3');
    let cand_oid = oid('5');
    let tree_oid = oid('6');
    let lease = Uuid::from_u128(0x9991);
    let ns = format!("refs/forge/workspace/{lease}");

    let bundle_bytes =
        format!("# v2 git bundle\n{cand_oid} refs/heads/feature/agy\n\nPACKdata").into_bytes();

    let m = main_oid.clone();
    let r = remote_oid.clone();
    let k = ckpt_oid.clone();
    let c = cand_oid.clone();
    let t = tree_oid.clone();
    let ns_c = ns.clone();
    let head_phase = Mutex::new(0u32);

    let git = DispatchGit::new(bundle_bytes, move |cmd| {
        if cmd.contains("config --local") {
            return Ok(b"remote.origin.url\n/var/empty/remote.git\0".to_vec());
        }
        if cmd.contains("status --porcelain")
            || cmd.contains("ls-files")
            || cmd.contains("merge-base")
            || cmd.contains("update-ref")
            || cmd.contains(" rebase ")
            || cmd.contains("rev-list")
            || cmd.contains("fetch --atomic")
            || cmd.contains("push --porcelain")
        {
            return Ok(Vec::new());
        }
        if cmd.contains("symbolic-ref HEAD") {
            return Ok(b"refs/heads/feature/agy\n".to_vec());
        }
        if cmd.contains("for-each-ref") {
            return Ok(Vec::new());
        }
        if cmd.contains(&format!("{ns_c}/feature")) {
            return Ok(format!("{r}\n").into_bytes());
        }
        if cmd.contains(&format!("{ns_c}/main")) {
            return Ok(format!("{m}\n").into_bytes());
        }
        if cmd.contains(&format!("{ns_c}/checkpoint")) {
            return Ok(format!("{k}\n").into_bytes());
        }
        if cmd.contains("refs/forge/origin/main") {
            return Ok(format!("{m}\n").into_bytes());
        }
        if cmd.contains("refs/forge/origin/feature") {
            return Ok(format!("{r}\n").into_bytes());
        }
        if cmd.contains("HEAD^{tree}") {
            return Ok(format!("{t}\n").into_bytes());
        }
        if cmd.contains("rev-parse --verify HEAD") {
            let mut p = head_phase.lock().unwrap();
            *p += 1;
            let out = if *p == 1 { &k } else { &c };
            return Ok(format!("{out}\n").into_bytes());
        }
        if cmd.contains("rev-parse --verify") {
            if cmd.ends_with("HEAD") {
                return Ok(format!("{c}\n").into_bytes());
            }
            if cmd.contains("origin") || cmd.contains("main") {
                return Ok(format!("{m}\n").into_bytes());
            }
            return Ok(format!("{r}\n").into_bytes());
        }
        Ok(Vec::new())
    });

    let checkout =
        WorkspaceCheckout::new(&git, &fs, ws, "/var/empty/remote.git".into(), assignment).unwrap();
    let attempt = SyncAttempt {
        scope: sample_scope(),
        lease,
        main_revision: main_oid,
    };
    let receipt = checkout.prepare(attempt).unwrap();
    assert_eq!(receipt.candidate, cand_oid);
    assert_eq!(receipt.candidate_tree, tree_oid);
    checkout.publish_verified(&receipt, &AcceptGate).unwrap();
}

#[test]
fn git_checkout_abort_repair_restores_checkpoint_and_rejects_bad_scope() {
    let ws = PathBuf::from("/tmp/forge-checkout-abort");
    let assignment = sample_assignment();
    let git_empty = DispatchGit::new(vec![], |_| Ok(Vec::new()));
    assert!(WorkspaceCheckout::new(
        &git_empty,
        &ScriptedFs::service(&ws),
        PathBuf::from("relative/ws"),
        "/tmp/remote.git".into(),
        assignment.clone()
    )
    .is_err());

    let main_oid = oid('1');
    let ckpt_oid = oid('3');
    let lease = Uuid::from_u128(0x9992);
    let ns = format!("refs/forge/workspace/{lease}");
    let m = main_oid.clone();
    let k = ckpt_oid.clone();
    let ns_c = ns.clone();

    let git = DispatchGit::new(vec![], move |cmd| {
        if cmd.contains("config --local") {
            return Ok(b"remote.origin.url\n/var/empty/remote.git\0".to_vec());
        }
        if cmd.contains("symbolic-ref HEAD") {
            return Ok(b"refs/heads/feature/agy\n".to_vec());
        }
        if cmd.contains(&format!("{ns_c}/checkpoint")) || cmd.contains("rev-parse --verify HEAD") {
            return Ok(format!("{k}\n").into_bytes());
        }
        if cmd.contains(&format!("{ns_c}/main")) {
            return Ok(format!("{m}\n").into_bytes());
        }
        Ok(Vec::new())
    });
    let fs = ScriptedFs::service(&ws);
    let checkout =
        WorkspaceCheckout::new(&git, &fs, ws, "/var/empty/remote.git".into(), assignment).unwrap();
    let attempt = SyncAttempt {
        scope: sample_scope(),
        lease,
        main_revision: main_oid,
    };
    let restored = checkout.abort_repair(&attempt).unwrap();
    assert_eq!(restored, ckpt_oid);

    let _unused: Option<(&ExitStatus, &Repair, CheckoutError)> = None;
}
