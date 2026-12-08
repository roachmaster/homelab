use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::InstanceProvider;
use forge_repo_tools::{
    analyze_rust_ast_layer, dump_yaml, register_repo_tools_with, select_one_hop_affected,
    AffectedOptions, RepoFsRequest, RepoFsResponse, RepoProcRequest, RepoProcResponse,
    RepoToolError, RepoToolsConfig,
};
use forge_scene::bdd::{verify, Steps};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const FEATURE: &str = include_str!("../features/forge_repo_affected.feature");

#[derive(Clone, Default)]
struct MemFs {
    files: Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>>,
}

impl MemFs {
    fn put(&self, path: impl Into<PathBuf>, text: &str) {
        self.files
            .lock()
            .unwrap()
            .insert(path.into(), text.as_bytes().to_vec());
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
                .ok_or_else(|| RepoToolError::Io(format!("missing {}", p.display()))),
            RepoFsRequest::WriteBytes { path, bytes } => {
                map.insert(path, bytes);
                Ok(RepoFsResponse::Unit)
            }
            RepoFsRequest::IsFile(p) => Ok(RepoFsResponse::Bool(map.contains_key(&p))),
            RepoFsRequest::IsDir(p) => Ok(RepoFsResponse::Bool(
                map.keys().any(|k| k.starts_with(&p) && k != &p),
            )),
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
            RepoFsRequest::WalkFiles { root, .. } => Ok(RepoFsResponse::Paths(
                map.keys()
                    .filter(|k| k.starts_with(&root))
                    .cloned()
                    .collect(),
            )),
            other => Err(RepoToolError::Io(format!(
                "unsupported in test MemFs: {other:?}"
            ))),
        }
    }
}

#[derive(Clone, Default)]
struct OkProc;

impl IoClient for OkProc {
    type Request = RepoProcRequest;
    type Response = RepoProcResponse;
    type Error = RepoToolError;

    fn execute(&self, _request: Self::Request) -> Result<Self::Response, Self::Error> {
        Ok(RepoProcResponse {
            exit_code: 0,
            stdout: Vec::new(),
            stderr: Vec::new(),
        })
    }
}

#[derive(Default)]
struct World {
    fs: MemFs,
    graph: Value,
    plan: Value,
    exit_code: i32,
    defer_global: i32,
    defer_incomplete: i32,
    dead_code_layer2: Value,
}

fn chain_graph(complete: bool) -> Value {
    json!({
        "format_version": 1,
        "workspace_root": ".",
        "complete": complete,
        "incomplete_reasons": if complete { json!([]) } else { json!(["rust_ast_report_incomplete"]) },
        "global_files": {},
        "modules": [
            {
                "id": "crate:a",
                "kind": "rust_crate",
                "path": "src/rust/a",
                "portal_member": false,
                "files": [{"path": "src/rust/a/src/lib.rs", "sha256": "111"}]
            },
            {
                "id": "crate:b",
                "kind": "rust_crate",
                "path": "src/rust/b",
                "portal_member": false,
                "files": [{"path": "src/rust/b/src/lib.rs", "sha256": "222"}]
            },
            {
                "id": "crate:c",
                "kind": "rust_crate",
                "path": "src/rust/c",
                "portal_member": false,
                "files": [{"path": "src/rust/c/src/lib.rs", "sha256": "333"}]
            }
        ],
        "edges": [
            {"from": "crate:b", "to": "crate:a", "kind": "normal"},
            {"from": "crate:c", "to": "crate:b", "kind": "normal"}
        ]
    })
}

fn steps() -> Steps<World> {
    Steps::<World>::new()
        .given(
            "a caller can supply a three-crate chain graph where crate A is changed",
            |w, _| {
                w.graph = chain_graph(true);
                Ok(())
            },
        )
        .when("the caller runs one-hop affected selection for build mode", |w, _| {
            w.plan = select_one_hop_affected(
                &w.graph,
                &["src/rust/a/src/lib.rs".into()],
                None,
                "build",
                "all",
                false,
                Path::new("/repo"),
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
        .then(
            "the affected plan includes crate A and crate B while skipping crate C",
            |w, _| {
                if w.plan["changed_modules"] == json!(["crate:a"])
                    && w.plan["direct_dependents"] == json!(["crate:b"])
                    && w.plan["skipped_transitive"] == json!(["crate:c"])
                {
                    Ok(())
                } else {
                    Err(format!("unexpected plan: {}", w.plan))
                }
            },
        )
        .given(
            "a caller can supply an incomplete workspace graph with one changed file",
            |w, _| {
                let yaml = dump_yaml(&chain_graph(false)).map_err(|e| e.to_string())?;
                w.fs.put("/repo/out/ast-graph.yaml", &yaml);
                Ok(())
            },
        )
        .when(
            "the caller runs the affected planner over the incomplete graph",
            |w, _| {
                let group = register_repo_tools_with(
                    RepoToolsConfig::for_repo_root("/repo"),
                    w.fs.clone(),
                    OkProc,
                )
                .map_err(|e| e.to_string())?;
                let frozen = Registry::new()
                    .register(group)
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let ((), factories) = frozen.into_factories();
                let provider = factories.service.into_singleton().map_err(|e| e.to_string())?;
                let svc = provider.acquire().map_err(|e| e.to_string())?;
                let out = svc
                    .run_affected(&AffectedOptions {
                        mode: "build".into(),
                        refresh_ast: false,
                        dry_run: true,
                        ast_out: Some(PathBuf::from("/repo/out/ast-graph.yaml")),
                        plan_out: Some(PathBuf::from("/repo/out/plan.yaml")),
                        explicit_files: vec!["src/rust/a/src/lib.rs".into()],
                        ..AffectedOptions::default()
                    })
                    .map_err(|e| e.to_string())?;
                w.exit_code = out.exit_code;
                w.plan = out.plan;
                Ok(())
            },
        )
        .then(
            "the planner returns exit status 3 and marks portal UI as affected",
            |w, _| {
                if w.exit_code == 3 && w.plan["portal_ui_affected"] == json!(true) {
                    Ok(())
                } else {
                    Err(format!("exit={}, plan={}", w.exit_code, w.plan))
                }
            },
        )
        .given(
            "a caller can supply saved affected plans for both global invalidation and incomplete graphs",
            |w, _| {
                w.fs.put(
                    "/repo/out/global.yaml",
                    "incomplete_graph: false\ninvalidation_reasons: [global_invalidation]\nglobal_files: [Makefile]\nunmapped_files: []\n",
                );
                w.fs.put(
                    "/repo/out/incomplete.yaml",
                    "incomplete_graph: true\ngraph_incomplete_reasons: [rust_ast_report_incomplete]\n",
                );
                Ok(())
            },
        )
        .when(
            "the caller verifies both saved plans for pull request deferral",
            |w, _| {
                let group = register_repo_tools_with(
                    RepoToolsConfig::for_repo_root("/repo"),
                    w.fs.clone(),
                    OkProc,
                )
                .map_err(|e| e.to_string())?;
                let frozen = Registry::new()
                    .register(group)
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let ((), factories) = frozen.into_factories();
                let provider = factories.service.into_singleton().map_err(|e| e.to_string())?;
                let svc = provider.acquire().map_err(|e| e.to_string())?;
                w.defer_global = svc
                    .check_affected_plan_deferral(Path::new("/repo/out/global.yaml"), "build")
                    .map_err(|e| e.to_string())?
                    .0;
                w.defer_incomplete = svc
                    .check_affected_plan_deferral(Path::new("/repo/out/incomplete.yaml"), "build")
                    .map_err(|e| e.to_string())?
                    .0;
                Ok(())
            },
        )
        .then(
            "the deferral check requires full fallback for global invalidation and refuses the incomplete graph",
            |w, _| {
                if w.defer_global == 4 && w.defer_incomplete == 3 {
                    Ok(())
                } else {
                    Err(format!(
                        "expected (4, 3), got ({}, {})",
                        w.defer_global, w.defer_incomplete
                    ))
                }
            },
        )
        .given(
            "a caller can supply an incomplete workspace graph with an unparsed file",
            |w, _| {
                w.graph = json!({
                    "format_version": 1,
                    "complete": false,
                    "modules": [{
                        "id": "crate:forge-core",
                        "kind": "rust_crate",
                        "path": "src/rust/kernel/forge-core",
                        "portal_member": false,
                        "target_src_paths": ["src/rust/kernel/forge-core/src/lib.rs"],
                        "files": [{
                            "path": "src/rust/kernel/forge-core/src/lib.rs",
                            "status": "parse_error",
                            "modules": [],
                            "includes": [],
                            "imports": [],
                            "file_references": [],
                            "declarations": []
                        }]
                    }],
                    "edges": []
                });
                Ok(())
            },
        )
        .given(
            "a caller can supply a workspace graph with an unreferenced file and a suppressed item",
            |w, _| {
                w.graph = json!({
                    "format_version": 1,
                    "complete": true,
                    "modules": [{
                        "id": "crate:forge-portal-web",
                        "kind": "rust_crate",
                        "path": "src/rust/applications/forge-portal-web",
                        "portal_member": true,
                        "target_src_paths": ["src/rust/applications/forge-portal-web/src/lib.rs"],
                        "files": [
                            {
                                "path": "src/rust/applications/forge-portal-web/src/lib.rs",
                                "status": "parsed",
                                "modules": [],
                                "includes": [],
                                "imports": [],
                                "file_references": [],
                                "declarations": [{
                                    "kind": "function",
                                    "name": "suppressed_fn",
                                    "visibility": "private",
                                    "attrs": {"allow_dead_code": true},
                                    "span": {"start": {"line": 4}}
                                }]
                            },
                            {
                                "path": "src/rust/applications/forge-portal-web/src/orphan.rs",
                                "status": "parsed",
                                "modules": [],
                                "includes": [],
                                "imports": [],
                                "file_references": [],
                                "declarations": []
                            }
                        ]
                    }],
                    "edges": []
                });
                Ok(())
            },
        )
        .when("the caller analyzes the Rust AST dead-code layer", |w, _| {
            w.dead_code_layer2 = analyze_rust_ast_layer(&w.graph, "portal");
            Ok(())
        })
        .then(
            "the dead-code report lists both the advisory orphan file and the suppression entry",
            |w, _| {
                let orphans = w.dead_code_layer2["advisory_orphan_candidates"]
                    .as_array()
                    .map(Vec::len)
                    .unwrap_or(0);
                let census = w.dead_code_layer2["allow_dead_code_census"]
                    .as_array()
                    .map(Vec::len)
                    .unwrap_or(0);
                if orphans == 1 && census == 1 && w.dead_code_layer2["passed"] == json!(true) {
                    Ok(())
                } else {
                    Err(format!("unexpected layer2: {}", w.dead_code_layer2))
                }
            },
        )
        .then("the dead-code layer refuses to report a pass", |w, _| {
            if w.dead_code_layer2["passed"] == json!(false) {
                Ok(())
            } else {
                Err(format!("expected failed layer2: {}", w.dead_code_layer2))
            }
        })
}

#[test]
fn bdd_forge_repo_affected() {
    let report = verify(FEATURE, &steps()).expect("forge_repo_affected.feature must pass");
    assert_eq!(report.scenarios, 5);
}

#[test]
fn main_build_includes_transitive_dependents_and_declared_root_expands_workspace() {
    use forge_repo_tools::affected_build::select_main_affected;

    let mut graph = chain_graph(true);
    graph["modules"].as_array_mut().unwrap().extend([
        json!({
            "id": "crate:forge-core", "kind": "rust_crate", "path": "src/rust/kernel/forge-core",
            "portal_member": false, "files": [{"path": "src/rust/kernel/forge-core/src/lib.rs"}],
        }),
        json!({
            "id": "crate:unrelated", "kind": "rust_crate", "path": "src/rust/unrelated",
            "portal_member": false, "files": [{"path": "src/rust/unrelated/src/lib.rs"}],
        }),
    ]);
    let plan = |changed: &str| {
        select_main_affected(&graph, &[changed.to_owned()], None, Path::new("/repo")).unwrap()
    };
    let leaf = plan("src/rust/a/src/lib.rs");
    assert_eq!(leaf["selected_rust_crates"], json!(["a", "b", "c"]));
    assert_eq!(leaf["transitive_dependents"], json!(["crate:c"]));
    assert_eq!(
        leaf["commands"][0]["argv"].as_array().unwrap().last(),
        Some(&json!("--all-features"))
    );
    let root = plan("src/rust/kernel/forge-core/src/lib.rs");
    assert_eq!(root["root_crate_changes"], json!(["crate:forge-core"]));
    assert_eq!(
        root["selected_rust_crates"],
        json!(["a", "b", "c", "forge-core", "unrelated"])
    );
    let docs = plan("docs/architecture/ci-pipeline.md");
    assert_eq!(docs["unmapped_invalidation"], false);
    assert_eq!(docs["commands"], json!([]));
    let sql_path =
        "src/resources/deploy/mission-control/sql/migrations/0060_main_verification_retry.sql";
    let sql = plan(sql_path);
    assert_eq!(sql["unmapped_invalidation"], false);
    assert_eq!(sql["main_verification_inputs"], json!([sql_path]));
    assert_eq!(sql["commands"], json!([]));

    let helm_path = "src/resources/deploy/k8s/charts/forge-runtime-build/templates/job.yaml";
    let workflow_path = ".github/workflows/rust.yml";
    let verification = select_main_affected(
        &graph,
        &[
            "src/rust/a/src/lib.rs".into(),
            helm_path.into(),
            workflow_path.into(),
        ],
        None,
        Path::new("/repo"),
    )
    .unwrap();
    assert_eq!(verification["unmapped_invalidation"], false);
    assert_eq!(
        verification["main_verification_inputs"],
        json!([workflow_path, helm_path])
    );
    assert_eq!(
        verification["selected_rust_crates"],
        leaf["selected_rust_crates"]
    );
    assert_eq!(verification["commands"], leaf["commands"]);
    assert_eq!(plan("unknown.yml")["unmapped_invalidation"], true);
}
