use super::*;
use forge_clients::fs::{FsService, MemoryFsClient};
use std::collections::VecDeque;
use std::sync::Mutex;

const SNAPSHOT: &str = "/mnt/data/forge-homelab/postgres-k3s-migration-20261202/snapshot-1";
const ROLES: &[u8] = b"CREATE ROLE \"postgres\";\nALTER ROLE \"postgres\" WITH LOGIN;\nCREATE ROLE \"forge_agent\";\nALTER ROLE \"forge_agent\" WITH LOGIN;\n\n";
const DUMP: &[u8] = b"PGDMP fixture owned bytes";
const COUNTS: &[u8] = b"forge_agent.coding_tasks|3\nforge_agent.coding_events|5\n";
const TARGET_PREFIX: &str =
    "\\set QUIET 1\n\\pset format unaligned\n\\pset tuples_only on\n\\pset fieldsep '|'\n";

type Step = (K3sRequest, K3sResponse);

struct Port(Mutex<VecDeque<Step>>);

impl Port {
    fn new(steps: Vec<Step>) -> Self {
        Self(Mutex::new(steps.into()))
    }
    fn drained(self) {
        assert!(
            self.0.into_inner().unwrap().is_empty(),
            "planned steps were skipped"
        );
    }
}
impl IoClient for Port {
    type Request = K3sRequest;
    type Response = K3sResponse;
    type Error = K8sError;

    fn execute(&self, actual: K3sRequest) -> Result<K3sResponse> {
        let (expected, result) = self
            .0
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected migration request");
        assert_eq!(actual, expected);
        Ok(result)
    }
}

fn source(database: &str, sql: &str) -> K3sRequest {
    K3sRequest::HostPostgresQuery {
        database: database.into(),
        sql: sql.as_bytes().into(),
    }
}

fn target(database: &str, sql: &str, prefix: &str) -> K3sRequest {
    K3sRequest::PostgresSchema {
        pod: "postgres16-0".into(),
        database: database.into(),
        sql: format!("{prefix}{sql}").into_bytes(),
        budget: crate::port::PostgresSchemaBudget::Mutate,
    }
}

fn ok(request: K3sRequest, stdout: &[u8]) -> Step {
    (
        request,
        K3sResponse {
            exit_code: 0,
            stdout: stdout.into(),
            stderr: String::new(),
        },
    )
}

fn rejected(request: K3sRequest) -> Step {
    (
        request,
        K3sResponse {
            exit_code: 2,
            stdout: Vec::new(),
            stderr: "fixture private row detail".into(),
        },
    )
}

fn filesystem() -> FsService {
    let fs = MemoryFsClient::new();
    fs.seed_file(Path::new(BACKUP_ROOT).join("fixture-root"), b"");
    FsService::from_io(fs)
}

fn capture(roles: &[u8], archive: &[u8]) -> Vec<Step> {
    vec![
        ok(K3sRequest::Hostname, b"mission-control\n"),
        ok(source("postgres", SOURCE_IDLE), b"1\n"),
        ok(K3sRequest::HostPostgresDump { globals: true }, roles),
        ok(K3sRequest::HostPostgresDump { globals: false }, archive),
    ]
}

fn captured_inventory(roles: &[u8]) -> Vec<Step> {
    let mut steps = capture(roles, DUMP);
    steps.extend([
        ok(source("forge_agent", INVENTORY), COUNTS),
        ok(source("postgres", SOURCE_IDLE), b"1\n"),
    ]);
    steps
}

fn full_migration(target_counts: &[u8]) -> Vec<Step> {
    let mut steps = captured_inventory(ROLES);
    let role_restore = concat!(
        "BEGIN;\n",
        "DO $forge$ BEGIN CREATE ROLE \"forge_agent\"; EXCEPTION WHEN duplicate_object THEN NULL; END $forge$;\n",
        "ALTER ROLE \"forge_agent\" WITH LOGIN;\n\n",
        "COMMIT;\n"
    );
    steps.extend([
        ok(target("forge_agent", TARGET_REHEARSAL, TARGET_PREFIX), b""),
        ok(target("postgres", role_restore, TARGET_PREFIX), b""),
        ok(
            target(
                "postgres",
                "ALTER DATABASE forge_agent RENAME TO forge_agent_rehearsal;\n",
                TARGET_PREFIX,
            ),
            b"",
        ),
        ok(K3sRequest::RestoreHostPostgresArchive(DUMP.into()), b""),
        ok(
            target("forge_agent", INVENTORY, TARGET_PREFIX),
            target_counts,
        ),
    ]);
    steps
}

#[test]
fn migration_preserves_the_rehearsal_and_returns_a_complete_inventory_receipt() {
    let fs = filesystem();
    let port = Port::new(full_migration(COUNTS));
    let snapshot = migrate(&fs, &port).unwrap();
    assert_eq!(snapshot, PathBuf::from(SNAPSHOT));
    for (name, expected) in [
        ("roles.sql", ROLES),
        ("forge_agent.dump", DUMP),
        ("source-inventory.txt", COUNTS),
        ("target-inventory.txt", COUNTS),
    ] {
        assert_eq!(fs.read_bytes(snapshot.join(name)).unwrap(), expected);
    }
    port.drained();
}

#[test]
fn migration_keeps_inventory_evidence_when_verification_detects_drift() {
    let fs = filesystem();
    let observed = b"forge_agent.coding_tasks|3\nforge_agent.coding_events|4\n";
    let port = Port::new(full_migration(observed));
    assert_eq!(
        migrate(&fs, &port),
        Err(K8sError::Validation(
            "source and K3s table counts differ".into()
        ))
    );
    let snapshot = Path::new(SNAPSHOT);
    assert_eq!(
        fs.read_bytes(snapshot.join("source-inventory.txt"))
            .unwrap(),
        COUNTS
    );
    assert_eq!(
        fs.read_bytes(snapshot.join("target-inventory.txt"))
            .unwrap(),
        observed
    );
    port.drained();
}

#[test]
fn bad_or_incomplete_dumps_never_reach_the_target() {
    for (roles, archive) in [
        (b"incomplete".as_slice(), DUMP),
        (ROLES, b"wrong-format".as_slice()),
    ] {
        let fs = filesystem();
        let port = Port::new(capture(roles, archive));
        assert_eq!(
            migrate(&fs, &port),
            Err(K8sError::Validation("incomplete PostgreSQL dump".into()))
        );
        assert!(!fs
            .exists(Path::new(SNAPSHOT).join("forge_agent.dump"))
            .unwrap());
        port.drained();
    }
    let fs = filesystem();
    let mut steps = captured_inventory(b"CREATE ROLE \"unexpected-role\";\n\n");
    steps.push(ok(
        target("forge_agent", TARGET_REHEARSAL, TARGET_PREFIX),
        b"",
    ));
    let port = Port::new(steps);
    assert_eq!(
        migrate(&fs, &port),
        Err(K8sError::Validation("unexpected host role name".into()))
    );
    assert!(!fs
        .exists(Path::new(SNAPSHOT).join("target-inventory.txt"))
        .unwrap());
    port.drained();
}

#[test]
fn active_source_and_nonempty_target_are_rejected_with_redacted_errors() {
    let fs = filesystem();
    let port = Port::new(vec![
        ok(K3sRequest::Hostname, b"mission-control"),
        rejected(source("postgres", SOURCE_IDLE)),
    ]);
    let redacted = |operation: &str| K8sError::CommandFailed {
        command: operation.into(),
        exit_code: 2,
        stderr: "PostgreSQL rejected the request".into(),
    };
    assert_eq!(migrate(&fs, &port), Err(redacted("query host PostgreSQL")));
    assert!(!fs.exists(SNAPSHOT.into()).unwrap());
    port.drained();

    let mut steps = captured_inventory(ROLES);
    steps.push(rejected(target(
        "forge_agent",
        TARGET_REHEARSAL,
        TARGET_PREFIX,
    )));
    let port = Port::new(steps);
    assert_eq!(
        migrate(&fs, &port),
        Err(redacted("verify target rehearsal"))
    );
    assert_eq!(
        fs.read_bytes(Path::new(SNAPSHOT).join("forge_agent.dump"))
            .unwrap(),
        DUMP
    );
    port.drained();
}

#[test]
fn source_fence_requires_the_right_host_matching_counts_and_quiescence() {
    let port = Port::new(vec![ok(K3sRequest::Hostname, b"wrong-host")]);
    assert_eq!(
        fence_source(&port),
        Err(K8sError::Validation(
            "cutover requires Mission Control".into()
        ))
    );
    port.drained();
    for counts in [COUNTS, b"forge_agent.coding_tasks|4\n", b""] {
        let mut steps = vec![
            ok(K3sRequest::Hostname, b"mission-control"),
            ok(source("forge_agent", INVENTORY), COUNTS),
            ok(
                target(
                    "forge_agent",
                    INVENTORY,
                    "\\set QUIET 1\n\\pset format unaligned\n\\pset tuples_only on\n",
                ),
                counts,
            ),
        ];
        let expected = if counts == COUNTS {
            steps.extend([
                ok(source("postgres", SOURCE_IDLE), b"1"),
                ok(K3sRequest::FenceHostPostgresSource, b""),
            ]);
            Ok(())
        } else {
            Err(K8sError::Validation(
                "live source and K3s inventories differ".into(),
            ))
        };
        let port = Port::new(steps);
        assert_eq!(fence_source(&port), expected);
        port.drained();
    }
}

const CLAIM_UID: &str = "8e0db529-637a-4cf7-a453-e04230232b58";

fn kubectl_get(resource: &str, namespace: Option<&str>, value: serde_json::Value) -> Step {
    ok(
        K3sRequest::KubectlGet {
            resource: resource.into(),
            namespace: namespace.map(str::to_owned),
            all_namespaces: false,
            selector: None,
            output: Some(crate::port::KubectlOutput::Json),
        },
        value.to_string().as_bytes(),
    )
}

fn claim() -> serde_json::Value {
    serde_json::json!({"metadata":{
        "uid":CLAIM_UID,"resourceVersion":"108","name":"postgres-manager","annotations":{
            "helm.sh/resource-policy":"keep","meta.helm.sh/release-name":"postgres-manager",
            "meta.helm.sh/release-namespace":"database"
        }
    },"spec":{"volumeName":format!("pvc-{CLAIM_UID}")}})
}

fn volume(phase: &str) -> serde_json::Value {
    serde_json::json!({
        "metadata":{"uid":"fixture-volume","resourceVersion":"109"},
        "spec":{"persistentVolumeReclaimPolicy":"Retain","claimRef":{
            "uid":CLAIM_UID,"name":"postgres-manager","namespace":"database"
        }},
        "status":{"phase":phase}
    })
}

#[test]
fn manager_cleanup_checks_exact_uid_and_resource_version_for_each_lifecycle_stage() {
    use serde_json::json;
    for (claims, phase, uid, version, volume_claim) in [
        (json!([claim()]), "Bound", CLAIM_UID, "108", None),
        (
            json!([]),
            "Released",
            "fixture-volume",
            "109",
            Some(CLAIM_UID.into()),
        ),
    ] {
        let port = Port::new(vec![
            kubectl_get("pvc", Some("database"), json!({"items":claims})),
            kubectl_get("pods", Some("database"), json!({"items":[]})),
            kubectl_get(&format!("pv/pvc-{CLAIM_UID}"), None, volume(phase)),
            ok(
                K3sRequest::DeletePostgresManagerDraft {
                    uid: uid.into(),
                    resource_version: version.into(),
                    volume_claim_uid: volume_claim,
                },
                b"",
            ),
        ]);
        crate::manager_draft::cleanup(&port, CLAIM_UID).unwrap();
        port.drained();
    }
}

#[test]
fn manager_cleanup_refuses_mounted_mismatched_or_unreleased_storage() {
    use serde_json::json;
    let mut wrong_claim = claim();
    wrong_claim["metadata"]["uid"] = json!("wrong-claim");
    let port = Port::new(vec![kubectl_get(
        "pvc",
        Some("database"),
        json!({"items":[wrong_claim]}),
    )]);
    assert_eq!(
        crate::manager_draft::cleanup(&port, CLAIM_UID),
        Err(K8sError::Validation(
            "unexpected PostgreSQL manager draft claim identity".into()
        ))
    );
    port.drained();

    let port = Port::new(vec![
        kubectl_get("pvc", Some("database"), json!({"items":[claim()]})),
        kubectl_get(
            "pods",
            Some("database"),
            json!({"items":[{
                "spec":{"volumes":[{"persistentVolumeClaim":{"claimName":"postgres-manager"}}]}
            }]}),
        ),
    ]);
    assert_eq!(
        crate::manager_draft::cleanup(&port, CLAIM_UID),
        Err(K8sError::Validation(
            "the PostgreSQL manager claim is mounted by a pod".into()
        ))
    );
    port.drained();

    let mut wrong_volume = volume("Released");
    wrong_volume["spec"]["persistentVolumeReclaimPolicy"] = json!("Delete");
    for (observed, expected) in [
        (
            volume("Bound"),
            K8sError::NotReady("manager draft volume has not been released".into()),
        ),
        (
            wrong_volume,
            K8sError::Validation("manager draft volume is outside the retained claim".into()),
        ),
    ] {
        let port = Port::new(vec![
            kubectl_get("pvc", Some("database"), json!({"items":[]})),
            kubectl_get("pods", Some("database"), json!({"items":[]})),
            kubectl_get(&format!("pv/pvc-{CLAIM_UID}"), None, observed),
        ]);
        assert_eq!(
            crate::manager_draft::cleanup(&port, CLAIM_UID),
            Err(expected)
        );
        port.drained();
    }
}
