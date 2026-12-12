//! Exercise the installed peer collector through its normal privilege-dropping child port.
use super::*;
use crate::verifier::{host::execution::BuildCommand, source::SealedSource, ActionRequest};
use forge_ci_common::release_inputs::{INDEX_BYTES, PEER_INDEX, PEER_WORKSPACES};
use forge_ci_common::{native_policy, workspace_coverage};
use std::time::{Duration, Instant};

pub(super) fn report(spec: &ChildSpec) -> Result<Vec<u8>, String> {
    let manifest = spec.argv.last().ok_or("missing manifest")?;
    let file = spec.cwd.join("src/rust/kernel/shared.rs");
    let consumer = manifest == "src/rust/applications/Cargo.toml";
    if spec.argv.iter().any(|a| a == "--lcov") {
        return Ok(format!(
            "SF:{}\nDA:1,1\nDA:2,{}\nLF:2\nLH:{}\nend_of_record\n",
            file.display(),
            u8::from(consumer),
            if consumer { 2 } else { 1 }
        )
        .into_bytes());
    }
    let lines = json!({"count":2,"covered":if consumer{2}else{1}});
    serde_json::to_vec(&json!({
        "type":"llvm.coverage.json.export", "cargo_llvm_cov":{"version":"0.9.2","manifest_path":spec.cwd.join(manifest)},
        "data":[{"totals":{"lines":lines},"files":[{"filename":file,"summary":{"lines":lines}}]}]
    })).map_err(|e| e.to_string())
}

#[test]
fn installed_peer_collector_binds_all_manifests_and_counts_shared_lines_once() {
    let mut sb = setup_sandbox();
    assert_eq!(
        native_policy::native_policy_sha256(),
        "1b86b83362628e915d919a5d6f49f6862a24f6ece2cb43332b6b3e4c2b9f831e"
    );
    sb.config.policy_sha256 = native_policy::peer_policy_sha256();
    assert!(
        sb.config.child_path().is_err(),
        "the legacy descriptor cannot select peer commands"
    );
    sb.config.policy_path.set_file_name("peer-policy.json");
    let installed = sb.env.resolve_opt_path(&sb.config.policy_path).unwrap();
    write_file_mode(
        &installed,
        &canonical(&native_policy::peer_policy_descriptor()),
        0o644,
    )
    .unwrap();
    sb.config.child_path().unwrap();
    let request: ActionRequest = serde_json::from_slice(
        &fs::read(sb.config.spool_root.join(&sb.action).join("request.json")).unwrap(),
    )
    .unwrap();
    let active = sb.root.join("peer-measurement");
    let source = active.join("source");
    create_dir_all_mode(&source.join("src/rust"), 0o755).unwrap();
    let mut paths = vec![PEER_INDEX.into(), "src/rust/kernel/shared.rs".into()];
    write_file_mode(&source.join(PEER_INDEX), INDEX_BYTES, 0o644).unwrap();
    for name in PEER_WORKSPACES {
        let dir = format!("src/rust/{name}");
        create_dir_all_mode(&source.join(&dir), 0o755).unwrap();
        for file in ["Cargo.toml", "Cargo.lock"] {
            let path = format!("{dir}/{file}");
            write_file_mode(
                &source.join(&path),
                format!("{name}/{file}").as_bytes(),
                0o644,
            )
            .unwrap();
            paths.push(path);
        }
    }
    write_file_mode(
        &source.join(&paths[1]),
        b"pub fn shared() {}\npub fn consumer_only() {}\n",
        0o644,
    )
    .unwrap();
    let layout = SealedSource {
        paths,
        source,
        target: active.join("target"),
        package_targets: active.join("package-targets"),
        environment: Default::default(),
    };
    let process = ScriptedHostProcess::default();
    let calls = process.calls.clone();
    let host = VerificationHost::with_env(sb.config.clone(), process, sb.env.clone());
    let accounts = &sb.env.accounts;
    let log = fs::File::create(active.join("log")).unwrap();
    let cancelled = active.join("cancelled");
    let proof = host
        .measure_workspace(
            &request,
            accounts.fs_submitter_gid,
            BuildCommand {
                argv: vec![],
                layout: &layout,
                uid: accounts.build_uid,
                gid: accounts.build_gid,
                fs_root_uid: accounts.fs_root_uid,
                fs_root_gid: accounts.fs_root_gid,
                fs_build_uid: accounts.fs_build_uid,
                active: &active,
                index: 2000,
                deadline: Instant::now() + Duration::from_secs(60),
                cancellation: Arc::new(AtomicBool::new(false)),
                cancelled: &cancelled,
                log: &log,
            },
        )
        .unwrap();
    assert_eq!((proof.covered_lines, proof.measured_lines), (2, 2));
    let raw = fs::read(sb.config.results_root.join(format!(
        "{}.{}.coverage.json",
        request.action_id, proof.report_sha256
    )))
    .unwrap();
    assert_eq!(digest(&raw), proof.report_sha256);
    let evidence: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(evidence["candidate_tree"], request.candidate_tree);
    assert_eq!(evidence["candidate_commit"], request.candidate_commit);
    assert_eq!(
        evidence["files"]["src/rust/kernel/shared.rs"]["covered"],
        json!([1, 2])
    );
    assert_eq!(evidence["workspaces"].as_object().unwrap().len(), 10);
    for name in PEER_WORKSPACES {
        assert_eq!(
            evidence["workspaces"][name]["lock_sha256"],
            digest(format!("{name}/Cargo.lock").as_bytes())
        );
        assert_eq!(
            evidence["reports"][name]["manifest_path"],
            format!("src/rust/{name}/Cargo.toml")
        );
        assert_eq!(
            evidence["reports"][name]["object_inventory_sha256"]
                .as_str()
                .unwrap()
                .len(),
            64
        );
    }
    assert_eq!(
        calls
            .lock()
            .unwrap()
            .iter()
            .filter(|args| args.len() == 2 && args[1].ends_with(".json"))
            .count(),
        40
    );
    let mut receipt = json!({"workspace_line_coverage":proof, "action_id":request.action_id,"candidate_tree":request.candidate_tree,
        "candidate_commit":request.candidate_commit,"branch_scope":request.branch_scope,"policy_sha256": sb.config.policy_sha256});
    assert!(workspace_coverage::qualifying_receipt(&receipt));
    receipt.as_object_mut().unwrap().remove("policy_sha256");
    assert!(!workspace_coverage::qualifying_receipt(&receipt));
}

// Captured with cargo-llvm-cov 0.9.2, rustc 1.97.1 and LLVM 22.1.6.
// The kernel test calls its first function. The consumer calls both. Each
// function occupies one source line. Only the absolute fixture prefix is normalized.
#[test]
fn real_peer_exports_keep_cross_workspace_hits_and_reject_incomplete_or_foreign_reports() {
    use crate::verifier::host::peer_coverage::LineUnion;
    use forge_ci_common::release_inputs::WorkspaceFiles;
    use std::collections::BTreeMap;
    let sb = setup_sandbox();
    let request: ActionRequest = serde_json::from_slice(
        &fs::read(sb.config.spool_root.join(&sb.action).join("request.json")).unwrap(),
    )
    .unwrap();
    let layout = SealedSource {
        paths: ["kernel", "client"]
            .map(|name| format!("src/rust/{name}/src/lib.rs"))
            .to_vec(),
        source: "/sealed".into(),
        target: "/unused".into(),
        package_targets: "/unused".into(),
        environment: Default::default(),
    };
    let manifests: BTreeMap<_, _> = ["kernel", "client"]
        .into_iter()
        .map(|name| {
            (
                name.to_string(),
                WorkspaceFiles {
                    manifest_sha256: "a".repeat(64),
                    lock_sha256: "b".repeat(64),
                },
            )
        })
        .collect();
    let real: Value = serde_json::from_slice(include_bytes!(
        "../../tests/fixtures/retained-peer-reports.json"
    ))
    .unwrap();
    let add = |union: &mut LineUnion<'_>, name: &str, data: &Value| {
        union.add(
            name,
            "f".repeat(64),
            "e".repeat(64),
            &serde_json::to_vec(&data["summary"]).unwrap(),
            data["lcov"].as_str().unwrap().as_bytes(),
        )
    };
    let mut union = LineUnion::new(&layout, &manifests);
    add(&mut union, "kernel", &real["kernel"]).unwrap();
    assert!(add(&mut union, "kernel", &real["kernel"]).is_err());
    assert!(add(&mut union, "client", &real["kernel"]).is_err());
    assert_eq!(
        union.finish(&request).unwrap_err(),
        "missing_peer_coverage_report"
    );
    let mut union = LineUnion::new(&layout, &manifests);
    add(&mut union, "client", &real["client"]).unwrap();
    add(&mut union, "kernel", &real["kernel"]).unwrap();
    let mut lcov = Vec::new();
    union.write_lcov(&mut lcov).unwrap();
    assert_eq!(
        String::from_utf8(lcov).unwrap(),
        concat!(
            "SF:src/rust/client/src/lib.rs\nDA:1,1\nLF:1\nLH:1\nend_of_record\n",
            "SF:src/rust/kernel/src/lib.rs\nDA:1,1\nDA:2,1\nLF:2\nLH:2\nend_of_record\n",
        )
    );
    let (hit, total, raw) = union.finish(&request).unwrap();
    assert_eq!((hit, total), (3, 3));
    let evidence: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(
        evidence["files"]["src/rust/kernel/src/lib.rs"]["executable"],
        json!([1, 2])
    );
    assert_eq!(
        evidence["files"]["src/rust/kernel/src/lib.rs"]["covered"],
        json!([1, 2])
    );
    let original = &real["kernel"];
    for (old, new) in [
        ("src/rust/kernel/src/lib.rs", "src/rust/untracked.rs"),
        ("DA:2,0", "DA:1,0"),
        ("end_of_record", ""),
        ("LF:2", "LF:3"),
    ] {
        let mut corrupt = original.clone();
        corrupt["lcov"] = json!(original["lcov"].as_str().unwrap().replace(old, new));
        assert!(
            add(&mut LineUnion::new(&layout, &manifests), "kernel", &corrupt).is_err(),
            "{old}"
        );
    }
    let mut aliased = original.clone();
    let files = aliased["summary"]["data"][0]["files"]
        .as_array_mut()
        .unwrap();
    let mut duplicate = files[0].clone();
    duplicate["filename"] = json!("/sealed/src/rust/kernel/src/alternate/../lib.rs");
    files.push(duplicate);
    assert_eq!(
        add(&mut LineUnion::new(&layout, &manifests), "kernel", &aliased).unwrap_err(),
        "ambiguous_coverage_source"
    );
}
