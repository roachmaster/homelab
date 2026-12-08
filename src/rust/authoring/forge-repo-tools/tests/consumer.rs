use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::InstanceProvider;
use forge_repo_tools::{
    check_workspace_imports, load_yaml_strict, register_repo_tools_with, validate_packages,
    FmtOptions, RepoFsRequest, RepoFsResponse, RepoProcRequest, RepoProcResponse, RepoToolError,
    RepoToolsConfig,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct MemFs {
    files: Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>>,
}

impl MemFs {
    fn with_files(entries: &[(&str, &str)]) -> Self {
        let mut map = BTreeMap::new();
        for (p, content) in entries {
            map.insert(PathBuf::from(p), content.as_bytes().to_vec());
        }
        Self {
            files: Arc::new(Mutex::new(map)),
        }
    }

    fn is_dir_path(map: &BTreeMap<PathBuf, Vec<u8>>, dir: &Path) -> bool {
        map.keys().any(|k| k.starts_with(dir) && k != dir)
    }
}

impl IoClient for MemFs {
    type Request = RepoFsRequest;
    type Response = RepoFsResponse;
    type Error = RepoToolError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let mut map = self.files.lock().unwrap();
        match request {
            RepoFsRequest::ReadBytes(p) => map
                .get(&p)
                .cloned()
                .map(RepoFsResponse::Bytes)
                .ok_or_else(|| RepoToolError::Io(format!("not found: {}", p.display()))),
            RepoFsRequest::WriteBytes { path, bytes } => {
                map.insert(path, bytes);
                Ok(RepoFsResponse::Unit)
            }
            RepoFsRequest::IsFile(p) => Ok(RepoFsResponse::Bool(map.contains_key(&p))),
            RepoFsRequest::IsDir(p) => Ok(RepoFsResponse::Bool(Self::is_dir_path(&map, &p))),
            RepoFsRequest::ListDir(p) => {
                let mut entries = BTreeSet::new();
                for k in map.keys() {
                    if let Ok(rel) = k.strip_prefix(&p) {
                        if let Some(first) = rel.components().next() {
                            entries.insert(first.as_os_str().to_string_lossy().into_owned());
                        }
                    }
                }
                Ok(RepoFsResponse::Entries(entries.into_iter().collect()))
            }
            RepoFsRequest::WalkFiles { root, skip_dirs } => {
                let mut out = Vec::new();
                for k in map.keys() {
                    if let Ok(rel) = k.strip_prefix(&root) {
                        let skipped = rel.components().any(|c| {
                            let s = c.as_os_str().to_string_lossy();
                            skip_dirs.iter().any(|d| d == s.as_ref())
                        });
                        if !skipped {
                            out.push(k.clone());
                        }
                    }
                }
                Ok(RepoFsResponse::Paths(out))
            }
            other => Err(RepoToolError::Io(format!(
                "unsupported in test MemFs: {other:?}"
            ))),
        }
    }
}

type CallLog = Arc<Mutex<Vec<(String, Vec<String>)>>>;

#[derive(Clone, Default)]
struct RecordingProc {
    calls: CallLog,
    responses: Arc<Mutex<BTreeMap<String, RepoProcResponse>>>,
}

impl RecordingProc {
    fn set_response(&self, program: &str, resp: RepoProcResponse) {
        self.responses
            .lock()
            .unwrap()
            .insert(program.to_string(), resp);
    }

    fn calls(&self) -> Vec<(String, Vec<String>)> {
        self.calls.lock().unwrap().clone()
    }
}

impl IoClient for RecordingProc {
    type Request = RepoProcRequest;
    type Response = RepoProcResponse;
    type Error = RepoToolError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.calls
            .lock()
            .unwrap()
            .push((request.program.clone(), request.args.clone()));
        if let Some(resp) = self.responses.lock().unwrap().get(&request.program) {
            return Ok(resp.clone());
        }
        Ok(RepoProcResponse {
            exit_code: 0,
            stdout: Vec::new(),
            stderr: Vec::new(),
        })
    }
}

fn build_service(
    config: RepoToolsConfig,
    fs: MemFs,
    proc: RecordingProc,
) -> forge_repo_tools::RepoToolsService<MemFs, RecordingProc> {
    let group = register_repo_tools_with(config, fs, proc).unwrap();
    let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
    let ((), factories) = frozen.into_factories();
    let singleton = factories.service.into_singleton().unwrap();
    singleton.acquire().unwrap().clone()
}

#[test]
fn registrar_freezes_and_rejects_duplicate_registration_and_empty_config() {
    let fs = MemFs::default();
    let proc = RecordingProc::default();

    let bad = RepoToolsConfig {
        repo_root: PathBuf::new(),
        rust_root: PathBuf::new(),
    };
    assert!(matches!(
        register_repo_tools_with(bad, fs.clone(), proc.clone()),
        Err(RepoToolError::Config(_))
    ));

    let cfg = RepoToolsConfig::for_repo_root("/repo");
    let group1 = register_repo_tools_with(cfg.clone(), fs.clone(), proc.clone()).unwrap();
    let group2 = register_repo_tools_with(cfg, fs.clone(), proc.clone()).unwrap();

    let reg = Registry::new().register(group1).unwrap();
    assert!(reg.register(group2).is_err());

    let group3 =
        register_repo_tools_with(RepoToolsConfig::for_repo_root("/repo"), fs, proc).unwrap();
    let frozen = Registry::new().register(group3).unwrap().freeze().unwrap();
    let ((), factories) = frozen.into_factories();

    let transient = factories.service.clone().into_transient();
    let svc_t = transient.acquire().unwrap();
    assert_eq!(svc_t.repo_root(), Path::new("/repo"));

    let singleton = factories.service.into_singleton().unwrap();
    let svc = singleton.acquire().unwrap();
    assert_eq!(svc.rust_root(), Path::new("/repo/src/rust"));
}

#[test]
fn import_checker_enforces_r1_through_r8_over_memfs() {
    let fs = MemFs::with_files(&[
        (
            "/ws/crate-a/Cargo.toml",
            "[package]\nname = \"crate-a\"\nversion = \"0.1.0\"\n",
        ),
        (
            "/ws/crate-a/src/lib.rs",
            "mod secret;\npub mod api;\npub use secret::Hidden;\nmod missing_file;\nstruct BadInLib;\n",
        ),
        (
            "/ws/crate-a/src/secret.rs",
            "struct Hidden;\npub struct UnreachablePub;\n",
        ),
        (
            "/ws/crate-a/src/api.rs",
            "use crate::secret::Hidden;\nuse crate::nope::Missing;\nstruct Dup;\nstruct Dup;\n",
        ),
        ("/ws/crate-a/src/orphan.rs", "fn unused() {}\n"),
    ]);

    let findings = check_workspace_imports(&fs, Path::new("/ws")).unwrap();
    let rules: BTreeSet<&str> = findings.iter().map(|f| f.rule.as_str()).collect();
    for expected in ["R1", "R2", "R3", "R4", "R5", "R6", "R7", "R8"] {
        assert!(
            rules.contains(expected),
            "expected rule {expected} in findings: {findings:?}"
        );
    }
}

#[test]
fn core_layers_allows_valid_dag_and_rejects_forbidden_edge_and_root_glob() {
    let fs = MemFs::with_files(&[
        (
            "/ws/kernel/forge-core/Cargo.toml",
            "[package]\nname = \"forge-core\"\nversion = \"0.1.0\"\n",
        ),
        (
            "/ws/kernel/forge-core/src/lib.rs",
            "pub mod access;\npub mod bootstrap;\npub mod bridge;\npub mod command;\npub mod ingress;\npub mod io_client;\npub mod provider;\npub mod task;\n",
        ),
        ("/ws/kernel/forge-core/src/access.rs", "use crate::ingress::Req;\n"),
        ("/ws/kernel/forge-core/src/bootstrap.rs", "pub struct Reg;\n"),
        ("/ws/kernel/forge-core/src/bridge.rs", "use crate::task::Work;\n"),
        ("/ws/kernel/forge-core/src/command.rs", "pub struct Cmd;\n"),
        ("/ws/kernel/forge-core/src/ingress.rs", "pub struct Req;\n"),
        ("/ws/kernel/forge-core/src/io_client.rs", "pub trait Io {}\n"),
        (
            "/ws/kernel/forge-core/src/provider.rs",
            "use crate::task::Work;\nfn bad() { let _ = crate::bootstrap::Reg; }\n",
        ),
        ("/ws/kernel/forge-core/src/task.rs", "use crate::*;\npub struct Work;\n"),
    ]);
    let svc = build_service(
        RepoToolsConfig::for_rust_root("/ws"),
        fs,
        RecordingProc::default(),
    );
    let findings = svc.check_core_layers(None).unwrap();
    assert!(
        findings.iter().any(|f| f
            .message
            .contains("forbidden core layer edge: provider -> task")),
        "missing provider -> task violation: {findings:?}"
    );
    assert!(
        findings.iter().any(|f| f
            .message
            .contains("forbidden core layer edge: provider -> bootstrap")),
        "missing qualified body path violation: {findings:?}"
    );
    assert!(
        findings
            .iter()
            .any(|f| f.message.contains("root glob hides layer dependencies")),
        "missing root glob violation: {findings:?}"
    );
}

#[test]
fn process_exec_and_style_check_run_through_injected_ports() {
    let fs = MemFs::with_files(&[
        (
            "/repo/src/rust/forge-demo/Cargo.toml",
            "[package]\nname=\"forge-demo\"\n",
        ),
        (
            "/repo/src/rust/forge-demo/src/bad.rs",
            "fn run() { std::process::Command::new(\"sh\"); }\n",
        ),
        (
            "/repo/src/rust/applications/forge-portal-web/ui/theme.yaml",
            "theme: dark\r\ntheme: light\r\n",
        ),
        ("/repo/src/rust/forge-demo/src/a.rs", "fn main() {}\n"),
    ]);
    let proc = RecordingProc::default();
    proc.set_response(
        "git",
        RepoProcResponse {
            exit_code: 0,
            stdout: b"src/rust/forge-demo/src/a.rs\0".to_vec(),
            stderr: Vec::new(),
        },
    );

    let svc = build_service(RepoToolsConfig::for_repo_root("/repo"), fs, proc.clone());

    let pe = svc.check_process_exec(None).unwrap();
    assert_eq!(pe.errors.len(), 1);
    assert!(pe.errors[0].contains("forge-demo/src/bad.rs"));

    let style = svc.run_portal_style_check().unwrap();
    assert_eq!(style.yaml_checked, 1);
    assert!(style.errors.iter().any(|e| e.contains("CRLF")));
    assert!(style
        .errors
        .iter()
        .any(|e| e.contains("duplicate YAML mapping key")));

    let msg = svc
        .run_fmt(&FmtOptions {
            check: true,
            package: String::new(),
            changed_only: true,
            base_ref: "HEAD".into(),
        })
        .unwrap();
    assert!(msg.contains("rustfmt --edition 2021 --check /repo/src/rust/forge-demo/src/a.rs"));
    assert!(proc.calls().iter().any(|(p, _)| p == "rustfmt"));

    assert!(load_yaml_strict("k: 1\nk: 2\n").is_err());

    let mut fake_pkgs: BTreeMap<String, Value> = BTreeMap::new();
    fake_pkgs.insert("forge-core".into(), json!({ "dependencies": [] }));
    assert!(validate_packages(&fake_pkgs, Path::new("/repo/src/rust")).is_err());
}

#[path = "ast_graph_cases/mod.rs"]
mod ast_graph_cases;

#[path = "peer_layout/mod.rs"]
mod peer_layout;
