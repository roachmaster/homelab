//! Production-boot component tests over in-memory `IoClient` doubles proving
//! Stage-1 reachability, bidirectional credential parity, and contract/manifest
//! validators catch HIST-20261211-01 and HIST-20261211-03 regressions and pass
//! cleanly on wired trees.

use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::InstanceProvider;
use forge_repo_tools::{
    register_repo_tools, register_repo_tools_with, ContractKind, RepoFsRequest, RepoFsResponse,
    RepoProcRequest, RepoProcResponse, RepoToolError, RepoToolsConfig, RepoToolsService,
};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct FixtureFs {
    files: Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>>,
}

impl FixtureFs {
    fn seed(&self, path: impl Into<PathBuf>, text: &str) {
        self.files
            .lock()
            .unwrap()
            .insert(path.into(), text.as_bytes().to_vec());
    }
}

impl IoClient for FixtureFs {
    type Request = RepoFsRequest;
    type Response = RepoFsResponse;
    type Error = RepoToolError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let files = self.files.lock().unwrap();
        match request {
            RepoFsRequest::ReadBytes(p) => files
                .get(&p)
                .cloned()
                .map(RepoFsResponse::Bytes)
                .ok_or_else(|| RepoToolError::Io(format!("missing {}", p.display()))),
            RepoFsRequest::IsFile(p) => Ok(RepoFsResponse::Bool(files.contains_key(&p))),
            RepoFsRequest::IsDir(dir) => Ok(RepoFsResponse::Bool(
                files.keys().any(|p| p.starts_with(&dir)),
            )),
            RepoFsRequest::WalkFiles { root, .. } => {
                let mut out: Vec<PathBuf> = files
                    .keys()
                    .filter(|p| p.starts_with(&root))
                    .cloned()
                    .collect();
                out.sort();
                Ok(RepoFsResponse::Paths(out))
            }
            other => Err(RepoToolError::Io(format!(
                "unexpected Fs request in stage1 fixture: {other:?}"
            ))),
        }
    }
}

#[derive(Clone, Default)]
struct NoopProc;

impl IoClient for NoopProc {
    type Request = RepoProcRequest;
    type Response = RepoProcResponse;
    type Error = RepoToolError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        Err(RepoToolError::Process(format!(
            "Stage-1 static guards must not spawn subprocesses: {request:?}"
        )))
    }
}

fn boot_memory_service(root: &Path, fs: FixtureFs) -> RepoToolsService<FixtureFs, NoopProc> {
    let config = RepoToolsConfig::for_repo_root(root);
    let group = register_repo_tools_with(config, fs, NoopProc).expect("effect-free register");
    let frozen = Registry::new()
        .register(group)
        .expect("register group")
        .freeze()
        .expect("freeze registry");
    let ((), factories) = frozen.into_factories();
    let provider = factories.service.into_singleton().expect("singleton");
    provider
        .acquire()
        .expect("acquire RepoToolsService")
        .clone()
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(4)
        .unwrap()
        .to_path_buf()
}

#[test]
fn hist_20261211_01_unwired_prepared_group_and_bridge_registrars_fail_and_wired_passes() {
    let root = PathBuf::from("/fixture-hist01");
    let fs = FixtureFs::default();

    fs.seed(
        root.join("src/rust/runtime/forge-work/Cargo.toml"),
        "[package]\nname = \"forge-work\"\nversion = \"0.1.0\"\n",
    );
    fs.seed(
        root.join("src/rust/runtime/forge-work/src/quarantine.rs"),
        r#"
pub const QUARANTINE_GROUP: &str = "forge.quarantine_precheck";

pub fn register_quarantine_precheck() -> PreparedGroup<()> {
    PreparedGroup::new(QUARANTINE_GROUP, &["quarantine.precheck"], &[], ())
}

pub fn quarantine_precheck_bridge() -> Bridge {
    Bridge::new(routes.freeze(), Admission)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_tested_in_unit_tests() {
        let _ = register_quarantine_precheck();
        let _ = quarantine_precheck_bridge();
    }
}
"#,
    );
    fs.seed(
        root.join("src/rust/infrastructure/forge-host/Cargo.toml"),
        "[package]\nname = \"forge-host\"\nversion = \"0.1.0\"\n[dependencies]\nforge-work = { path = \"../../runtime/forge-work\" }\n",
    );
    // Unwired production binary: does NOT boot QuarantinePrecheck.
    fs.seed(
        root.join("src/rust/infrastructure/forge-host/src/bin/forge-branch-guardian.rs"),
        "fn main() { println!(\"guardian started without quarantine\"); }\n",
    );

    let svc = boot_memory_service(&root, fs.clone());
    let bad = svc.check_reachability(None).expect("scan completes");
    assert!(!bad.is_ok(), "unwired HIST-01 fixture must fail");
    assert!(
        bad.findings.iter().any(|f| {
            f.code == "unwired_prepared_group_registrar"
                && f.subject.contains("register_quarantine_precheck")
        }),
        "expected unwired PreparedGroup finding, got: {:?}",
        bad.findings
    );
    assert!(
        bad.findings.iter().any(|f| {
            f.code == "unwired_bridge_registrar" && f.subject.contains("quarantine_precheck_bridge")
        }),
        "expected unwired Bridge finding, got: {:?}",
        bad.findings
    );

    // Now wire both into the production binary composition root -> must pass!
    fs.seed(
        root.join("src/rust/infrastructure/forge-host/src/bin/forge-branch-guardian.rs"),
        r#"
use forge_work::quarantine::{quarantine_precheck_bridge, register_quarantine_precheck};
fn main() {
    let _g = register_quarantine_precheck();
    let _b = quarantine_precheck_bridge();
}
"#,
    );
    let clean = svc.check_reachability(None).expect("scan completes");
    assert!(
        clean.is_ok(),
        "wired HIST-01 fixture must pass, got: {:?}",
        clean.findings
    );
}

#[test]
fn hist_20261211_03_test_only_dispatch_destination_and_jetstream_consumer_fail_and_wired_passes() {
    let root = PathBuf::from("/fixture-hist03-reach");
    let fs = FixtureFs::default();

    // Contract + chart dispatch destinations.
    fs.seed(
        root.join("src/rust/contracts/defect_dlq.yaml"),
        "routes:\n  - { kind: Claim, destination: defect.dlq.claim }\n",
    );
    fs.seed(
        root.join("src/resources/deploy/k8s/charts/forge-runtime/templates/probe.yaml"),
        "headers:\n  - \"Forge-Destination: defect.dlq.settle\"\n",
    );
    // JetStream consumer declaration.
    fs.seed(
        root.join("src/resources/deploy/k8s/charts/forge-jetstream/files/nats-server.conf"),
        "publish: [\"$JS.API.CONSUMER.MSG.NEXT.FORGE_DEFECTS.defect-dlq-consumer\"]\n",
    );
    fs.seed(
        root.join("src/rust/infrastructure/forge-host/Cargo.toml"),
        "[package]\nname = \"forge-host\"\nversion = \"0.1.0\"\n",
    );
    // Test-only callers inside #[cfg(test)] — must NOT satisfy Stage-1 reachability!
    fs.seed(
        root.join("src/rust/infrastructure/forge-host/src/bin/forge-coding-worker.rs"),
        r#"
fn main() {
    println!("coding worker running without DLQ wiring");
}

#[cfg(test)]
mod tests {
    fn test_only_consumer() {
        let _d1 = "defect.dlq.claim";
        let _d2 = "defect.dlq.settle";
        let _req = PullRequest {
            stream: "FORGE_DEFECTS",
            consumer: "defect-dlq-consumer".into(),
        };
    }
}
"#,
    );

    let svc = boot_memory_service(&root, fs.clone());
    let bad = svc.check_reachability(None).expect("scan completes");
    assert!(!bad.is_ok(), "test-only HIST-03 fixture must fail");
    assert!(
        bad.findings.iter().any(|f| {
            f.code == "unreachable_dispatch_destination" && f.subject == "defect.dlq.claim"
        }),
        "expected unreachable defect.dlq.claim, got: {:?}",
        bad.findings
    );
    assert!(
        bad.findings.iter().any(|f| {
            f.code == "unreachable_dispatch_destination" && f.subject == "defect.dlq.settle"
        }),
        "expected unreachable defect.dlq.settle, got: {:?}",
        bad.findings
    );
    assert!(
        bad.findings.iter().any(|f| {
            f.code == "unreachable_jetstream_consumer"
                && f.subject == "FORGE_DEFECTS/defect-dlq-consumer"
        }),
        "expected unreachable JetStream consumer, got: {:?}",
        bad.findings
    );

    // Wire real non-test production callers -> must pass!
    fs.seed(
        root.join("src/rust/infrastructure/forge-host/src/bin/forge-coding-worker.rs"),
        r#"
fn main() {
    let _d1 = "defect.dlq.claim";
    let _d2 = "defect.dlq.settle";
    let _req = PullRequest {
        stream: "FORGE_DEFECTS",
        consumer: "defect-dlq-consumer".into(),
    };
}
"#,
    );
    let clean = svc.check_reachability(None).expect("scan completes");
    assert!(
        clean.is_ok(),
        "wired HIST-03 fixture must pass, got: {:?}",
        clean.findings
    );
}

#[test]
fn boot_check_policy_enforces_required_entrypoints_and_rejects_stale_deferrals() {
    let root = PathBuf::from("/fixture-boot-policy");
    let fs = FixtureFs::default();

    fs.seed(
        root.join("src/rust/authoring/forge-repo-tools/resources/boot-check.yaml"),
        r#"
unit_packages: []
external_boot_packages: []
integration_suites: []
reachability:
  deferred_consumers:
    - stream: FORGE_DEFECTS
      consumer: defect-dlq-consumer
      owner_slice: Q22
      reason: "Already wired in fixture -> must fail as stale"
  deferred_registrars:
    - registrar: "runtime/forge-work/src/quarantine.rs::register_quarantine_precheck"
      owner_slice: Q22
      reason: "Already wired in fixture -> must fail as stale"
  required_production_entrypoints:
    - { kind: registrar, name: "runtime/forge-work/src/quarantine.rs::register_quarantine_precheck", caller_hint: "forge-branch-guardian" }
    - { kind: symbol, name: "MissingCriticalWorker", caller_hint: "forge-branch-guardian" }
"#,
    );
    fs.seed(
        root.join("src/resources/deploy/k8s/charts/forge-jetstream/files/nats-server.conf"),
        "publish: [\"$JS.API.CONSUMER.MSG.NEXT.FORGE_DEFECTS.defect-dlq-consumer\"]\n",
    );
    fs.seed(
        root.join("src/rust/runtime/forge-work/Cargo.toml"),
        "[package]\nname = \"forge-work\"\nversion = \"0.1.0\"\n",
    );
    fs.seed(
        root.join("src/rust/runtime/forge-work/src/quarantine.rs"),
        r#"
pub fn register_quarantine_precheck() -> PreparedGroup<()> {
    PreparedGroup::new("forge.quarantine", &["quarantine.precheck"], &[], ())
}
"#,
    );
    fs.seed(
        root.join("src/rust/infrastructure/forge-host/Cargo.toml"),
        "[package]\nname = \"forge-host\"\nversion = \"0.1.0\"\n[dependencies]\nforge-work = { path = \"../../runtime/forge-work\" }\n",
    );
    fs.seed(
        root.join("src/rust/infrastructure/forge-host/src/bin/forge-branch-guardian.rs"),
        r#"
use forge_work::quarantine::register_quarantine_precheck;
fn main() {
    let _g = register_quarantine_precheck();
    let _req = PullRequest {
        stream: "FORGE_DEFECTS",
        consumer: "defect-dlq-consumer".into(),
    };
}
"#,
    );

    let svc = boot_memory_service(&root, fs);
    let report = svc.check_reachability(None).expect("scan completes");
    assert!(
        !report.is_ok(),
        "stale deferrals and missing required symbol must fail"
    );
    for expected_code in [
        "stale_deferred_consumer",
        "stale_deferred_registrar",
        "missing_required_production_entrypoint",
    ] {
        assert!(
            report.findings.iter().any(|f| f.code == expected_code),
            "expected finding `{expected_code}`, got: {:?}",
            report.findings
        );
    }
}

#[test]
fn hist_20261211_03_credential_parity_catches_both_directions_and_clean_passes() {
    let root = PathBuf::from("/fixture-cred-parity");
    let fs = FixtureFs::default();

    fs.seed(
        root.join("src/rust/infrastructure/forge-host/Cargo.toml"),
        "[package]\nname = \"forge-host\"\nversion = \"0.1.0\"\n[[bin]]\nname = \"forge-runner\"\npath = \"src/bin/forge-runner.rs\"\n",
    );
    fs.seed(
        root.join("src/rust/infrastructure/forge-host/src/lib.rs"),
        "pub mod credentials;",
    );
    fs.seed(
        root.join("src/rust/infrastructure/forge-host/src/credentials.rs"),
        r#"
pub fn load_token(env: &HashMap<String, String>) -> Result<String, String> {
    let directory = env.get("CREDENTIALS_DIRECTORY").ok_or("missing")?;
    std::fs::read_to_string(format!("{directory}/runner.token")).map_err(|e| e.to_string())
}

pub fn load_coding_worker_token(env: &HashMap<String, String>) -> Result<String, String> {
    load_scoped_token(env, "coding-worker.token", &[])?.ok_or_else(|| "missing".into())
}

pub fn load_artifact_fetch_role_tokens(env: &HashMap<String, String>) -> Result<Vec<String>, String> {
    let _dir = env.get("CREDENTIALS_DIRECTORY").ok_or("missing")?;
    let role = "x".strip_prefix("mac-node-artifact-fetch.").and_then(|s| s.strip_suffix(".token"));
    Ok(role.map(str::to_owned).into_iter().collect())
}
"#,
    );
    fs.seed(
        root.join("src/rust/infrastructure/forge-host/src/bin/forge-runner.rs"),
        r#"
fn main() {
    let env = HashMap::new();
    let _ = load_token(&env);
    let _ = load_coding_worker_token(&env);
    let _ = load_artifact_fetch_role_tokens(&env);
}
"#,
    );

    let unit_path = root.join(
        "src/resources/deploy/mission-control/agent-runner/forge-agent-runner-dispatch.service",
    );

    // Direction 1 (Code -> Unit): missing `coding-worker.token` (HIST-03 403).
    fs.seed(
        &unit_path,
        "[Service]\nExecStart=/opt/homelab-forge/event-current/bin/forge-runner\nLoadCredential=runner.token:/etc/homelab-forge/agent-runner/token\n",
    );
    let svc = boot_memory_service(&root, fs.clone());
    let missing_rep = svc.check_credential_parity(None).expect("parity scan");
    assert!(!missing_rep.is_ok());
    assert!(
        missing_rep.findings.iter().any(|f| {
            f.code == "missing_load_credential" && f.credential == "coding-worker.token"
        }),
        "expected missing coding-worker.token, got: {:?}",
        missing_rep.findings
    );

    // Direction 2 (Unit -> Code): dead `forge.token` declared in unit that code never loads.
    fs.seed(
        &unit_path,
        "[Service]\nExecStart=/opt/homelab-forge/event-current/bin/forge-runner\nLoadCredential=runner.token:/etc/homelab-forge/agent-runner/token\nLoadCredential=coding-worker.token:/etc/homelab-forge/agent-runner/coding-worker.token\nLoadCredential=forge.token:/etc/homelab-forge/web/llama.token\n",
    );
    let unused_rep = svc.check_credential_parity(None).expect("parity scan");
    assert!(!unused_rep.is_ok());
    assert!(
        unused_rep
            .findings
            .iter()
            .any(|f| f.code == "unused_load_credential" && f.credential == "forge.token"),
        "expected unused forge.token, got: {:?}",
        unused_rep.findings
    );

    // Forbidden unbound fetch token + duplicate declaration.
    fs.seed(
        &unit_path,
        "[Service]\nExecStart=/opt/homelab-forge/event-current/bin/forge-runner\nLoadCredential=runner.token:/etc/a\nLoadCredential=runner.token:/etc/b\nLoadCredential=coding-worker.token:/etc/c\nLoadCredential=mac-node-artifact-fetch.token:/etc/d\n",
    );
    let bad_rep = svc.check_credential_parity(None).expect("parity scan");
    assert!(bad_rep
        .findings
        .iter()
        .any(|f| f.code == "duplicate_load_credential"));
    assert!(bad_rep
        .findings
        .iter()
        .any(|f| f.code == "forbidden_unbound_credential"));

    // Clean parity (including dynamic role-bound `mac-node-artifact-fetch.portal.token`).
    fs.seed(
        &unit_path,
        "[Service]\nExecStart=/opt/homelab-forge/event-current/bin/forge-runner\nLoadCredential=runner.token:/etc/homelab-forge/agent-runner/token\nLoadCredential=coding-worker.token:/etc/homelab-forge/agent-runner/coding-worker.token\nLoadCredential=mac-node-artifact-fetch.portal.token:/etc/homelab-forge/agent-runner/mac-node-artifact-fetch.portal.token\n",
    );
    let clean_rep = svc.check_credential_parity(None).expect("parity scan");
    assert!(
        clean_rep.is_ok(),
        "clean parity fixture must pass, got: {:?}",
        clean_rep.findings
    );
}

#[test]
fn credential_parity_counts_package_modules_and_rejects_nonproduction_loaders() {
    let root = PathBuf::from("/fixture-package-credentials");
    let fs = FixtureFs::default();
    let package = root.join("src/rust/fixture-service");
    fs.seed(
        package.join("Cargo.toml"),
        r#"
[package]
name = "fixture-service"
version = "0.1.0"
[lib]
path = "src/service.rs"
[[bin]]
name = "fixture-service"
path = "src/bin/service.rs"
[[bin]]
name = "other-service"
path = "src/bin/other.rs"
"#,
    );
    fs.seed(
        package.join("src/bin/service.rs"),
        "fn main() { fixture_service::broker::start(); }",
    );
    fs.seed(
        package.join("src/service.rs"),
        "#[path = \"broker/mod.rs\"] pub mod broker; #[cfg(test)] mod fixtures;",
    );
    fs.seed(
        package.join("src/broker/mod.rs"),
        "mod session; pub use session::start;",
    );
    let loader = |name: &str, credential: &str| {
        format!(
            r#"pub fn {name}() {{
                let dir = std::env::var_os("CREDENTIALS_DIRECTORY").unwrap();
                let _ = std::fs::read(std::path::Path::new(&dir).join("{credential}"));
            }}"#
        )
    };
    fs.seed(
        package.join("src/broker/session.rs"),
        r#"
pub fn start() {
    let dir = std::env::var_os("CREDENTIALS_DIRECTORY").unwrap();
    let path = std::path::Path::new(&dir);
    let _ = std::fs::read(path.join("broker.password"));
    #[cfg(test)]
    let _ = std::fs::read(path.join("test-statement.token"));
}
"#,
    );
    fs.seed(
        package.join("src/fixtures.rs"),
        &loader("start", "test-only.token"),
    );
    fs.seed(
        package.join("src/orphan.rs"),
        &loader("start", "orphan.token"),
    );
    fs.seed(
        package.join("src/bin/other.rs"),
        &loader("main", "sibling.token"),
    );
    let neighbor = package.join("nested/neighbor");
    fs.seed(
        neighbor.join("Cargo.toml"),
        "[package]\nname = \"neighbor\"\nversion = \"0.1.0\"",
    );
    fs.seed(
        neighbor.join("src/lib.rs"),
        &loader("start", "neighbor.token"),
    );

    let unit = root.join("src/resources/deploy/mission-control/fixture.service");
    fs.seed(
        &unit,
        "[Service]\nExecStart=/bin/fixture-service\nLoadCredential=broker.password:/run/fixture/password\n",
    );
    let svc = boot_memory_service(&root, fs.clone());
    let clean = svc.check_credential_parity(None).expect("parity scan");
    assert!(clean.is_ok(), "unexpected findings: {:?}", clean.findings);
    assert_eq!(clean.units[0].code_loaded_credentials, ["broker.password"]);

    fs.seed(
        &unit,
        concat!(
            "[Service]\nExecStart=/bin/fixture-service\n",
            "LoadCredential=broker.password:/run/fixture/password\n",
            "LoadCredential=test-only.token:/run/fixture/test\n",
            "LoadCredential=test-statement.token:/run/fixture/test-statement\n",
            "LoadCredential=orphan.token:/run/fixture/orphan\n",
            "LoadCredential=sibling.token:/run/fixture/sibling\n",
            "LoadCredential=neighbor.token:/run/fixture/neighbor\n",
        ),
    );
    let report = svc.check_credential_parity(None).expect("parity scan");
    let findings: Vec<_> = report
        .findings
        .iter()
        .map(|finding| (finding.code.as_str(), finding.credential.as_str()))
        .collect();
    assert_eq!(
        findings,
        [
            ("unused_load_credential", "test-only.token"),
            ("unused_load_credential", "test-statement.token"),
            ("unused_load_credential", "orphan.token"),
            ("unused_load_credential", "sibling.token"),
            ("unused_load_credential", "neighbor.token"),
        ],
    );
}

#[test]
fn requirement_contract_and_comprehension_manifest_validators_enforce_all_fields() {
    let root = PathBuf::from("/fixture-validators");
    let fs = FixtureFs::default();

    let req_md = root.join("docs/requirements/Q21.md");
    fs.seed(
        &req_md,
        r#"---
id: REQ-Q21-01
version: 1
statement: Enforce Stage-1 reachability, credential parity, and comprehension manifest validation.
touched_compartments:
  - authoring/forge-repo-tools
  - deploy/mission-control
production_entrypoints:
  - src/rust/authoring/forge-repo-tools/src/bin/forge-repo/main.rs
  - src/rust/authoring/forge-repo-tools/src/check_reachability/mod.rs
invariants:
  - Stage-1 guards execute with zero database and zero NATS connections.
  - Every declared systemd LoadCredential matches a non-test binary loader.
failure_behavior: Emit deterministic field-level findings and exit non-zero before merge.
scenario_obligations:
  - Unwired PreparedGroup registrar fails reachability guard (HIST-20261211-01).
  - Test-only DLQ consumer fails reachability guard (HIST-20261211-03).
---
# Body documentation
"#,
    );

    let bad_req = root.join("docs/requirements/bad.yaml");
    fs.seed(
        &bad_req,
        r#"
id: "bad id with spaces"
version: 0
statement: "TODO"
touched_compartments: []
production_entrypoints:
  - "tests/only_a_test.rs"
invariants:
  - "invariant a"
  - "invariant a"
"#,
    );

    let good_manifest = root.join("artifacts/comprehension_good.json");
    fs.seed(
        &good_manifest,
        r#"{
  "requirement_ids": ["REQ-Q21-01"],
  "interpreted_behavior": "Implement static Stage-1 reachability, credential parity, and manifest validators in forge-repo-tools.",
  "production_entrypoints_wired": [
    "src/rust/authoring/forge-repo-tools/src/bin/forge-repo/main.rs",
    "src/rust/authoring/forge-repo-tools/src/check_reachability/mod.rs"
  ],
  "invariants_preserved": [
    "Zero DB and zero NATS in Stage-1 guards."
  ],
  "out_of_scope_confirmed": [
    "branch_guardian/** and DLQ seam (Q22)",
    "workspace_sync and guardian consumer (Q13b)"
  ],
  "planned_evidence_by_stage": {
    "stage1": ["forge-repo-tools component and unit suites", "make check-reachability", "make check-credential-parity"],
    "stage2": "Host verifier runs Stage-1 guards on main before embedded PG/NATS sagas."
  }
}"#,
    );

    let bad_manifest = root.join("artifacts/comprehension_bad.json");
    fs.seed(
        &bad_manifest,
        r#"{
  "requirement_ids": [],
  "interpreted_behavior": "TBD",
  "production_entrypoints_wired": ["src/foo_test.rs"],
  "invariants_preserved": [],
  "planned_evidence_by_stage": {
    "stage99": "invented stage"
  }
}"#,
    );

    let svc = boot_memory_service(&root, fs);

    let ok_req = svc
        .validate_requirement_contract(&req_md)
        .expect("parse valid markdown requirement");
    assert_eq!(ok_req.kind, ContractKind::RequirementContract);
    assert!(ok_req.is_ok(), "unexpected errors: {:?}", ok_req.errors);

    let bad_req_rep = svc
        .validate_requirement_contract(&bad_req)
        .expect("parse invalid yaml requirement");
    assert!(!bad_req_rep.is_ok());
    let bad_codes: Vec<(&str, &str)> = bad_req_rep
        .errors
        .iter()
        .map(|e| (e.field.as_str(), e.code.as_str()))
        .collect();
    for expected in [
        ("id", "invalid_id"),
        ("version", "invalid_version"),
        ("statement", "placeholder_value"),
        ("touched_compartments", "empty_value"),
        ("production_entrypoints[0]", "test_only_entrypoint"),
        ("invariants[1]", "duplicate_entry"),
        ("failure_behavior", "missing_field"),
        ("scenario_obligations", "missing_field"),
    ] {
        assert!(
            bad_codes.contains(&expected),
            "missing expected error {expected:?} in {bad_codes:?}"
        );
    }

    let ok_manifest = svc
        .validate_comprehension_manifest(&good_manifest, Some(&req_md))
        .expect("parse valid manifest");
    assert_eq!(ok_manifest.kind, ContractKind::ComprehensionManifest);
    assert!(
        ok_manifest.is_ok(),
        "unexpected manifest errors: {:?}",
        ok_manifest.errors
    );

    let bad_manifest_rep = svc
        .validate_comprehension_manifest(&bad_manifest, None)
        .expect("parse invalid manifest");
    assert!(!bad_manifest_rep.is_ok());
    let m_codes: Vec<(&str, &str)> = bad_manifest_rep
        .errors
        .iter()
        .map(|e| (e.field.as_str(), e.code.as_str()))
        .collect();
    for expected in [
        ("requirement_ids", "empty_value"),
        ("interpreted_behavior", "placeholder_value"),
        ("production_entrypoints_wired[0]", "test_only_entrypoint"),
        ("invariants_preserved", "empty_value"),
        ("out_of_scope_confirmed", "missing_field"),
        ("planned_evidence_by_stage.stage99", "unknown_stage"),
        ("planned_evidence_by_stage", "missing_stage1_evidence"),
    ] {
        assert!(
            m_codes.contains(&expected),
            "missing expected manifest error {expected:?} in {m_codes:?}"
        );
    }
}

#[test]
fn real_repository_passes_both_stage1_guards_and_cli_rejects_vacuous_scans() {
    let root = repo_root();
    let group = register_repo_tools(RepoToolsConfig::for_repo_root(&root)).expect("register");
    let frozen = Registry::new()
        .register(group)
        .expect("stage")
        .freeze()
        .expect("freeze");
    let ((), factories) = frozen.into_factories();
    let provider = factories.service.into_singleton().expect("singleton");
    let svc = provider.acquire().expect("acquire");

    let reach = svc.check_reachability(None).expect("reachability scan");
    assert!(
        reach.is_ok(),
        "clean repository must pass check-reachability, got: {:?}",
        reach.findings
    );
    assert!(reach.production_binaries >= 20);
    assert!(reach.destinations_checked >= 20);
    assert!(reach.consumers_checked >= 20);
    assert!(reach.registrars_checked >= 50);

    let parity = svc
        .check_credential_parity(None)
        .expect("credential parity scan");
    assert!(
        parity.is_ok(),
        "clean repository must pass check-credential-parity, got: {:?}",
        parity.findings
    );
    assert!(parity.units_scanned >= 10);
    assert!(!parity.units.is_empty());

    // Exercise the compiled `forge-repo` CLI binary for help, bad flags, and vacuous scan refusal.
    let bin = env!("CARGO_BIN_EXE_forge-repo");
    for subcmd in [
        "check-reachability",
        "check-credential-parity",
        "validate-requirement",
        "validate-comprehension",
    ] {
        let out = Command::new(bin).args([subcmd, "--help"]).output().unwrap();
        assert_eq!(out.status.code(), Some(0), "{subcmd} --help failed");
        assert!(String::from_utf8_lossy(&out.stdout).contains("usage: forge-repo"));

        let bad = Command::new(bin)
            .args([subcmd, "--bogus"])
            .output()
            .unwrap();
        assert_eq!(bad.status.code(), Some(2), "{subcmd} --bogus must exit 2");
    }

    let empty = std::env::temp_dir().join(format!("forge-q21-empty-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&empty);
    std::fs::create_dir_all(&empty).unwrap();
    for subcmd in ["check-reachability", "check-credential-parity"] {
        let out = Command::new(bin)
            .args([subcmd, "--root", empty.to_str().unwrap()])
            .output()
            .unwrap();
        assert_ne!(out.status.code(), Some(0), "{subcmd} passed vacuously");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("vacuous scan"),
            "{subcmd} missing vacuous scan error: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // Exercise validate-requirement and validate-comprehension end-to-end via the CLI.
    let good_req = empty.join("req.yaml");
    std::fs::write(
        &good_req,
        "id: REQ-CLI-01\nversion: 1\nstatement: CLI smoke check\ntouched_compartments:\n  - authoring/forge-repo-tools\nproduction_entrypoints:\n  - src/bin/forge-repo/main.rs\ninvariants:\n  - Zero DB in Stage 1\nfailure_behavior: Exit non-zero on invalid field\nscenario_obligations:\n  - Valid requirement exits 0\n",
    )
    .unwrap();
    let bad_req = empty.join("bad_req.yaml");
    std::fs::write(&bad_req, "id: \"bad id\"\nversion: 0\n").unwrap();
    let good_manifest = empty.join("manifest.json");
    std::fs::write(
        &good_manifest,
        r#"{"requirement_ids":["REQ-CLI-01"],"interpreted_behavior":"Validate contracts","production_entrypoints_wired":["src/bin/forge-repo/main.rs"],"invariants_preserved":["Zero DB in Stage 1"],"out_of_scope_confirmed":["migrations"],"planned_evidence_by_stage":{"stage1":["forge-repo-tools tests"]}}"#,
    )
    .unwrap();
    let bad_manifest = empty.join("bad_manifest.json");
    std::fs::write(&bad_manifest, r#"{"requirement_ids":[]}"#).unwrap();

    let ok_req_cli = Command::new(bin)
        .args([
            "validate-requirement",
            good_req.to_str().unwrap(),
            "--format",
            "json",
        ])
        .output()
        .unwrap();
    assert_eq!(ok_req_cli.status.code(), Some(0));
    let ok_req_json: serde_json::Value = serde_json::from_slice(&ok_req_cli.stdout).unwrap();
    assert_eq!(ok_req_json["valid"], true);

    let bad_req_cli = Command::new(bin)
        .args([
            "validate-requirement",
            bad_req.to_str().unwrap(),
            "--format",
            "json",
        ])
        .output()
        .unwrap();
    assert_eq!(bad_req_cli.status.code(), Some(1));
    let bad_req_json: serde_json::Value = serde_json::from_slice(&bad_req_cli.stdout).unwrap();
    assert_eq!(bad_req_json["valid"], false);
    assert!(!bad_req_json["errors"].as_array().unwrap().is_empty());

    let ok_man_cli = Command::new(bin)
        .args([
            "validate-comprehension",
            good_manifest.to_str().unwrap(),
            "--contract",
            good_req.to_str().unwrap(),
            "--format",
            "json",
        ])
        .output()
        .unwrap();
    assert_eq!(ok_man_cli.status.code(), Some(0));
    let ok_man_json: serde_json::Value = serde_json::from_slice(&ok_man_cli.stdout).unwrap();
    assert_eq!(ok_man_json["valid"], true);

    let bad_man_cli = Command::new(bin)
        .args([
            "validate-comprehension",
            bad_manifest.to_str().unwrap(),
            "--format",
            "json",
        ])
        .output()
        .unwrap();
    assert_eq!(bad_man_cli.status.code(), Some(1));
    let bad_man_json: serde_json::Value = serde_json::from_slice(&bad_man_cli.stdout).unwrap();
    assert_eq!(bad_man_json["valid"], false);
    assert!(!bad_man_json["errors"].as_array().unwrap().is_empty());

    let _ = std::fs::remove_dir_all(&empty);
}
