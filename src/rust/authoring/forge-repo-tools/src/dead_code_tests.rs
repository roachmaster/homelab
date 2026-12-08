use super::*;
use crate::boot::memory::{MemoryRepoFs, MemoryRepoProcess};

#[test]
fn layer2_fails_closed_on_incomplete_empty_or_unparsed_graph() {
    let incomplete = json!({
        "format_version": 1,
        "complete": false,
        "modules": [{
            "id": "crate:a",
            "kind": "rust_crate",
            "path": "src/rust/a",
            "portal_member": false,
            "target_src_paths": ["src/rust/a/src/lib.rs"],
            "files": [{
                "path": "src/rust/a/src/lib.rs",
                "status": "parsed",
                "modules": [],
                "includes": [],
                "imports": [],
                "file_references": [],
                "declarations": []
            }]
        }]
    });
    assert_eq!(analyze_rust_ast_layer(&incomplete, "all")["passed"], false);

    let empty = json!({"format_version": 1, "complete": true, "modules": []});
    assert_eq!(analyze_rust_ast_layer(&empty, "all")["passed"], false);

    let unparsed = json!({
        "format_version": 1,
        "complete": true,
        "modules": [{
            "id": "crate:a",
            "kind": "rust_crate",
            "path": "src/rust/a",
            "portal_member": false,
            "target_src_paths": ["src/rust/a/src/lib.rs"],
            "files": [{
                "path": "src/rust/a/src/lib.rs",
                "status": "parse_error",
                "modules": [],
                "includes": [],
                "imports": [],
                "file_references": [],
                "declarations": []
            }]
        }]
    });
    assert_eq!(analyze_rust_ast_layer(&unparsed, "all")["passed"], false);
}

#[test]
fn changed_only_falls_back_to_full_compiler_profiles_on_global_invalidation() {
    let fs = MemoryRepoFs::new();
    let ast_yaml = dump_yaml(&json!({
        "format_version": 1,
        "workspace_root": ".",
        "complete": true,
        "incomplete_reasons": [],
        "global_files": {"Makefile": "111"},
        "modules": [{
            "id": "crate:forge-core",
            "kind": "rust_crate",
            "path": "src/rust/kernel/forge-core",
            "portal_member": false,
            "target_src_paths": ["src/rust/kernel/forge-core/src/lib.rs"],
            "files": [{
                "path": "src/rust/kernel/forge-core/src/lib.rs",
                "sha256": "aaa",
                "status": "parsed",
                "modules": [],
                "includes": [],
                "imports": [],
                "file_references": [],
                "declarations": []
            }]
        }],
        "edges": []
    }))
    .unwrap();
    let ast_path = PathBuf::from("/repo/out/ast-graph.yaml");
    let report_path = PathBuf::from("/repo/out/dead-code-report.yaml");
    fs.seed(&ast_path, ast_yaml.as_bytes());
    let proc = MemoryRepoProcess::ok(b"");
    proc.push_response(0, b"M\0Makefile\0", b"");
    let outcome = run_dead_code(
        &fs,
        &proc,
        Path::new("/repo"),
        &DeadCodeOptions {
            scope: "all".into(),
            changed_only: true,
            refresh_ast: false,
            base_ref: "origin/main...HEAD".into(),
            ast_out: Some(ast_path),
            report_out: Some(report_path),
        },
    )
    .unwrap();
    let profiles = outcome.report["layer1_rust_compiler"]["profiles"]
        .as_array()
        .unwrap();
    assert!(
        !profiles.is_empty(),
        "global invalidation must run full compiler profiles instead of 0 profiles: {}",
        outcome.report
    );
}
