use super::super::MemFs;
use forge_core::io_client::IoClient;
use forge_repo_tools::ast_graph::sha256_hex;
use forge_repo_tools::{
    analyze_rust_ast_layer, build_ast_graph, load_yaml_strict, run_affected, write_ast_graph,
    AffectedOptions, RepoFsRequest, RepoFsResponse, RepoProcRequest, RepoProcResponse,
    RepoToolError,
};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::Path;
use std::sync::Mutex;

const ROOT: &str = "/forge-repo-tools-graph-fixture";
const RUST_ROOT: &str = "/forge-repo-tools-graph-fixture/src/rust";
const MANIFEST: &str = "/forge-repo-tools-graph-fixture/src/rust/Cargo.toml";

struct GraphProcesses(Mutex<VecDeque<(RepoProcRequest, RepoProcResponse)>>);

impl GraphProcesses {
    fn new<const N: usize>(steps: [(RepoProcRequest, RepoProcResponse); N]) -> Self {
        Self(Mutex::new(steps.into_iter().collect()))
    }

    fn assert_complete(&self) {
        assert!(self.0.lock().unwrap().is_empty(), "unused process steps");
    }
}

impl IoClient for GraphProcesses {
    type Request = RepoProcRequest;
    type Response = RepoProcResponse;
    type Error = RepoToolError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let (expected, response) = self
            .0
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected graph command: {request:?}"));
        assert_eq!(request, expected);
        Ok(response)
    }
}

fn cargo(args: &[&str]) -> RepoProcRequest {
    RepoProcRequest::captured("cargo", args.iter().map(|arg| (*arg).into()).collect())
}

fn metadata_request() -> RepoProcRequest {
    cargo(&[
        "metadata",
        "--manifest-path",
        MANIFEST,
        "--offline",
        "--locked",
        "--no-deps",
        "--format-version",
        "1",
    ])
}

fn index_request() -> RepoProcRequest {
    cargo(&[
        "run",
        "--quiet",
        "--manifest-path",
        MANIFEST,
        "--offline",
        "--locked",
        "--package",
        "forge-ide",
        "--no-default-features",
        "--features",
        "cli",
        "--bin",
        "forge-ide",
        "--",
        "ast-graph",
        "--format",
        "json",
        RUST_ROOT,
    ])
}

fn command_output(exit_code: i32, stdout: Vec<u8>, stderr: &str) -> RepoProcResponse {
    RepoProcResponse {
        exit_code,
        stdout,
        stderr: stderr.as_bytes().to_vec(),
    }
}

fn json_output(exit_code: i32, value: &Value) -> RepoProcResponse {
    command_output(exit_code, serde_json::to_vec(value).unwrap(), "")
}

fn package(name: &str, dir: &str, dependencies: Value) -> Value {
    json!({
        "name": name,
        "manifest_path": format!("{RUST_ROOT}/{dir}/Cargo.toml"),
        "targets": [{"kind": ["lib"], "src_path": format!("{RUST_ROOT}/{dir}/src/lib.rs")}],
        "dependencies": dependencies,
    })
}

fn metadata(packages: Vec<Value>) -> Value {
    json!({"packages": packages})
}

fn indexed_file(path: &str) -> Value {
    json!({
        "path": path,
        "sha256": sha256_hex(path.as_bytes()),
        "status": {"status": "parsed"}
    })
}

fn module<'a>(graph: &'a Value, id: &str) -> &'a Value {
    graph["modules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|module| module["id"] == id)
        .unwrap_or_else(|| panic!("missing graph module {id}"))
}

fn file_bytes(fs: &MemFs, path: &Path) -> Vec<u8> {
    let RepoFsResponse::Bytes(bytes) = fs.execute(RepoFsRequest::ReadBytes(path.into())).unwrap()
    else {
        panic!("missing graph output bytes");
    };
    bytes
}

#[test]
fn graph_assigns_nested_sources_to_the_nearest_package_and_retains_index_evidence() {
    let fs = MemFs::with_files(&[
        (
            "/forge-repo-tools-graph-fixture/src/rust/forge-app/Cargo.toml",
            "[package]\nname = 'forge-app'",
        ),
        (
            "/forge-repo-tools-graph-fixture/src/rust/forge-app/build.rs",
            "fn main() {}",
        ),
    ]);
    let processes = GraphProcesses::new([]);
    let mut app = package("forge-app", "forge-app", json!([]));
    app["targets"] = json!([
        {"kind": ["bin"], "src_path": format!("{RUST_ROOT}/forge-app/src/bin/admin.rs")},
        {"kind": ["lib", "rlib"], "src_path": format!("{RUST_ROOT}/forge-app/src/lib.rs")},
        {"kind": ["test"], "src_path": "/external/other.rs"},
    ]);
    let metadata = metadata(vec![
        app,
        package("forge-leaf", "forge-app/subcrate", json!([])),
    ]);
    let imports = json!([
        {"path": "forge_leaf::widgets::Widget", "alias": "PublicWidget", "reexport": true, "extern_crate": false, "visibility": "pub"},
        {"path": "forge_leaf::legacy::*", "reexport": false, "extern_crate": false, "visibility": "private"},
    ]);
    let declarations = json!([{
        "name": "start", "kind": "function", "visibility": "pub",
        "references": ["PublicWidget", "refresh"], "children": [],
    }]);
    let mut library = indexed_file("forge-app/src/lib.rs");
    library["imports"] = imports.clone();
    library["declarations"] = declarations.clone();
    library["file_references"] = json!(["PublicWidget", "refresh"]);
    library["modules"] = json!([{"name": "nested", "inline": false}]);
    library["includes"] = json!(["generated.rs"]);
    let index = json!({"complete": true, "files": [
        indexed_file("outside/src/lib.rs"),
        indexed_file("forge-app/subcrate/src/lib.rs"),
        indexed_file("forge-app/src/nested/mod.rs"),
        library,
        indexed_file("forge-app/src/bin/admin.rs"),
    ]});

    let graph = build_ast_graph(
        &fs,
        &processes,
        Path::new(ROOT),
        Some(metadata),
        Some(index),
    )
    .unwrap();

    processes.assert_complete();
    assert_eq!(graph["complete"], true);
    assert_eq!(graph["format_version"], 1);
    assert_eq!(graph["workspace_root"], ".");
    assert_eq!(graph["incomplete_reasons"], json!([]));
    let app = module(&graph, "crate:forge-app");
    assert_eq!(app["targets"], json!(["bin", "lib", "rlib", "test"]));
    assert_eq!(
        app["target_src_paths"],
        json!([
            "src/rust/forge-app/build.rs",
            "src/rust/forge-app/src/bin/admin.rs",
            "src/rust/forge-app/src/lib.rs",
        ])
    );
    let app_files = app["files"].as_array().unwrap();
    assert_eq!(
        app_files
            .iter()
            .map(|file| file["module_path"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["forge_app::bin::admin", "forge_app", "forge_app::nested"]
    );
    assert_eq!(app_files[1]["imports"], imports);
    assert_eq!(app_files[1]["declarations"], declarations);
    assert_eq!(
        app_files[1]["modules"],
        json!([{"name": "nested", "inline": false}])
    );
    assert_eq!(app_files[1]["includes"], json!(["generated.rs"]));
    assert_eq!(
        app_files[1]["file_references"],
        json!(["PublicWidget", "refresh"])
    );
    let leaf_files = module(&graph, "crate:forge-leaf")["files"]
        .as_array()
        .unwrap();
    assert_eq!(leaf_files.len(), 1);
    assert_eq!(leaf_files[0]["module_path"], "forge_leaf");
    assert_eq!(
        leaf_files[0]["path"],
        "src/rust/forge-app/subcrate/src/lib.rs"
    );
}

#[test]
fn graph_preserves_dependency_kinds_target_conditions_and_workspace_cycles() {
    let fs = MemFs::default();
    let processes = GraphProcesses::new([]);
    let metadata = metadata(vec![
        package(
            "forge-b",
            "forge-b",
            json!([{"name": "forge-a", "kind": "dev"}]),
        ),
        package(
            "forge-a",
            "forge-a",
            json!([
                {"name": "forge-b", "rename": "renamed-b", "kind": null, "features":["browse"], "uses_default_features":false},
                {"name": "forge-b", "kind": "build"},
                {"name": "forge-b", "kind": "dev", "target": "cfg(unix)", "optional": false},
                {"name": "forge-b", "kind": "dev", "target": "cfg(windows)", "optional": false},
                {"name": "forge-b", "kind": "dev", "target": "cfg(unix)", "optional": true},
                {"name": "forge-b", "kind": "dev", "target": "cfg(unix)", "optional": false},
                {"name": "forge-a"},
                {"name": "registry-only"},
                {"kind": "normal"},
            ]),
        ),
    ]);

    let graph = build_ast_graph(
        &fs,
        &processes,
        Path::new(ROOT),
        Some(metadata),
        Some(json!({"complete": true})),
    )
    .unwrap();

    assert_eq!(
        graph["edges"],
        json!([
            {"from": "crate:forge-a", "to": "crate:forge-b", "kind": "build", "optional": false, "uses_default_features":true, "features":[], "rename":null, "target_cfg": null},
            {"from": "crate:forge-a", "to": "crate:forge-b", "kind": "dev", "optional": false, "uses_default_features":true, "features":[], "rename":null, "target_cfg": "cfg(unix)"},
            {"from": "crate:forge-a", "to": "crate:forge-b", "kind": "dev", "optional": false, "uses_default_features":true, "features":[], "rename":null, "target_cfg": "cfg(windows)"},
            {"from": "crate:forge-a", "to": "crate:forge-b", "kind": "dev", "optional": true, "uses_default_features":true, "features":[], "rename":null, "target_cfg": "cfg(unix)"},
            {"from": "crate:forge-a", "to": "crate:forge-b", "kind": "normal", "optional": false, "uses_default_features":false, "features":["browse"], "rename":"renamed-b", "target_cfg": null},
            {"from": "crate:forge-b", "to": "crate:forge-a", "kind": "dev", "optional": false, "uses_default_features":true, "features":[], "rename":null, "target_cfg": null},
        ])
    );
    let a = module(&graph, "crate:forge-a");
    let b = module(&graph, "crate:forge-b");
    assert_eq!(graph["modules"][0]["id"], "crate:forge-a");
    assert_eq!(
        a["direct_dependencies"],
        json!([{"id": "crate:forge-b", "edge_kinds": ["build", "dev", "normal"]}])
    );
    assert_eq!(
        a["direct_dependents"],
        json!([{"id": "crate:forge-b", "edge_kinds": ["dev"]}])
    );
    assert_eq!(
        b["direct_dependents"],
        json!([{"id": "crate:forge-a", "edge_kinds": ["build", "dev", "normal"]}])
    );
    assert_eq!(
        b["direct_dependencies"],
        json!([{"id": "crate:forge-a", "edge_kinds": ["dev"]}])
    );
}

#[test]
fn graph_records_portal_assets_and_legacy_imports_as_build_inputs() {
    let fs = MemFs::with_files(&[
        ("/forge-repo-tools-graph-fixture/Makefile", "check:\n"),
        (MANIFEST, "[workspace]\n"),
        ("/forge-repo-tools-graph-fixture/docs/design/implementation-status.md", "Implementation status"),
        ("/forge-repo-tools-graph-fixture/src/rust/applications/forge-portal-web/ui/theme.yaml", "theme: dark"),
        ("/forge-repo-tools-graph-fixture/src/resources/deploy/mission-control/service/helpers.py", "import helpers\nVALUE = 1\n"),
        ("/forge-repo-tools-graph-fixture/src/resources/deploy/mission-control/service/tests/test_tasks.py", "import helpers as task_helpers\nfrom ..helpers import VALUE\nimport external\n"),
        ("/forge-repo-tools-graph-fixture/src/resources/deploy/mission-control/service/tests/__pycache__/ignored.py", "import helpers\n"),
        ("/forge-repo-tools-graph-fixture/src/python/game-assets/runtime.py", "VALUE = 1\n"),
        ("/forge-repo-tools-graph-fixture/src/rust/scripts/tool.py", "VALUE = 1\n"),
    ]);
    let processes = GraphProcesses::new([]);
    let metadata = metadata(vec![
        package(
            "forge-asset-pipeline",
            "game/forge-asset-pipeline",
            json!([]),
        ),
        package(
            "forge-portal-web",
            "applications/forge-portal-web",
            json!([]),
        ),
        package(
            "forge-game-scout",
            "applications/forge-game-scout",
            json!([]),
        ),
    ]);

    let graph = build_ast_graph(
        &fs,
        &processes,
        Path::new(ROOT),
        Some(metadata),
        Some(json!({"complete": true})),
    )
    .unwrap();

    assert_eq!(
        graph["global_files"],
        json!({
            "Makefile": sha256_hex(b"check:\n"),
            "src/rust/Cargo.toml": sha256_hex(b"[workspace]\n"),
        })
    );
    let assets = module(&graph, "portal:ui-assets");
    assert_eq!(
        assets["files"],
        json!([{
            "path": "src/rust/applications/forge-portal-web/ui/theme.yaml", "sha256": sha256_hex(b"theme: dark"), "status": "asset",
        }])
    );
    assert_eq!(
        assets["direct_dependencies"],
        json!([
            {"id": "crate:forge-game-scout", "edge_kinds": ["asset"]},
            {"id": "crate:forge-portal-web", "edge_kinds": ["asset"]},
        ])
    );
    let docs = module(&graph, "portal:design-docs");
    assert_eq!(docs["targets"], json!(["build-input"]));
    assert_eq!(
        docs["direct_dependents"],
        json!([{"id": "crate:forge-portal-web", "edge_kinds": ["asset"]}])
    );
    assert_eq!(
        module(&graph, "crate:forge-portal-web")["portal_member"],
        true
    );
    assert_eq!(
        module(&graph, "crate:forge-asset-pipeline")["portal_member"],
        false
    );

    let test_module = module(
        &graph,
        "py:src/resources/deploy/mission-control/service/tests/test_tasks",
    );
    assert_eq!(test_module["targets"], json!(["test"]));
    assert_eq!(test_module["portal_member"], true);
    assert_eq!(test_module["files"][0]["lines"], 3);
    assert_eq!(
        test_module["direct_dependencies"],
        json!([
            {"id": "py:src/resources/deploy/mission-control/service/helpers", "edge_kinds": ["import"]},
        ])
    );
    let helper = module(
        &graph,
        "py:src/resources/deploy/mission-control/service/helpers",
    );
    assert_eq!(helper["direct_dependencies"], json!([]));
    assert_eq!(
        helper["direct_dependents"],
        json!([
            {"id": "py:src/resources/deploy/mission-control/service/tests/test_tasks", "edge_kinds": ["import"]},
        ])
    );
    assert_eq!(
        module(&graph, "py:src/python/game-assets/runtime")["portal_member"],
        true
    );
    assert_eq!(
        module(&graph, "py:src/rust/scripts/tool")["portal_member"],
        false
    );
    assert_eq!(graph["modules"].as_array().unwrap().len(), 9);

    let updated = MemFs::with_files(&[(
        "/forge-repo-tools-graph-fixture/src/rust/applications/forge-portal-web/ui/theme.yaml",
        "theme: light",
    )]);
    let changed = build_ast_graph(
        &updated,
        &processes,
        Path::new(ROOT),
        Some(json!({"packages": []})),
        Some(json!({"complete": true})),
    )
    .unwrap();
    assert_ne!(
        assets["content_sha256"],
        module(&changed, "portal:ui-assets")["content_sha256"]
    );
}

#[test]
fn graph_writes_a_partial_index_with_exact_sorted_reasons() {
    let fs = MemFs::default();
    let metadata = metadata(vec![package("forge-demo", "forge-demo", json!([]))]);
    let mut broken = indexed_file("forge-demo/src/lib.rs");
    broken["status"] = json!({"status": "syntax_unavailable"});
    broken["imports_truncated"] = json!(true);
    broken["references_truncated"] = json!(true);
    broken["has_item_macros"] = json!(true);
    broken["has_dynamic_include"] = json!(true);
    let index = json!({
        "complete": false,
        "unsupported_paths": [{"components": [], "reason": "non-UTF-8 path"}],
        "files": [broken, indexed_file("/forge-demo/src/lib.rs"), {}, {"path": ""}],
    });
    let processes = GraphProcesses::new([
        (metadata_request(), json_output(0, &metadata)),
        (index_request(), json_output(3, &index)),
    ]);
    let destination = Path::new("/fixture-output/ast-graph.yaml");

    let (written, hash) =
        write_ast_graph(&fs, &processes, Path::new(ROOT), Some(destination)).unwrap();

    processes.assert_complete();
    assert_eq!(written, destination);
    let bytes = file_bytes(&fs, destination);
    assert_eq!(hash, sha256_hex(&bytes));
    let graph = load_yaml_strict(std::str::from_utf8(&bytes).unwrap()).unwrap();
    assert_eq!(graph["complete"], false);
    assert_eq!(graph["unsupported_paths"], index["unsupported_paths"]);
    assert_eq!(
        graph["incomplete_reasons"],
        json!([
            "duplicate_rust_path:src/rust/forge-demo/src/lib.rs",
            "rust_ast_report_incomplete",
            "rust_empty_file_path",
            "rust_imports_truncated:src/rust/forge-demo/src/lib.rs",
            "rust_references_truncated:src/rust/forge-demo/src/lib.rs",
            "rust_status_syntax_unavailable:src/rust/forge-demo/src/lib.rs",
            "rust_unsupported_non_utf8_paths",
        ])
    );
    let files = module(&graph, "crate:forge-demo")["files"]
        .as_array()
        .unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["status"], "syntax_unavailable");
    assert_eq!(files[0]["has_item_macros"], true);
    assert_eq!(files[0]["has_dynamic_include"], true);
    assert_eq!(files[0]["imports_truncated"], true);
    assert_eq!(files[0]["references_truncated"], true);
}

#[test]
fn graph_does_not_publish_when_metadata_or_index_commands_fail() {
    let scenarios = [
        (
            GraphProcesses::new([(
                metadata_request(),
                command_output(7, Vec::new(), "lock out of date"),
            )]),
            "cargo metadata failed (exit 7): lock out of date",
        ),
        (
            GraphProcesses::new([(
                metadata_request(),
                command_output(0, b"broken".to_vec(), ""),
            )]),
            "cargo metadata JSON:",
        ),
        (
            GraphProcesses::new([
                (metadata_request(), json_output(0, &metadata(vec![]))),
                (
                    index_request(),
                    command_output(42, Vec::new(), "indexer unavailable"),
                ),
            ]),
            "forge-ide ast-graph failed (exit 42): indexer unavailable",
        ),
        (
            GraphProcesses::new([
                (metadata_request(), json_output(0, &metadata(vec![]))),
                (index_request(), command_output(0, b"broken".to_vec(), "")),
            ]),
            "forge-ide ast-graph invalid JSON:",
        ),
        (
            GraphProcesses::new([
                (metadata_request(), json_output(0, &metadata(vec![]))),
                (index_request(), json_output(0, &json!([]))),
            ]),
            "forge-ide ast-graph emitted non-mapping JSON",
        ),
    ];
    let destination = Path::new("/fixture-output/ast-graph.yaml");

    for (processes, expected) in scenarios {
        let fs = MemFs::default();
        let error =
            write_ast_graph(&fs, &processes, Path::new(ROOT), Some(destination)).unwrap_err();
        assert!(error.to_string().contains(expected), "{error}");
        assert_eq!(
            fs.execute(RepoFsRequest::IsFile(destination.into()))
                .unwrap(),
            RepoFsResponse::Bool(false)
        );
        processes.assert_complete();
    }
}

fn main_options() -> AffectedOptions {
    AffectedOptions {
        scope: "main".into(),
        base_ref: "HEAD^1..HEAD".into(),
        dry_run: true,
        ast_out: Some("/fixture-output/compilation.yaml".into()),
        plan_out: Some("/fixture-output/affected.yaml".into()),
        ..AffectedOptions::default()
    }
}

#[test]
fn main_compilation_graph_traverses_local_edges_without_using_registry_homonyms_or_the_index() {
    let fs = MemFs::default();
    let metadata = metadata(vec![
        package(
            "forge-application",
            "forge-application",
            json!([{"name": "forge-middle", "source": null}]),
        ),
        package(
            "forge-middle",
            "forge-middle",
            json!([{"name": "forge-leaf", "source": null}]),
        ),
        package("forge-leaf", "forge-leaf", json!([])),
        package(
            "forge-other",
            "forge-other",
            json!([{"name": "forge-leaf", "source": "registry+https://example.invalid/index"}]),
        ),
    ]);
    let mut diff = RepoProcRequest::captured(
        "git",
        [
            "diff",
            "--name-status",
            "--no-renames",
            "-z",
            "HEAD^1..HEAD",
        ]
        .map(String::from)
        .to_vec(),
    );
    diff.cwd = Some(ROOT.into());
    let processes = GraphProcesses::new([
        (metadata_request(), json_output(0, &metadata)),
        (
            diff,
            command_output(0, b"M\0src/rust/forge-leaf/src/lib.rs\0".to_vec(), ""),
        ),
    ]);
    let options = main_options();

    let outcome = run_affected(&fs, &processes, Path::new(ROOT), &options).unwrap();

    processes.assert_complete();
    assert_eq!(outcome.exit_code, 0);
    assert_eq!(
        outcome.plan["selected_rust_crates"],
        json!(["forge-application", "forge-leaf", "forge-middle"])
    );
    let bytes = file_bytes(&fs, options.ast_out.as_deref().unwrap());
    let graph = load_yaml_strict(std::str::from_utf8(&bytes).unwrap()).unwrap();
    assert_eq!(graph["graph_kind"], "cargo-compilation");
    assert_eq!(graph["complete"], true);
    assert_eq!(module(&graph, "crate:forge-leaf")["files"], json!([]));
    assert_eq!(
        module(&graph, "crate:forge-other")["direct_dependencies"],
        json!([])
    );
}

#[test]
fn main_compilation_fails_closed_on_incomplete_metadata() {
    let fs = MemFs::default();
    let options = main_options();
    for metadata in [
        metadata(vec![]),
        metadata(vec![
            json!({"name": "forge-leaf", "manifest_path": MANIFEST}),
        ]),
    ] {
        let processes = GraphProcesses::new([(metadata_request(), json_output(0, &metadata))]);
        let error = run_affected(&fs, &processes, Path::new(ROOT), &options).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("incomplete Cargo workspace metadata"),
            "{error}"
        );
        processes.assert_complete();
    }
    for path in [options.ast_out, options.plan_out].into_iter().flatten() {
        assert_eq!(
            fs.execute(RepoFsRequest::IsFile(path)).unwrap(),
            RepoFsResponse::Bool(false)
        );
    }
}

fn public_symbol(name: &str, kind: &str) -> Value {
    json!({"name": name, "kind": kind, "visibility": "pub",
        "span": {"start": {"line": 12}}, "children": []})
}

#[test]
fn graph_analysis_treats_alias_reexports_method_names_and_ambiguous_short_names_as_evidence() {
    let processes = GraphProcesses::new([]);
    let fs = MemFs::default();
    let mut root = indexed_file("ui/forge-ui/src/lib.rs");
    root["modules"] = json!([{"name": "widgets"}, {"name": "alternates"}]);
    root["imports"] = json!([
        {"path": "crate::widgets::Widget", "alias": "PublicWidget", "reexport": true},
        {"path": "crate::widgets::*", "reexport": false},
    ]);
    root["file_references"] = json!(["refresh", "render_item"]);
    let mut widgets = indexed_file("ui/forge-ui/src/widgets.rs");
    widgets["declarations"] = json!([
        public_symbol("Widget", "struct"),
        public_symbol("refresh", "function"),
        public_symbol("render_item", "function"),
        public_symbol("unused_formatter", "function"),
    ]);
    widgets["file_references"] = json!(["unused_formatter"]);
    let mut alternates = indexed_file("ui/forge-ui/src/alternates/mod.rs");
    alternates["declarations"] = json!([
        public_symbol("render_item", "function"),
        public_symbol("PublicWidget", "type_alias"),
    ]);
    let graph = build_ast_graph(
        &fs,
        &processes,
        Path::new(ROOT),
        Some(metadata(vec![package(
            "forge-ui",
            "ui/forge-ui",
            json!([]),
        )])),
        Some(json!({"complete": true, "files": [widgets, root, alternates]})),
    )
    .unwrap();

    let report = analyze_rust_ast_layer(&graph, "portal");

    assert_eq!(report["crates_analyzed"], 1);
    assert_eq!(report["passed"], true);
    assert_eq!(report["advisory_orphan_candidates"], json!([]));
    assert_eq!(
        report["advisory_unused_pub_candidates"],
        json!([{
            "crate": "forge-ui", "file": "src/rust/ui/forge-ui/src/widgets.rs",
            "kind": "function", "name": "unused_formatter", "line": 12, "disposition": "advisory",
        }])
    );
}

#[test]
fn graph_analysis_follows_module_overrides_includes_and_cycles_and_flags_unreached_files() {
    let processes = GraphProcesses::new([]);
    let fs = MemFs::default();
    let mut root = indexed_file("ui/forge-ui/src/lib.rs");
    root["modules"] = json!([
        {"name": "platform", "path_override": "default_backend.rs", "attrs": {"cfg_path_overrides": ["unix_backend.rs"]}},
        {"name": "called", "inline_ancestors": [{"name": "client", "cfg_path_overrides": ["alternative"]}]},
        {"name": "inline_only", "inline": true},
    ]);
    root["includes"] = json!(["generated.rs"]);
    root["has_item_macros"] = json!(true);
    root["has_dynamic_include"] = json!(true);
    let mut generated = indexed_file("ui/forge-ui/src/generated.rs");
    generated["includes"] = json!(["lib.rs"]);
    generated["declarations"] = json!([{
        "kind": "module", "name": "generated", "children": [{
            "kind": "function", "name": "stub", "attrs": {"allow_dead_code": true}, "children": [],
        }],
    }]);
    let mut broken = indexed_file("ui/forge-ui/src/inline_only.rs");
    broken["status"] = json!("binary");
    let graph = build_ast_graph(
        &fs,
        &processes,
        Path::new(ROOT),
        Some(metadata(vec![package(
            "forge-ui",
            "ui/forge-ui",
            json!([]),
        )])),
        Some(json!({"complete": true, "files": [
            root, generated, broken,
            indexed_file("ui/forge-ui/src/client/called/mod.rs"),
            indexed_file("ui/forge-ui/src/alternative/called.rs"),
            indexed_file("ui/forge-ui/src/default_backend.rs"),
            indexed_file("ui/forge-ui/src/unix_backend.rs"),
        ]})),
    )
    .unwrap();

    let report = analyze_rust_ast_layer(&graph, "all");

    assert_eq!(report["complete"], false);
    assert_eq!(report["any_unparsed"], true);
    assert_eq!(report["passed"], false);
    assert_eq!(
        report["advisory_orphan_candidates"],
        json!([{
            "crate": "forge-ui", "file": "src/rust/ui/forge-ui/src/inline_only.rs",
            "disposition": "advisory", "proof_status": "unproven", "context_notes": [
                "static_ast_without_macro_expansion_or_cfg_eval", "graph_incomplete",
                "crate_has_unparsed_files", "crate_has_item_macros", "crate_has_dynamic_include",
            ],
        }])
    );
    assert_eq!(
        report["allow_dead_code_census"],
        json!([{
            "crate": "forge-ui", "file": "src/rust/ui/forge-ui/src/generated.rs",
            "disposition": "advisory", "kind": "function", "name": "stub", "line": 1,
        }])
    );
}

#[test]
fn shared_template_change_between_snapshots_selects_all_owners_and_test_only_consumer() {
    let fs = MemFs::default();
    let proc = GraphProcesses::new([]);
    let shared = "src/rust/contracts/work_api.yaml";
    let source = r#"forge_macros::render_template!("contracts/work_api.yaml","templates/schema","templates/run");"#;
    let write = |path: &str, value: &str| {
        fs.execute(RepoFsRequest::WriteBytes {
            path: Path::new(ROOT).join(path),
            bytes: value.as_bytes().to_vec(),
        })
        .unwrap()
    };
    write("src/rust/runtime/forge-work/src/lib.rs", source);
    write("src/rust/applications/forge-portal-web/src/lib.rs", source);
    write(
        "src/rust/kernel/forge-standalone/tests/fixture/Cargo.toml",
        "[workspace]",
    );
    write(
        "src/rust/kernel/forge-standalone/tests/fixture/src/lib.rs",
        source,
    );
    let meta = metadata(vec![
        package("forge-work", "runtime/forge-work", json!([])),
        package(
            "forge-portal-web",
            "applications/forge-portal-web",
            json!([]),
        ),
        package(
            "forge-scene",
            "authoring/forge-scene",
            json!([{"name":"forge-work","kind":"dev"}]),
        ),
        package("forge-standalone", "kernel/forge-standalone", json!([])),
    ]);
    let snapshot = || {
        build_ast_graph(
            &fs,
            &proc,
            Path::new(ROOT),
            Some(meta.clone()),
            Some(json!({"complete":true})),
        )
        .unwrap()
    };
    write(shared, "revision: 1");
    let baseline = snapshot();
    write(shared, "revision: 2");
    let current = snapshot();
    let changes = forge_repo_tools::detect_ast_baseline_changed_files(&baseline, &current).unwrap();
    assert_eq!(changes, [shared]);
    let plan = forge_repo_tools::select_one_hop_affected(
        &current,
        &changes,
        Some(&baseline),
        "test",
        "all",
        false,
        Path::new(ROOT),
    )
    .unwrap();
    assert_eq!(
        plan["changed_modules"],
        json!(["crate:forge-portal-web", "crate:forge-work"])
    );
    assert!(plan["direct_dependents"]
        .as_array()
        .unwrap()
        .contains(&json!("crate:forge-scene")));
    assert_eq!(plan["unmapped_files"], json!([]));
}
