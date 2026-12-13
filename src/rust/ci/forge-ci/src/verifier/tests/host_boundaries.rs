//! Independent public-consumer regressions. These run real local processes and
//! filesystem boundaries, but never invoke installed privileged helpers or jobs.
use forge_ci::verifier::{
    register, seal_portal_artifacts, ActionRequest, ArtifactIdentity, ArtifactSealRequest, Config,
    ExecutionRequest, Launcher, NativeProcess, ProcessAuthority,
};
use forge_core::{bootstrap::Registry, io_client::IoClient, provider::Factory};
use serde_json::json;
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let base = std::env::temp_dir()
            .canonicalize()
            .unwrap_or_else(|_| std::env::temp_dir());
        let p = base.join(format!("forge-verifier-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&p).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o700)).unwrap();
        Self(p)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        fn writable(p: &Path) {
            if let Ok(m) = p.symlink_metadata() {
                if m.is_dir() {
                    let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o700));
                    if let Ok(entries) = fs::read_dir(p) {
                        for e in entries.flatten() {
                            writable(&e.path())
                        }
                    }
                }
            }
        }
        writable(&self.0);
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn config() -> Config {
    serde_json::from_value(json!({"version":1,"result_version":4,"child_sha256":"b".repeat(64),"verification_profile":"forge-sdlc-jenkins-v4","verifier_sha256":"a".repeat(64),"policy_sha256":forge_ci_common::native_policy::native_policy_sha256(),"policy_path":"/opt/forge-ci/native-verifier-aaaaaaaaaaaaaaaa/policy.json","projects":["homelab"],"build_user":"forge_ci","submitter_user":"jenkins","spool_root":"/uncreated/ci-spool","results_root":"/uncreated/ci-results","work_root":"/uncreated/ci-work","toolchain":"/uncreated/toolchain","cargo_registry":"/uncreated/registry","node_modules":"/uncreated/node_modules","timeout_seconds":60,"require_main_ancestor":true,"cargo_cache":{"enabled":false}})).unwrap()
}
fn request() -> ActionRequest {
    serde_json::from_value(json!({"version":4,"action_id":"00000000-0000-0000-0000-000000000001","workflow_id":"00000000-0000-0000-0000-000000000002","project_alias":"homelab","candidate_commit":"a".repeat(40),"candidate_tree":"b".repeat(40),"expected_main":"c".repeat(40),"gate_manifest_sha256":"forge-sdlc-jenkins-v4:branch/feature-codex-abc","bundle_sha256":"d".repeat(64),"verification_profile":"forge-sdlc-jenkins-v4","correlation_id":"00000000-0000-0000-0000-000000000003","branch_scope":"branch/feature-codex-abc"})).unwrap()
}
#[test]
fn consumer_freeze_is_effect_free_and_duplicate_binding_rejects() {
    let c = config();
    assert!(c.validate().is_ok());
    let registry = Registry::new()
        .register(register(c.clone()).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), factory) = registry.into_factories();
    let _host = factory.create().unwrap();
    assert!(!Path::new("/uncreated").exists());
    assert!(Registry::new()
        .register(register(c.clone()).unwrap())
        .unwrap()
        .register(register(c).unwrap())
        .is_err());
}
#[test]
fn a_synchronized_named_branch_at_main_keeps_its_branch_gates_and_cache_scope() {
    let source = request();
    let mut spool = source.clone();
    spool.candidate_commit = spool.expected_main.clone();
    let branch = spool.branch_scope.clone();
    spool.validate(&spool.action_id, &config()).unwrap();
    let policy = &forge_ci_common::native_policy::native_phases_for_scope(&branch).unwrap();
    assert!(policy.iter().any(|p| p.phase_id == "backend-memory"));
    assert!(!policy.iter().any(|p| p.phase_id == "browser-journeys"));
    assert!(forge_ci_common::native_policy::requires_workspace_line_coverage(&branch).unwrap());

    spool.branch_scope = "main".into();
    assert_eq!(
        spool.validate(&spool.action_id, &config()).unwrap_err(),
        "native_gate_contract_mismatch"
    );
    spool.gate_manifest_sha256 =
        forge_ci_common::native_policy::native_gate_contract("main").unwrap();
    spool.candidate_commit = source.candidate_commit;
    assert_eq!(
        spool.validate(&spool.action_id, &config()).unwrap_err(),
        "invalid_main_scope"
    );
}
#[test]
fn admission_rejects_scope_identity_cache_and_unpinned_helpers() {
    let c = config();
    let r = request();
    r.validate(&r.action_id, &c).unwrap();
    assert_eq!(
        c.child_path().unwrap(),
        Path::new("/opt/forge-ci/native-verifier-aaaaaaaaaaaaaaaa/forge-ci-build-child")
    );
    let mut bad = r.clone();
    bad.gate_manifest_sha256 = "forge-sdlc-jenkins-v3:branch/feature-codex-abc".into();
    assert!(bad.validate(&r.action_id, &c).is_err());
    bad = r.clone();
    bad.candidate_commit = bad.expected_main.clone();
    bad.branch_scope = "detached".into();
    bad.gate_manifest_sha256 =
        forge_ci_common::native_policy::native_gate_contract("detached").unwrap();
    assert_eq!(
        bad.validate(&r.action_id, &c).unwrap_err(),
        "invalid_branch_scope"
    );
    let mut bad = c.clone();
    bad.cargo_cache = Some(json!({"enabled":true}));
    assert!(bad.validate().is_ok());
    bad.cargo_cache = Some(json!({"enabled":true,"arbitrary_command":"rejected"}));
    assert!(bad.validate().unwrap_err().contains("cache"));
    bad = c.clone();
    bad.policy_path = "/tmp/policy.json".into();
    assert!(bad.validate().is_err());
    bad = c;
    bad.child_sha256.clear();
    assert!(bad.validate().is_err());
    assert!(Launcher::from_basename(Path::new("attacker-alias")).is_err());
}
fn process(argv: &[&str]) -> ExecutionRequest {
    ExecutionRequest {
        argv: argv.iter().map(|s| s.to_string()).collect(),
        cwd: None,
        env: BTreeMap::from([("PATH".into(), "/usr/bin:/bin".into())]),
        deadline: Instant::now() + Duration::from_secs(2),
        max_output: 65536,
        cancellation: Arc::new(AtomicBool::new(false)),
        cancellation_file: None,
        log: None,
        authority: ProcessAuthority::TrustedObservation,
    }
}
#[test]
fn native_executor_drains_both_streams_clears_env_and_preserves_exit() {
    let mut p = process(&[
        "/bin/sh",
        "-c",
        "printf '%s' \"$HOME\"; printf stderr >&2; exit 7",
    ]);
    p.env.insert("HOME".into(), "fixed-test-home".into());
    let result = NativeProcess.execute(p).unwrap();
    assert_eq!(result.code, 7);
    assert_eq!(result.stdout, b"fixed-test-home");
    let p = process(&["/bin/sh", "-c", "test -z \"$HOME\" && printf cleared"]);
    assert_eq!(NativeProcess.execute(p).unwrap().stdout, b"cleared");
}
#[test]
fn native_executor_bounds_output_deadline_and_cancellation() {
    let signalled = NativeProcess
        .execute(process(&["/bin/sh", "-c", "kill -TERM $$"]))
        .unwrap();
    assert_eq!(signalled.code, -15);
    let mut p = process(&["/bin/sh", "-c", "while :; do printf 0123456789; done"]);
    p.max_output = 32;
    assert_eq!(
        NativeProcess.execute(p).unwrap_err(),
        "process_output_limit"
    );
    let mut p = process(&["/bin/sh", "-c", "trap '' TERM; sleep 30 & wait"]);
    p.deadline = Instant::now() + Duration::from_millis(100);
    let before = Instant::now();
    let r = NativeProcess.execute(p).unwrap();
    assert!(r.interrupted);
    assert_eq!(r.code, 124);
    assert!(before.elapsed() < Duration::from_secs(4));
    let p = process(&["/bin/false"]);
    p.cancellation.store(true, Ordering::SeqCst);
    assert_eq!(NativeProcess.execute(p).unwrap().code, 124);
    let mut p = process(&["/bin/true"]);
    p.authority = ProcessAuthority::PrivateBuildHelper {
        executable: PathBuf::from("/not/the/executable"),
    };
    assert!(NativeProcess.execute(p).is_err());
}
fn test_build_uid() -> u32 {
    let euid = nix::unistd::geteuid().as_raw();
    if euid == 0 {
        65534
    } else {
        euid
    }
}
fn fixture() -> (Temp, PathBuf, PathBuf, PathBuf, ArtifactIdentity) {
    let t = Temp::new();
    let target = t.0.join("target");
    let assets = target.join("ui-assets/build/assets");
    fs::create_dir_all(assets.join("game-assets/levels")).unwrap();
    fs::create_dir_all(target.join("release/deps")).unwrap();
    let results = t.0.join("results");
    fs::create_dir(&results).unwrap();
    for n in [
        "index.html",
        "main.js",
        "worker.js",
        "style.css",
        "app.wasm",
        "scout-playtest.wasm",
        "scout-playtest.wasm.sha256",
        "manifest.json",
        "game-assets/manifest.json",
        "game-assets/levels/room-one.json",
        "game-assets/levels/traversal-yard.json",
    ] {
        fs::write(assets.join(n), format!("actual fixture bytes for {n}")).unwrap();
    }
    fs::write(
        target.join("release/forge-ide-web-host"),
        b"actual host fixture",
    )
    .unwrap();
    let euid = nix::unistd::geteuid().as_raw();
    let build_uid = test_build_uid();
    fn modes(path: &Path, owner: Option<u32>) {
        let m = path.symlink_metadata().unwrap();
        if m.is_dir() {
            fs::set_permissions(path, fs::Permissions::from_mode(0o750)).unwrap();
            for e in fs::read_dir(path).unwrap() {
                modes(&e.unwrap().path(), owner)
            }
        } else {
            fs::set_permissions(path, fs::Permissions::from_mode(0o640)).unwrap()
        }
        if let Some(uid) = owner {
            nix::unistd::chown(path, Some(nix::unistd::Uid::from_raw(uid)), None).unwrap();
        }
    }
    modes(&target, (euid == 0).then_some(build_uid));
    modes(&results, None);
    let id = ArtifactIdentity {
        action_id: uuid::Uuid::new_v4().to_string(),
        source_commit: "a".repeat(40),
        source_tree: "b".repeat(40),
        request_sha256: "c".repeat(64),
    };
    (t, target, assets, results, id)
}
fn seal(
    id: &ArtifactIdentity,
    target: &Path,
    assets: &Path,
    results: &Path,
) -> Result<forge_ci::verifier::ArtifactExport, String> {
    seal_portal_artifacts(ArtifactSealRequest {
        identity: id,
        target,
        assets,
        commands: &[json!({"argv":["fixed-fixture-build"],"returncode":0})],
        build_uid: test_build_uid(),
        results,
        reader_group: nix::unistd::getegid().as_raw(),
        cancelled: &AtomicBool::new(false),
    })
}
#[test]
fn artifact_capture_is_real_bound_and_replay_checks_every_byte() {
    let (_t, target, assets, results, id) = fixture();
    let first = seal(&id, &target, &assets, &results).unwrap();
    assert_eq!(first.file_count, 12);
    let sealed = results.join(format!("{}.artifacts", id.action_id));
    assert_eq!(
        fs::read(sealed.join("assets/app.wasm")).unwrap(),
        fs::read(assets.join("app.wasm")).unwrap()
    );
    assert_eq!(seal(&id, &target, &assets, &results).unwrap(), first);
    fs::write(assets.join("main.js"), b"changed output").unwrap();
    assert_eq!(
        seal(&id, &target, &assets, &results).unwrap_err(),
        "artifact_replay_changed"
    );
}
#[test]
fn artifact_capture_rejects_escape_symlink_missing_and_unexplained_links() {
    let (_t, target, assets, results, id) = fixture();
    assert_eq!(
        seal_portal_artifacts(ArtifactSealRequest {
            identity: &id,
            target: &target,
            assets: &assets,
            commands: &[],
            build_uid: 0,
            results: &results,
            reader_group: nix::unistd::getegid().as_raw(),
            cancelled: &AtomicBool::new(false),
        })
        .unwrap_err(),
        "invalid_artifact_identity"
    );
    let external = results.join("assets");
    fs::create_dir(&external).unwrap();
    assert_eq!(
        seal(&id, &target, &external, &results).unwrap_err(),
        "artifact_assets_escaped"
    );
    fs::remove_file(assets.join("app.wasm")).unwrap();
    symlink("/etc/passwd", assets.join("app.wasm")).unwrap();
    assert_eq!(
        seal(&id, &target, &assets, &results).unwrap_err(),
        "artifact_nonregular"
    );
    fs::remove_file(assets.join("app.wasm")).unwrap();
    assert_eq!(
        seal(&id, &target, &assets, &results).unwrap_err(),
        "artifact_assets_incomplete"
    );
}
#[test]
fn seal_portal_artifacts_requires_scout_wasm_digest_and_cooked_assets() {
    let required_game_assets = [
        "scout-playtest.wasm",
        "scout-playtest.wasm.sha256",
        "game-assets/manifest.json",
        "game-assets/levels/room-one.json",
        "game-assets/levels/traversal-yard.json",
    ];
    let (_t, target, assets, results, id) = fixture();
    let export = seal(&id, &target, &assets, &results).unwrap();
    assert_eq!(export.file_count, 12);
    let sealed = results.join(format!("{}.artifacts", id.action_id));
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(sealed.join("manifest.json")).unwrap()).unwrap();
    let manifest_files = manifest["files"].as_array().unwrap();
    for rel in required_game_assets {
        assert_eq!(
            fs::read(sealed.join("assets").join(rel)).unwrap(),
            fs::read(assets.join(rel)).unwrap(),
            "sealed game asset bytes mismatch for {rel}"
        );
        let expected_path = format!("assets/{rel}");
        assert!(
            manifest_files
                .iter()
                .any(|row| row["path"] == expected_path && row["executable"] == false),
            "sealed manifest missing {expected_path}"
        );
    }

    for omitted in required_game_assets {
        let (_t, target, assets, results, id) = fixture();
        fs::remove_file(assets.join(omitted)).unwrap();
        assert_eq!(
            seal(&id, &target, &assets, &results).unwrap_err(),
            "artifact_assets_incomplete",
            "omitting {omitted} must fail with artifact_assets_incomplete"
        );
        assert!(!results.join(format!("{}.artifacts", id.action_id)).exists());
    }
}
#[test]
fn cargo_host_accepts_only_exact_owned_alias_and_cancel_never_publishes() {
    let (_t, target, assets, results, id) = fixture();
    let host = target.join("release/forge-ide-web-host");
    fs::hard_link(
        &host,
        target.join("release/deps/forge_ide_web_host-0123456789abcdef"),
    )
    .unwrap();
    assert!(seal(&id, &target, &assets, &results).is_ok());
    let (_t, target, assets, results, id) = fixture();
    fs::hard_link(
        target.join("release/forge-ide-web-host"),
        target.join("unexplained"),
    )
    .unwrap();
    assert_eq!(
        seal(&id, &target, &assets, &results).unwrap_err(),
        "cargo_host_alias_not_exact"
    );
    let (_t, target, assets, results, id) = fixture();
    assert!(seal_portal_artifacts(ArtifactSealRequest {
        identity: &id,
        target: &target,
        assets: &assets,
        commands: &[],
        build_uid: test_build_uid(),
        results: &results,
        reader_group: nix::unistd::getegid().as_raw(),
        cancelled: &AtomicBool::new(true)
    })
    .is_err());
    assert!(!results.join(format!("{}.artifacts", id.action_id)).exists());
}

#[test]
fn installed_interfaces_describe_but_never_admit_private_flags_or_unstaged_execution() {
    use std::os::unix::process::CommandExt;
    for executable in [
        env!("CARGO_BIN_EXE_forge-ci-check"),
        env!("CARGO_BIN_EXE_forge-native-ci-check"),
    ] {
        let output = std::process::Command::new(executable)
            .arg("--describe-policy")
            .output()
            .unwrap();
        assert!(output.status.success());
        let actual: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            actual,
            forge_ci_common::native_policy::native_policy_descriptor()
        );
        for args in [
            vec!["--child", "/tmp/forged-spec"],
            vec!["--config", "/tmp/forged-config"],
            vec!["--describe-policy", "extra"],
            vec!["00000000-0000-0000-0000-000000000001"],
        ] {
            let output = std::process::Command::new(executable)
                .arg0("forge-ci-build-child")
                .args(args)
                .output()
                .unwrap();
            assert!(!output.status.success());
            assert!(output.stdout.is_empty());
        }
    }
    let private = std::process::Command::new(env!("CARGO_BIN_EXE_forge-ci-build-child"))
        .arg("/tmp/not-a-real-spec")
        .output()
        .unwrap();
    assert!(!private.status.success());
}

#[test]
fn normal_producer_wire_envelopes_are_accepted_and_db_inputs_are_not_spool_requests() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../runtime/forge-work/publication/tests/fixtures/native_v4_wire.json"
    ))
    .unwrap();
    let cases = fixture["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 2);
    for case in cases {
        let spool = &case["native_v4_public_spool"];
        let request: ActionRequest = serde_json::from_value(spool.clone()).unwrap();
        let mut cfg = config();
        if case["scope"] == "main" {
            assert_eq!(
                request.validate(&request.action_id, &cfg).unwrap_err(),
                "portal_artifact_export_required_on_main"
            );
            cfg.portal_artifact_export = true;
        }
        request.validate(&request.action_id, &cfg).unwrap();
        assert_eq!(spool.as_object().unwrap().len(), 12);
        assert_eq!(
            request.expected_main,
            case["native_v4_input"]["integration_base"]
        );
        assert_eq!(
            request.candidate_commit,
            case["native_v4_input"]["candidate_commit"]
        );
        assert!(serde_json::from_value::<ActionRequest>(case["native_v4_input"].clone()).is_err());
        let historical: ActionRequest =
            serde_json::from_value(case["historical_public_spool"].clone()).unwrap();
        assert!(historical
            .validate(&historical.action_id, &config())
            .is_err());
        if case["scope"] == "main" {
            assert_eq!(request.candidate_commit, request.expected_main);
        } else {
            assert_eq!(case["native_v4_input"]["source_branch"], "feature/codex");
            assert!(request.branch_scope.starts_with("branch/feature-codex-"));
        }
        let raw = serde_json::to_vec(spool).unwrap();
        let mut canonical_raw = raw;
        canonical_raw.push(b'\n');
        use sha2::Digest;
        let expected = if case["scope"] == "main" {
            "886684428c2402a36b63d6211e87992cbe68822a2ea305826a615e23fdc9c1d3"
        } else {
            "91dce480140e0f9e3f666177ad714374f8daca302923d0f2a44f9d7f28897f29"
        };
        assert_eq!(
            format!("{:x}", sha2::Sha256::digest(&canonical_raw)),
            expected,
            "raw request receipt binding includes the producer newline"
        );
        let round_trip: ActionRequest = serde_json::from_slice(&canonical_raw).unwrap();
        assert_eq!(round_trip.bundle_sha256, request.bundle_sha256);
    }
}

#[test]
fn protected_main_inventory_requires_every_declared_binary_and_sealed_portal_asset() {
    release_inventory_round_trip(false);
}

#[test]
fn peer_inventory_binds_source_and_every_workspace_command_before_accepting_role_bytes() {
    release_inventory_round_trip(true);
}

fn release_inventory_round_trip(peers: bool) {
    use forge_ci::verifier::{capture_for_policy, cargo_cache::CacheKey};
    use forge_ci_common::{native_policy, release_inputs};
    use sha2::{Digest, Sha256};
    let (temp, target, assets, results, id) = fixture();
    let source = temp.0.join("source");
    fs::create_dir_all(source.join("src/rust")).unwrap();
    fn normalize_source_tree(path: &Path, file_mode: u32) {
        let m = path.symlink_metadata().unwrap();
        if m.is_dir() {
            fs::set_permissions(path, fs::Permissions::from_mode(0o750)).unwrap();
            for e in fs::read_dir(path).unwrap() {
                normalize_source_tree(&e.unwrap().path(), file_mode);
            }
        } else {
            fs::set_permissions(path, fs::Permissions::from_mode(file_mode)).unwrap();
        }
    }
    let mut profile_data = json!({"compiler_and_feature_env":{"CARGO_INCREMENTAL":"0"},"toolchain":{"cargo":"pinned"},"repo_build_config":{},"host_platform":"fixture"});
    let (policy, commands) = if peers {
        fs::write(
            source.join(release_inputs::PEER_INDEX),
            release_inputs::INDEX_BYTES,
        )
        .unwrap();
        for &owner in release_inputs::PEER_WORKSPACES {
            let dir = source.join("src/rust").join(owner);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("Cargo.toml"), format!("[workspace]\n# {owner}")).unwrap();
            fs::write(dir.join("Cargo.lock"), format!("version = 4\n# {owner}")).unwrap();
        }
        normalize_source_tree(&source, 0o640);
        let files = release_inputs::workspace_file_map(|path| {
            fs::read(source.join(path)).map_err(|e| e.to_string())
        })
        .unwrap();
        profile_data["workspace_map_sha256"] = json!(release_inputs::workspace_map_sha256(&files));
        (
            native_policy::peer_policy_sha256(),
            release_inputs::peer_command_witness(),
        )
    } else {
        fs::write(source.join("src/rust/Cargo.lock"), "pinned release inputs").unwrap();
        normalize_source_tree(&source, 0o440);
        (native_policy::native_policy_sha256(), Vec::new())
    };
    let hash = |bytes: &[u8]| format!("{:x}", Sha256::digest(bytes));
    let profile = CacheKey {
        project_alias: "homelab".into(),
        branch_scope: "main".into(),
        compat_key: hash(&serde_json::to_vec(&profile_data).unwrap()),
        compat_inputs: profile_data,
    };
    let group = nix::unistd::getegid().as_raw();
    let cancelled = AtomicBool::new(false);
    let seal = || {
        capture_for_policy(
            ArtifactSealRequest {
                identity: &id,
                target: &target,
                assets: &assets,
                commands: &commands,
                build_uid: test_build_uid(),
                results: &results,
                reader_group: group,
                cancelled: &cancelled,
            },
            &source,
            &profile,
            &policy,
        )
    };
    let receipt_path = results.join(format!("{}.release-inputs.json", id.action_id));
    let binary = |name: &str| target.join("release").join(name);
    for name in [
        "forge-ide-web-host",
        "forge-ci-service",
        "forge-agent",
        "forge-mcp-db",
        "forge-pg-proxy",
    ] {
        let path = binary(name);
        fs::write(&path, name).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o750)).unwrap();
        if nix::unistd::geteuid().is_root() {
            nix::unistd::chown(
                &path,
                Some(nix::unistd::Uid::from_raw(test_build_uid())),
                None,
            )
            .unwrap();
        }
    }
    if peers {
        let worker = b"\0asm\x01\0\0\0\x00\x02\x01s";
        let write = |name: &str, bytes: &[u8]| {
            let path = assets.join(name);
            fs::write(&path, bytes).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
            if nix::unistd::geteuid().is_root() {
                nix::unistd::chown(
                    &path,
                    Some(nix::unistd::Uid::from_raw(test_build_uid())),
                    None,
                )
                .unwrap();
            }
        };
        assert_eq!(seal().unwrap_err(), "studio_worker_missing");
        write("studio.wasm", worker);
        assert_eq!(seal().unwrap_err(), "studio_checksum_missing");
        write("studio.wasm.sha256", b"wrong digest");
        assert_eq!(seal().unwrap_err(), "studio_worker_invalid");
        write(
            "studio.wasm.sha256",
            format!("{}\n", hash(worker)).as_bytes(),
        );
        assert_eq!(seal().unwrap_err(), "studio_worker_invalid");
        write("studio.wasm.sha256", hash(worker).as_bytes());
    }
    let pg = binary("forge-pg-proxy");
    let held = pg.with_extension("held");
    fs::rename(&pg, &held).unwrap();
    assert!(seal().is_err());
    assert!(!receipt_path.exists());
    std::os::unix::fs::symlink(&held, &pg).unwrap();
    assert!(seal().is_err());
    assert!(!receipt_path.exists());
    fs::remove_file(&pg).unwrap();
    fs::rename(&held, &pg).unwrap();
    fs::set_permissions(&pg, fs::Permissions::from_mode(0o640)).unwrap();
    assert!(seal().is_err());
    assert!(!receipt_path.exists());
    fs::set_permissions(&pg, fs::Permissions::from_mode(0o750)).unwrap();
    let (portal, receipt) = seal().unwrap();
    let raw = fs::read(&receipt_path).unwrap();
    let body: serde_json::Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(receipt["manifest_sha256"], hash(&raw));
    assert_eq!(body["portal_manifest_sha256"], portal.manifest_sha256);
    assert_eq!(body["source_commit"], id.source_commit);
    assert_eq!(body["source_tree"], id.source_tree);
    if peers {
        assert!(body.get("cargo_lock_sha256").is_none());
        assert_eq!(body["workspace_files"].as_object().unwrap().len(), 10);
        assert_eq!(body["build_commands"], json!(commands));
        assert_eq!(
            body["workspace_map_sha256"],
            receipt["workspace_map_sha256"]
        );
        assert_eq!(body["schema_version"], 2);
    } else {
        assert_eq!(body["cargo_lock_sha256"], hash(b"pinned release inputs"));
        assert_eq!(body["schema_version"], 1);
    }
    assert_eq!(body["roles"].as_object().unwrap().len(), 5);
    for (role, name, files) in [
        ("portal", "forge-ide-web-host", if peers { 14 } else { 12 }),
        ("ci", "forge-ci-service", 1),
        ("source-agent", "forge-agent", 1),
        ("mcp", "forge-mcp-db", 1),
        ("pg-proxy", "forge-pg-proxy", 1),
    ] {
        let found = &body["roles"][role];
        assert_eq!(found["sha256"], hash(name.as_bytes()));
        assert_eq!(found["binary"], format!("bin/{name}"));
        assert_eq!(found["file_count"], files);
    }
    let mut main = json!({"action_id":id.action_id,"candidate_commit":id.source_commit,"candidate_tree":id.source_tree,
        "artifact_export":portal,"release_build_inputs":receipt});
    if peers {
        main["policy_sha256"] = json!(&policy);
        // The main receipt authenticates the manifest bytes. Rebind the outer packet
        // hash for these negative cases to exercise its independent semantic checks.
        for pointer in [
            "/workspace_files/kernel/lock_sha256",
            "/build_steps/0/workspace",
            "/build_commands/0/argv/3",
            "/build_commands/0/returncode",
            "/policy_sha256",
        ] {
            let mut changed = body.clone();
            *changed.pointer_mut(pointer).unwrap() = json!("substituted");
            let raw = serde_json::to_vec(&changed).unwrap();
            let mut main = main.clone();
            main["release_build_inputs"]["manifest_sha256"] = json!(hash(&raw));
            assert!(
                release_inputs::verify_role(&main, &raw, "ci", &hash(b"forge-ci-service")).is_err(),
                "{pointer}"
            );
        }
        let lock = source.join("src/rust/interfaces/Cargo.lock");
        let original = fs::read(&lock).unwrap();
        fs::write(&lock, b"changed lock").unwrap();
        assert!(seal().is_err());
        fs::write(&lock, original).unwrap();
        let mut mixed = main.clone();
        mixed["release_build_inputs"]["schema_version"] = json!(1);
        assert!(
            release_inputs::verify_role(&mixed, &raw, "ci", &hash(b"forge-ci-service")).is_err()
        );
        assert!(release_inputs::verify_role(&main, &raw, "ci", &hash(b"other binary")).is_err());
    }
    for role in forge_ci_common::release_inputs::roles() {
        forge_ci_common::release_inputs::verify_role(
            &main,
            &raw,
            &role.name,
            &hash(role.binary.as_bytes()),
        )
        .unwrap();
    }
    let mut different = main.clone();
    different["candidate_tree"] = json!("d".repeat(40));
    assert!(forge_ci_common::release_inputs::verify_role(
        &different,
        &raw,
        "ci",
        &hash(b"forge-ci-service")
    )
    .is_err());
    assert_eq!(seal().unwrap().1, receipt);
    fs::write(pg, "other build").unwrap();
    assert!(seal().is_err());
    assert_eq!(fs::read(&receipt_path).unwrap(), raw);
    fs::write(assets.join("style.css"), "changed asset").unwrap();
    assert!(seal().is_err());
    assert_eq!(fs::read(receipt_path).unwrap(), raw);
}
