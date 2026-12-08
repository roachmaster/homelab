//! Plan-sealing tests and the shared release fixture.

use super::super::{is_canonical_uuid, PortalReleaseActor};
use crate::portal_release_actor::config::{
    artifact_commands_for_profile, canonical, decode, main_checks, sha, v3_main_phases,
    ActorConfig, CORE,
};
use crate::portal_release_actor::system::{Probe, SystemPort};
use serde_json::{json, Map, Value};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

mod peer_packet;

struct FixtureDirectory(PathBuf);

impl FixtureDirectory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "forge-actor-test-{}-{sequence}",
            std::process::id(),
        ));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&root)
            .unwrap();
        Self(root)
    }
}

impl Drop for FixtureDirectory {
    fn drop(&mut self) {
        make_directories_writable(&self.0);
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn make_directories_writable(directory: &Path) {
    let _ = std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700));
    if let Ok(entries) = std::fs::read_dir(directory) {
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                make_directories_writable(&entry.path());
            }
        }
    }
}

pub(super) struct ReleaseFixture {
    pub(super) actor: PortalReleaseActor,
    pub(super) job: Value,
    pub(super) authority: Value,
    _directory: FixtureDirectory,
}

impl ReleaseFixture {
    pub(super) fn prepare(&mut self) -> Value {
        let outcome = self
            .actor
            .invoke("plan", &self.job, None, Some(&self.authority))
            .expect("plan succeeds");
        assert_eq!(outcome["status"], "planned");
        assert_eq!(self.state()["phase"], "prepared");
        outcome["plan"].clone()
    }

    pub(super) fn state(&self) -> Value {
        let path = self
            .actor
            .config
            .state_root
            .join(self.job["release_id"].as_str().unwrap())
            .join("state.json");
        decode(&std::fs::read(path).unwrap()).unwrap()
    }
}

struct FakeSystem {
    current: Map<String, Value>,
    commit: String,
}

impl SystemPort for FakeSystem {
    fn call(
        &self,
        _argv: &[String],
        _timeout: f64,
        _data: Option<&[u8]>,
    ) -> Result<Vec<u8>, String> {
        Err("unused".to_string())
    }
    fn show(&self, _key: &str) -> Result<String, String> {
        Err("unused".to_string())
    }
    fn authorize(
        &self,
        _job: &Value,
        _authority: &Value,
        _start: bool,
        _plan: Option<&str>,
    ) -> Result<bool, String> {
        Ok(true)
    }
    fn current(&self) -> Result<Map<String, Value>, String> {
        Ok(self.current.clone())
    }
    fn main_head(&self, _config: &ActorConfig) -> Result<String, String> {
        Ok(self.commit.clone())
    }
    fn reload(&self) -> Result<(), String> {
        Ok(())
    }
    fn restart(&self) -> Result<(), String> {
        Ok(())
    }
    fn restart_pending(&self) -> Result<bool, String> {
        Ok(false)
    }
    fn ensure_entry_bridge(&self) -> Result<(), String> {
        Ok(())
    }
    fn candidate_start(
        &self,
        _config: &ActorConfig,
        _release: &str,
        _binary: &Path,
        _config_path: &Path,
    ) -> Result<(), String> {
        Ok(())
    }
    fn candidate_stop(&self, _release: &str) -> Result<(), String> {
        Ok(())
    }
}

struct OkProbe;
impl Probe for OkProbe {
    fn check(&mut self, _inventory: &Value, _project: &str) -> Result<Map<String, Value>, String> {
        Ok(Map::new())
    }
}

#[test]
fn uuid_shape() {
    assert!(is_canonical_uuid("123e4567-e89b-12d3-a456-426614174000"));
    assert!(!is_canonical_uuid("123E4567-e89b-12d3-a456-426614174000"));
    assert!(!is_canonical_uuid("not-a-uuid"));
}

#[test]
fn plan_seals_a_prepared_release() {
    for version in [2, 3, 4] {
        plan_fixture(version, 18);
    }
}
#[test]
fn plan_seals_abi19_release_with_exact_artifact_boundary() {
    plan_fixture(4, 19);
}
#[test]
fn native_plan_refuses_inconsistent_receipts_before_writing_release_state() {
    let mut fixture = release_fixture(4, 18);
    let action = fixture.job["ci_action_id"].as_str().unwrap();
    let path = fixture
        .actor
        .config
        .ci_results_root
        .join(format!("{action}.json"));
    let original = decode(&std::fs::read(&path).unwrap()).unwrap();
    let (state, release) = fixture.actor.paths(&fixture.job);
    for (field, value) in [
        ("gate_manifest_sha256", json!("d".repeat(64))),
        ("failure", json!("cancelled_or_timed_out")),
        ("failure_kind", json!("infrastructure")),
        ("passed_kinds", json!(["tests"])),
        ("request_sha256", json!("invalid")),
    ] {
        let mut receipt = original.clone();
        receipt[field] = value;
        let bytes = canonical(&receipt);
        std::fs::write(&path, &bytes).unwrap();
        let mut job = fixture.job.clone();
        job["ci_receipt_sha256"] = json!(sha(&bytes));
        job["gate_manifest_sha256"] = receipt["gate_manifest_sha256"].clone();
        let result = fixture
            .actor
            .invoke("plan", &job, None, Some(&fixture.authority));
        assert!(result.is_err(), "unexpected plan for {field}");
        assert!(!state.join("state.json").exists());
        assert!(!release.exists());
    }
}
#[test]
fn native_proof_rejects_legacy_ui_check_artifact_command() {
    let fixture = release_fixture(4, 18);
    let action = fixture.job["ci_action_id"].as_str().unwrap();
    let ci = &fixture.actor.config.ci_results_root;
    let manifest_path = ci.join(format!("{action}.artifacts/manifest.json"));
    let receipt_path = ci.join(format!("{action}.json"));

    let mut manifest = decode(&std::fs::read(&manifest_path).unwrap()).unwrap();
    assert_eq!(
        manifest["commands"][1],
        json!({"argv": ["/usr/bin/make", "release-assets"], "returncode": 0})
    );

    manifest["commands"][1] = json!({"argv": ["/usr/bin/make", "ui-check"], "returncode": 0});
    let manifest_raw = canonical(&manifest);
    std::fs::write(&manifest_path, &manifest_raw).unwrap();

    let mut receipt = decode(&std::fs::read(&receipt_path).unwrap()).unwrap();
    receipt["artifact_export"]["manifest_sha256"] = json!(sha(&manifest_raw));
    let receipt_raw = canonical(&receipt);
    std::fs::write(&receipt_path, &receipt_raw).unwrap();

    let mut job = fixture.job.clone();
    job["ci_receipt_sha256"] = json!(sha(&receipt_raw));

    assert_eq!(
        fixture.actor.proof(&job).unwrap_err(),
        "Artifact provenance mismatch"
    );
}

struct NativeReleaseSpec<'a> {
    abi: i64,
    release_id: &'a str,
    verification_id: &'a str,
    action_id: &'a str,
    commit: &'a str,
    tree: &'a str,
    room_payload: &'a [u8],
    yard_payload: &'a [u8],
}

fn write_native_v4_release_packet(ci: &Path, spec: &NativeReleaseSpec<'_>) -> (Value, Vec<u8>) {
    let packet = ci.join(format!("{}.artifacts", spec.action_id));
    std::fs::create_dir_all(packet.join("assets/game-assets/levels")).unwrap();
    std::fs::create_dir_all(packet.join("bin")).unwrap();

    let binary = format!("binary-{}", spec.commit).into_bytes();
    std::fs::write(packet.join("bin/forge-ide-web-host"), &binary).unwrap();
    let mut asset_files = Vec::new();
    let mut packet_files: Vec<Value> = vec![json!({
        "path": "bin/forge-ide-web-host",
        "sha256": sha(&binary),
        "byte_count": binary.len(),
        "executable": true,
    })];
    let mut total: i64 = binary.len() as i64;
    for name in CORE {
        let content = format!("content-{}-{name}", spec.commit).into_bytes();
        std::fs::write(packet.join("assets").join(name), &content).unwrap();
        asset_files.push(json!({"path": name, "sha256": sha(&content)}));
        packet_files.push(json!({
            "path": format!("assets/{name}"),
            "sha256": sha(&content),
            "byte_count": content.len(),
            "executable": false,
        }));
        total += content.len() as i64;
    }

    let assets_manifest = json!({
        "format_version": 1,
        "abi_version": spec.abi,
        "files": asset_files,
    });
    let assets_raw = canonical(&assets_manifest);
    std::fs::write(packet.join("assets/manifest.json"), &assets_raw).unwrap();
    packet_files.push(json!({
        "path": "assets/manifest.json",
        "sha256": sha(&assets_raw),
        "byte_count": assets_raw.len(),
        "executable": false,
    }));
    total += assets_raw.len() as i64;

    let game_manifest = json!({
        "entries": {
            "room-one": {
                "path": "levels/room-one.json",
                "sha256": sha(spec.room_payload),
            },
            "traversal-yard": {
                "path": "levels/traversal-yard.json",
                "sha256": sha(spec.yard_payload),
            },
        }
    });
    let game_manifest_raw = canonical(&game_manifest);
    let playtest_wasm = b"\0asm\x01\0\0\0";
    let playtest_digest = sha(playtest_wasm);
    for (rel, bytes) in [
        ("assets/scout-playtest.wasm", playtest_wasm.as_slice()),
        (
            "assets/scout-playtest.wasm.sha256",
            playtest_digest.as_bytes(),
        ),
        (
            "assets/game-assets/manifest.json",
            game_manifest_raw.as_slice(),
        ),
        ("assets/game-assets/levels/room-one.json", spec.room_payload),
        (
            "assets/game-assets/levels/traversal-yard.json",
            spec.yard_payload,
        ),
    ] {
        std::fs::write(packet.join(rel), bytes).unwrap();
        packet_files.push(json!({
            "path": rel,
            "sha256": sha(bytes),
            "byte_count": bytes.len(),
            "executable": false,
        }));
        total += bytes.len() as i64;
    }

    let commands = artifact_commands_for_profile(forge_ci_common::native_policy::NATIVE_PROFILE);
    assert_eq!(
        commands[1],
        json!({"argv": ["/usr/bin/make", "release-assets"], "returncode": 0})
    );
    let manifest = json!({
        "version": 1,
        "policy": "forge-portal-artifact-v1",
        "action_id": spec.action_id,
        "source_commit": spec.commit,
        "source_tree": spec.tree,
        "request_sha256": "c".repeat(64),
        "commands": commands,
        "files": packet_files,
    });
    let manifest_raw = canonical(&manifest);
    std::fs::write(packet.join("manifest.json"), &manifest_raw).unwrap();

    let phases: Vec<Value> = forge_ci_common::native_policy::native_phases_for_scope("main")
        .unwrap()
        .into_iter()
        .enumerate()
        .map(|(index, phase)| {
            json!({
                "index": index,
                "phase_id": phase.phase_id,
                "kind": phase.kind,
                "argv": phase.argv,
                "returncode": 0,
            })
        })
        .collect();
    let checks: Vec<Value> = phases
        .iter()
        .map(|phase| json!({"index": phase["index"], "argv": phase["argv"], "returncode": 0}))
        .collect();
    let gate_manifest = forge_ci_common::native_policy::native_gate_contract("main").unwrap();
    let result = json!({
        "action_id": spec.action_id,
        "candidate_commit": spec.commit,
        "candidate_tree": spec.tree,
        "expected_main": spec.commit,
        "gate_manifest_sha256": gate_manifest,
        "branch_scope": "main",
        "verification_profile": forge_ci_common::native_policy::NATIVE_PROFILE,
        "status": "passed",
        "version": 4,
        "result_version": 4,
        "cleanup_confirmed": true,
        "checks": checks,
        "phase_results": phases,
        "failure": Value::Null,
        "failure_kind": Value::Null,
        "passed_kinds": [
            "browser",
            "compilation",
            "formatting",
            "lint",
            "tests",
            "verification"
        ],
        "coverage": forge_ci_common::native_policy::native_coverage("main").unwrap(),
        "request_sha256": "c".repeat(64),
        "artifact_export": {
            "version": 1,
            "policy": "forge-portal-artifact-v1",
            "action_id": spec.action_id,
            "source_commit": spec.commit,
            "source_tree": spec.tree,
            "manifest_sha256": sha(&manifest_raw),
            "file_count": manifest["files"].as_array().unwrap().len(),
            "total_bytes": total,
        },
    });
    let result_raw = canonical(&result);
    std::fs::write(ci.join(format!("{}.json", spec.action_id)), &result_raw).unwrap();

    let job = json!({
        "release_id": spec.release_id,
        "verification_id": spec.verification_id,
        "owner_id": "lrocha",
        "project_alias": "homelab",
        "commit_sha": spec.commit,
        "tree_sha": spec.tree,
        "ci_action_id": spec.action_id,
        "ci_receipt_sha256": sha(&result_raw),
        "gate_manifest_sha256": result["gate_manifest_sha256"],
    });
    (job, game_manifest_raw)
}

#[test]
fn native_release_n_to_n_plus_1_proof_plan_and_archive_succeed_with_release_assets() {
    exercise_native_archive(false);
}

#[test]
fn studio_worker_release_replays_prior_two_module_peer_archive() {
    exercise_native_archive(true);
}

fn exercise_native_archive(prior_peers: bool) {
    use forge_ci_common::release_inputs::PeerBuild;
    let mut fixture = release_fixture(4, 18);
    let ci = fixture.actor.config.ci_results_root.clone();

    let commit_n = "1".repeat(40);
    let tree_n = "3".repeat(40);
    let room_n: &[u8] = br#"{"level":"room-one","release":"n"}"#;
    let yard_n: &[u8] = br#"{"level":"traversal-yard","release":"n"}"#;
    let (mut job_n, game_manifest_n_raw) = write_native_v4_release_packet(
        &ci,
        &NativeReleaseSpec {
            abi: 18,
            release_id: "123e4567-e89b-12d3-a456-426614174100",
            verification_id: "123e4567-e89b-12d3-a456-426614174102",
            action_id: "123e4567-e89b-12d3-a456-426614174101",
            commit: &commit_n,
            tree: &tree_n,
            room_payload: room_n,
            yard_payload: yard_n,
        },
    );

    if prior_peers {
        peer_packet::bind(&ci, &mut job_n, PeerBuild::CargoCutover);
    }
    let initial_current = fixture.actor.system.current().unwrap();
    fixture.actor.system = Box::new(FakeSystem {
        current: initial_current,
        commit: commit_n,
    });

    let (_root_n, _manifest_sha_n, inventory_n) = fixture
        .actor
        .proof(&job_n)
        .expect("Release N proof succeeds with make release-assets");
    assert_eq!(inventory_n.len(), 12);
    for required in [
        "assets/game-assets/manifest.json",
        "assets/game-assets/levels/room-one.json",
        "assets/game-assets/levels/traversal-yard.json",
    ] {
        assert!(
            inventory_n.contains_key(required),
            "Release N inventory missing {required}"
        );
    }

    let outcome_n = fixture
        .actor
        .invoke("plan", &job_n, None, Some(&fixture.authority))
        .expect("Release N plan succeeds");
    assert_eq!(outcome_n["status"], "planned");

    let (state_dir_n, release_n) = fixture.actor.paths(&job_n);
    let state_n = decode(&std::fs::read(state_dir_n.join("state.json")).unwrap()).unwrap();
    assert_eq!(state_n["phase"], "prepared");
    assert_eq!(
        std::fs::read(release_n.join("assets/game-assets/manifest.json")).unwrap(),
        game_manifest_n_raw
    );
    assert_eq!(
        std::fs::read(release_n.join("assets/game-assets/levels/room-one.json")).unwrap(),
        room_n
    );
    assert_eq!(
        std::fs::read(release_n.join("assets/game-assets/levels/traversal-yard.json")).unwrap(),
        yard_n
    );

    // Promote Release N to the live portal observation before planning Release N+1.
    let mut live_n = Map::new();
    let binary_n = release_n
        .join("bin/forge-ide-web-host")
        .to_string_lossy()
        .into_owned();
    live_n.insert("binary".to_string(), Value::String(binary_n.clone()));
    live_n.insert("config".to_string(), state_n["live_config"].clone());
    live_n.insert("pid".to_string(), json!(101));
    live_n.insert("process_binary".to_string(), Value::String(binary_n));
    live_n.insert("service_type".to_string(), Value::String("simple".into()));
    live_n.insert("active_state".to_string(), Value::String("active".into()));
    live_n.insert("sub_state".to_string(), Value::String("running".into()));
    live_n.insert("startup_job".to_string(), json!(false));

    let commit_n1 = "2".repeat(40);
    let tree_n1 = "4".repeat(40);
    let room_n1: &[u8] = br#"{"level":"room-one","release":"n+1"}"#;
    let yard_n1: &[u8] = br#"{"level":"traversal-yard","release":"n+1"}"#;
    let (mut job_n1, game_manifest_n1_raw) = write_native_v4_release_packet(
        &ci,
        &NativeReleaseSpec {
            abi: 18,
            release_id: "123e4567-e89b-12d3-a456-426614174200",
            verification_id: "123e4567-e89b-12d3-a456-426614174202",
            action_id: "123e4567-e89b-12d3-a456-426614174201",
            commit: &commit_n1,
            tree: &tree_n1,
            room_payload: room_n1,
            yard_payload: yard_n1,
        },
    );

    peer_packet::bind(&ci, &mut job_n1, PeerBuild::StudioWorker);
    fixture.actor.system = Box::new(FakeSystem {
        current: live_n,
        commit: commit_n1,
    });

    let (_root_n1, _manifest_sha_n1, inventory_n1) = fixture
        .actor
        .proof(&job_n1)
        .expect("Release N+1 proof succeeds with make release-assets");
    assert_eq!(inventory_n1.len(), 14);

    let outcome_n1 = fixture
        .actor
        .invoke("plan", &job_n1, None, Some(&fixture.authority))
        .expect("Release N+1 plan archives Release N cooked game-assets");
    assert_eq!(outcome_n1["status"], "planned");

    let (state_dir_n1, release_n1) = fixture.actor.paths(&job_n1);
    let state_n1 = decode(&std::fs::read(state_dir_n1.join("state.json")).unwrap()).unwrap();
    assert_eq!(state_n1["phase"], "prepared");
    assert_eq!(
        std::fs::read(release_n1.join("assets/game-assets/manifest.json")).unwrap(),
        game_manifest_n1_raw
    );

    let archived_n = fixture
        .actor
        .config
        .replay_archive_root
        .join(sha(&game_manifest_n_raw));
    assert_eq!(
        std::fs::read(archived_n.join("manifest.json")).unwrap(),
        game_manifest_n_raw
    );
    assert_eq!(
        std::fs::read(archived_n.join("levels/room-one.json")).unwrap(),
        room_n
    );
    assert_eq!(
        std::fs::read(archived_n.join("levels/traversal-yard.json")).unwrap(),
        yard_n
    );

    // Direct archive replay against live Release N stays idempotent.
    let current_n = fixture.actor.current().unwrap();
    fixture.actor.archive(&current_n).unwrap();
}
fn plan_fixture(version: i64, abi: i64) {
    release_fixture(version, abi).prepare();
}

pub(super) fn release_fixture(version: i64, abi: i64) -> ReleaseFixture {
    let directory = FixtureDirectory::new();
    let root = &directory.0;
    let ci = root.join("ci");
    let web = root.join("web");
    let releases = root.join("releases");
    let state_root = root.join("state");
    let archive_root = root.join("archive");
    for directory in [&ci, &web, &releases, &state_root, &archive_root] {
        std::fs::create_dir_all(directory).unwrap();
    }
    let commit = "a".repeat(40);
    let tree = "b".repeat(40);
    let action = "123e4567-e89b-12d3-a456-426614174001";
    // The sealed packet.
    let packet = ci.join(format!("{action}.artifacts"));
    std::fs::create_dir_all(packet.join("assets")).unwrap();
    std::fs::create_dir_all(packet.join("bin")).unwrap();
    // An explicit owned qualification can feed the exact shipped host and assets.
    // The normal fixture remains self-contained; no hidden deployment path is read.
    let built = (abi == 19)
        .then(|| std::env::var_os("FORGE_ACTOR_TEST_ARTIFACTS"))
        .flatten()
        .map(PathBuf::from);
    let binary = match &built {
        Some(root) => std::fs::read(root.join("bin/forge-ide-web-host")).unwrap(),
        None => b"binary".to_vec(),
    };
    if built.is_some() {
        assert!(binary.starts_with(b"\x7fELF"));
    }
    std::fs::write(packet.join("bin/forge-ide-web-host"), &binary).unwrap();
    let mut asset_files = Vec::new();
    let mut packet_files: Vec<Value> = vec![json!({
        "path": "bin/forge-ide-web-host",
        "sha256": sha(&binary),
        "byte_count": binary.len(),
        "executable": true,
    })];
    let mut total: i64 = binary.len() as i64;
    for name in CORE {
        let content = match &built {
            Some(root) => std::fs::read(root.join("assets").join(name)).unwrap(),
            None => format!("content-{name}").into_bytes(),
        };
        if built.is_some() && name == "app.wasm" {
            assert!(content.starts_with(b"\0asm\x01\0\0\0"));
        }
        std::fs::write(packet.join("assets").join(name), &content).unwrap();
        asset_files.push(json!({"path": name, "sha256": sha(&content)}));
        packet_files.push(json!({
            "path": format!("assets/{name}"),
            "sha256": sha(&content),
            "byte_count": content.len(),
            "executable": false,
        }));
        total += content.len() as i64;
    }
    let assets_manifest = json!({
        "format_version": 1, "abi_version": abi, "files": asset_files,
    });
    let assets_raw = if let Some(root) = &built {
        let raw = std::fs::read(root.join("assets/manifest.json")).unwrap();
        assert_eq!(decode(&raw).unwrap(), assets_manifest);
        raw
    } else {
        canonical(&assets_manifest)
    };
    std::fs::write(packet.join("assets/manifest.json"), &assets_raw).unwrap();
    packet_files.push(json!({
        "path": "assets/manifest.json",
        "sha256": sha(&assets_raw),
        "byte_count": assets_raw.len(),
        "executable": false,
    }));
    total += assets_raw.len() as i64;
    if version == 4 {
        let wasm = b"\0asm\x01\0\0\0";
        let room = b"{}";
        let game = canonical(&json!({"entries":{
            "room-one":{"path":"levels/room-one.json","sha256":sha(room)},
            "traversal-yard":{"path":"levels/traversal-yard.json","sha256":sha(room)}
        }}));
        let wasm_sha = sha(wasm);
        for (name, fixture_bytes) in [
            ("scout-playtest.wasm", wasm.as_slice()),
            ("scout-playtest.wasm.sha256", wasm_sha.as_bytes()),
            ("game-assets/manifest.json", game.as_slice()),
            ("game-assets/levels/room-one.json", room.as_slice()),
            ("game-assets/levels/traversal-yard.json", room.as_slice()),
        ] {
            let rel = format!("assets/{name}");
            let raw = built.as_ref().map_or_else(
                || fixture_bytes.to_vec(),
                |root| std::fs::read(root.join(&rel)).unwrap(),
            );
            let dest = packet.join(&rel);
            std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
            std::fs::write(dest, &raw).unwrap();
            packet_files.push(
                json!({"path":rel,"sha256":sha(&raw),"byte_count":raw.len(),"executable":false}),
            );
            total += raw.len() as i64;
        }
    }
    let manifest = json!({
        "version": 1, "policy": "forge-portal-artifact-v1",
        "action_id": action, "source_commit": commit, "source_tree": tree,
        "request_sha256": "c".repeat(64),
        "commands": artifact_commands_for_profile(&format!("forge-sdlc-jenkins-v{version}")),
        "files": packet_files,
    });
    let manifest_raw = canonical(&manifest);
    std::fs::write(packet.join("manifest.json"), &manifest_raw).unwrap();
    let file_count = manifest["files"].as_array().unwrap().len();
    let mut result = json!({
        "action_id": action, "candidate_commit": commit, "candidate_tree": tree,
        "expected_main": commit, "gate_manifest_sha256": "d".repeat(64),
        "branch_scope": "main", "verification_profile": "forge-sdlc-jenkins-v2",
        "status": "passed", "version": 2, "cleanup_confirmed": true,
        "checks": main_checks().iter().enumerate().map(|(index, argv)| {
            json!({"index": index, "argv": argv, "returncode": 0})
        }).collect::<Vec<_>>(),
        "coverage": {"scope": "main", "browser": "required",
            "database": "required_zero_skips", "backend_suites": "all_four"},
        "request_sha256": "c".repeat(64),
        "artifact_export": {
            "version": 1, "policy": "forge-portal-artifact-v1",
            "action_id": action, "source_commit": commit, "source_tree": tree,
            "manifest_sha256": sha(&manifest_raw),
            "file_count": file_count, "total_bytes": total,
        },
    });
    if version >= 3 {
        let profile = format!("forge-sdlc-jenkins-v{version}");
        let phases = if version == 4 {
            forge_ci_common::native_policy::native_phases_for_scope("main").unwrap().into_iter().enumerate().map(|(index,p)|json!({"index":index,"phase_id":p.phase_id,"kind":p.kind,"argv":p.argv,"returncode":0})).collect::<Vec<_>>()
        } else {
            v3_main_phases()
        };
        result["version"] = json!(version);
        result["result_version"] = json!(version);
        result["verification_profile"] = json!(profile);
        result["checks"] = Value::Array(
            phases
                .iter()
                .map(|p| json!({"index":p["index"],"argv":p["argv"],"returncode":0}))
                .collect(),
        );
        result["phase_results"] = json!(phases);
        result["failure_kind"] = Value::Null;
        result["passed_kinds"] = json!([
            "browser",
            "compilation",
            "formatting",
            "lint",
            "tests",
            "verification"
        ]);
        if version == 4 {
            result["coverage"] = forge_ci_common::native_policy::native_coverage("main").unwrap();
            result["gate_manifest_sha256"] =
                json!(forge_ci_common::native_policy::native_gate_contract("main").unwrap());
            result["failure"] = Value::Null;
        }
    }
    let result_raw = canonical(&result);
    std::fs::write(ci.join(format!("{action}.json")), &result_raw).unwrap();
    // The currently-live portal: config + override + replay assets.
    let old_release = releases.join("portal-auto-old");
    let live_config = json!({
        "bind": "127.0.0.1:8788",
        "public_origin": "https://portal.thedevex.com",
        "session_auth": "trusted_proxy",
        "assets": old_release.join("assets").to_string_lossy(),
    });
    std::fs::write(web.join("live.json"), canonical(&live_config)).unwrap();
    std::fs::write(web.join("override.conf"), b"[Service]\nExecStart=\n").unwrap();
    let game_assets = old_release.join("assets/game-assets");
    std::fs::create_dir_all(game_assets.join("levels")).unwrap();
    let room = b"{}";
    let yard = b"{}";
    let game_manifest = json!({
        "entries": {
            "room-one": {"path": "levels/room-one.json", "sha256": sha(room)},
            "traversal-yard": {"path": "levels/traversal-yard.json", "sha256": sha(yard)},
        }
    });
    std::fs::write(game_assets.join("manifest.json"), canonical(&game_manifest)).unwrap();
    std::fs::write(game_assets.join("levels/room-one.json"), room).unwrap();
    std::fs::write(game_assets.join("levels/traversal-yard.json"), yard).unwrap();
    for name in CORE {
        std::fs::write(old_release.join("assets").join(name), format!("old-{name}")).unwrap();
    }
    let group_name = nix::unistd::Group::from_gid(nix::unistd::getegid())
        .ok()
        .flatten()
        .map(|group| group.name)
        .unwrap_or_else(|| "users".to_string());
    let config = ActorConfig {
        owner: "lrocha".to_string(),
        project_alias: "homelab".to_string(),
        repository: "roachmaster/homelab".to_string(),
        canonical_repo: PathBuf::from("/home/lrocha/repos/homelab"),
        ci_results_root: ci.clone(),
        releases_root: releases.clone(),
        web_config_root: web.clone(),
        state_root: state_root.clone(),
        override_path: web.join("override.conf"),
        replay_archive_root: archive_root.clone(),
        web_user: "homelab-web".to_string(),
        web_group: group_name,
        source_account: "lrocha".to_string(),
        source_github_config_dir: PathBuf::from("/home/lrocha/.config/gh"),
        candidate_port: 8789,
        expected_abi: abi,
        mcp_presence: None,
    };
    let mut current = Map::new();
    current.insert(
        "binary".to_string(),
        Value::String(
            old_release
                .join("bin/forge-ide-web-host")
                .to_string_lossy()
                .into_owned(),
        ),
    );
    current.insert(
        "config".to_string(),
        Value::String(web.join("live.json").to_string_lossy().into_owned()),
    );
    current.insert("pid".to_string(), json!(0));
    current.insert("process_binary".to_string(), Value::Null);
    current.insert(
        "service_type".to_string(),
        Value::String("simple".to_string()),
    );
    current.insert(
        "active_state".to_string(),
        Value::String("active".to_string()),
    );
    current.insert(
        "sub_state".to_string(),
        Value::String("running".to_string()),
    );
    current.insert("startup_job".to_string(), json!(false));
    let system = FakeSystem {
        current,
        commit: commit.clone(),
    };
    let mut actor = PortalReleaseActor::new(config, Box::new(system));
    // Test reader/writer: plain filesystem, no Root ownership.
    actor.read = Arc::new(|path, _maximum| std::fs::read(path).map_err(|error| error.to_string()));
    actor.write = Arc::new(|path, raw, mode, _group| {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        std::fs::write(path, raw).map_err(|error| error.to_string())?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
            .map_err(|error| error.to_string())
    });
    actor.public_directory = Some(Arc::new(|_root, directory| {
        std::fs::create_dir_all(directory).map_err(|error| error.to_string())
    }));
    actor.probe_factory = Arc::new(|_origin, _port| Box::new(OkProbe) as Box<dyn Probe>);
    let job = json!({
        "release_id": "123e4567-e89b-12d3-a456-426614174000",
        "verification_id": "123e4567-e89b-12d3-a456-426614174002",
        "owner_id": "lrocha", "project_alias": "homelab",
        "commit_sha": commit, "tree_sha": tree,
        "ci_action_id": action,
        "ci_receipt_sha256": sha(&result_raw),
        "gate_manifest_sha256": result["gate_manifest_sha256"],
    });
    if abi == 19 {
        assert!(actor.proof(&job).is_ok());
        actor.config.expected_abi = 18;
        assert_eq!(actor.proof(&job).unwrap_err(), "Portal asset ABI mismatch");
        actor.config.expected_abi = 19;
        for relative in ["bin/forge-ide-web-host", "assets/app.wasm"] {
            let path = packet.join(relative);
            let original = std::fs::read(&path).unwrap();
            let mut changed = original.clone();
            changed.push(0);
            std::fs::write(&path, changed).unwrap();
            assert_eq!(
                actor.proof(&job).unwrap_err(),
                "Artifact file digest mismatch"
            );
            std::fs::write(&path, original).unwrap();
        }
    }
    if version == 4 {
        let mut bad = result.clone();
        bad["checks"][45]["argv"] = json!([
            "/usr/bin/python3",
            "-B",
            "src/resources/deploy/mission-control/backend-suites.py",
            "--scope",
            "main"
        ]);
        let raw = canonical(&bad);
        std::fs::write(ci.join(format!("{action}.json")), &raw).unwrap();
        let mut bad_job = job.clone();
        bad_job["ci_receipt_sha256"] = json!(sha(&raw));
        assert!(actor.proof(&bad_job).is_err());
        std::fs::write(ci.join(format!("{action}.json")), &result_raw).unwrap();
    }
    let authority = json!({
        "generation": 1,
        "lease_token": "123e4567-e89b-12d3-a456-426614174003",
    });
    ReleaseFixture {
        actor,
        job,
        authority,
        _directory: directory,
    }
}
