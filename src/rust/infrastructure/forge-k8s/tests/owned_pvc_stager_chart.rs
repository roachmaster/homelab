//! Static and real-Helm contract tests for Release PVC sub-slice B:
//! - Per-service `forge-<role>-owned` PVCs for all 7 consuming services
//!   (`portal`, `mcp`, `source-agent`, `ci`, `pg-proxy`, `event-relay`, `branch-guardian`).
//! - Read-only `database` PV/PVC projection + `ValidatingAdmissionPolicy` for `forge-pg-proxy`.
//! - `release-stager` sidecar container with `automountServiceAccountToken: false` and
//!   `localhost/forge-base:latest` across Mission Control and `database` roles.

use forge_clients::process::{boot::Config as ProcessConfig, ProcessService, SystemProcessClient};
use forge_core::task::Task;
use forge_k8s::{
    config::K8sConfig,
    helm::{
        parse::parse_rendered_documents,
        tasks::{HelmTemplateInput, HelmTemplateTask},
    },
    port::CliHelmClient,
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
    sync::Arc,
};

const OWNED_CLAIMS_TEMPLATE: &str = include_str!(
    "../../../../resources/deploy/k8s/charts/forge-runtime/templates/owned-release-claims.yaml"
);
const RUNTIME_TEMPLATE: &str =
    include_str!("../../../../resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml");
const OWNED_OVERLAY: &str = include_str!(
    "../../../../resources/deploy/k8s/environments/mission-control/forge-owned-release-claims.yaml"
);

fn repo_root() -> PathBuf {
    let raw = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    fs::canonicalize(&raw).expect("canonicalize repo root")
}

#[test]
fn owned_pvc_and_stager_templates_declare_all_seven_services_and_zero_hardcoded_shas() {
    for role in [
        "portal",
        "mcp",
        "source-agent",
        "ci",
        "pg-proxy",
        "event-relay",
        "branch-guardian",
    ] {
        assert!(
            OWNED_CLAIMS_TEMPLATE.contains(role),
            "owned-release-claims template missing role {role}"
        );
    }
    for required in [
        "forge-global-release-readonly-projection",
        "ValidatingAdmissionPolicy",
        "ValidatingAdmissionPolicyBinding",
        "accessModes: [ReadOnlyMany]",
        "helm.sh/resource-policy: keep",
    ] {
        assert!(
            OWNED_CLAIMS_TEMPLATE.contains(required),
            "owned-release-claims template missing {required}"
        );
    }
    for required in [
        "name: release-stager",
        "command: [\"/run/forge-stager/forge-service-stager\"]",
        "automountServiceAccountToken: false",
        "FORGE_STAGER_DISPATCH_TOKEN",
        "FORGE_STAGER_SOURCE_MODE",
    ] {
        assert!(
            RUNTIME_TEMPLATE.contains(required),
            "runtime.yaml missing {required}"
        );
    }
    assert!(OWNED_OVERLAY.contains("localhost/forge-base:latest"));
    assert!(!OWNED_OVERLAY.contains("@sha256:"));
    assert!(OWNED_OVERLAY.contains("manageOwnedClaims: true"));
    assert!(OWNED_OVERLAY.contains("enabled: true"));
}

fn render_docs(render: &HelmTemplateTask<CliHelmClient>, input: HelmTemplateInput) -> Vec<Value> {
    let out = render
        .run(input)
        .expect("helm template render must succeed");
    parse_rendered_documents(&out.manifest_yaml)
        .expect("parse rendered YAML")
        .into_iter()
        .map(|doc| serde_json::to_value(doc).unwrap())
        .collect()
}

#[test]
#[ignore = "requires helm binary installed on host"]
fn helm_renders_seven_owned_pvcs_database_ro_projection_and_stager_sidecars() {
    let k8s_root = repo_root().join("src/resources/deploy/k8s");
    let mut helm = K8sConfig::default().helm;
    helm.chart_root = k8s_root.join("charts");
    let process = Arc::new(ProcessService::from_io(SystemProcessClient::new(
        ProcessConfig::default(),
    )));
    let render = HelmTemplateTask::new(helm.clone(), CliHelmClient::new(helm, process));
    let env_dir = k8s_root.join("environments/mission-control");

    // 1. Render all 7 forge-<role>-owned PVCs + database RO PV projection + VAP.
    let docs = render_docs(
        &render,
        HelmTemplateInput {
            release: "forge-owned-release-claims".into(),
            namespace: "cicd".into(),
            chart_dir: "forge-runtime".into(),
            values_files: vec![env_dir.join("forge-owned-release-claims.yaml")],
            set_values: BTreeMap::new(),
            set_string_values: BTreeMap::new(),
        },
    );

    let expected_claims: BTreeSet<(&str, &str)> = [
        ("forge-portal-owned", "mission-control"),
        ("forge-mcp-owned", "mission-control"),
        ("forge-source-agent-owned", "mission-control"),
        ("forge-ci-owned", "cicd"),
        ("forge-pg-proxy-owned", "database"),
        ("forge-event-relay-owned", "cicd"),
        ("forge-branch-guardian-owned", "cicd"),
    ]
    .into_iter()
    .collect();

    let mut seen_owned = BTreeSet::new();
    for pvc in docs.iter().filter(|d| {
        d["kind"] == "PersistentVolumeClaim"
            && d["metadata"]["name"]
                .as_str()
                .is_some_and(|n| n.ends_with("-owned"))
    }) {
        let name = pvc["metadata"]["name"].as_str().unwrap().to_string();
        let ns = pvc["metadata"]["namespace"].as_str().unwrap().to_string();
        assert_eq!(pvc["spec"]["storageClassName"], "forge-workspace-local");
        assert_eq!(
            pvc["spec"]["accessModes"],
            serde_json::json!(["ReadWriteOnce"])
        );
        assert_eq!(
            pvc["metadata"]["annotations"]["helm.sh/resource-policy"],
            "keep"
        );
        seen_owned.insert((name, ns));
    }
    assert_eq!(
        seen_owned
            .iter()
            .map(|(n, ns)| (n.as_str(), ns.as_str()))
            .collect::<BTreeSet<_>>(),
        expected_claims
    );

    // 2. Verify database RO PV projection + PVC + ValidatingAdmissionPolicy.
    let pv = docs
        .iter()
        .find(|d| {
            d["kind"] == "PersistentVolume"
                && d["metadata"]["name"] == "forge-database-global-release-ro"
        })
        .expect("missing database RO PersistentVolume projection");
    assert_eq!(
        pv["spec"]["accessModes"],
        serde_json::json!(["ReadOnlyMany"])
    );
    assert_eq!(pv["spec"]["persistentVolumeReclaimPolicy"], "Retain");
    assert_eq!(pv["spec"]["claimRef"]["namespace"], "database");
    assert_eq!(pv["spec"]["claimRef"]["name"], "forge-release-binaries-ro");
    assert_eq!(
        pv["spec"]["nodeAffinity"]["required"]["nodeSelectorTerms"][0]["matchExpressions"][0]
            ["values"],
        serde_json::json!(["mission-control"])
    );

    let ro_pvc = docs
        .iter()
        .find(|d| {
            d["kind"] == "PersistentVolumeClaim"
                && d["metadata"]["name"] == "forge-release-binaries-ro"
        })
        .expect("missing database RO PVC");
    assert_eq!(ro_pvc["metadata"]["namespace"], "database");
    assert_eq!(
        ro_pvc["spec"]["volumeName"],
        "forge-database-global-release-ro"
    );
    assert_eq!(
        ro_pvc["spec"]["accessModes"],
        serde_json::json!(["ReadOnlyMany"])
    );

    let vap = docs
        .iter()
        .find(|d| {
            d["kind"] == "ValidatingAdmissionPolicy"
                && d["metadata"]["name"] == "forge-global-release-readonly-projection"
        })
        .expect("missing global release readOnly ValidatingAdmissionPolicy");
    assert_eq!(vap["spec"]["failurePolicy"], "Fail");
    assert!(docs.iter().any(|d| {
        d["kind"] == "ValidatingAdmissionPolicyBinding"
            && d["metadata"]["name"] == "forge-global-release-readonly-projection"
    }));

    // 3. Render release-stager sidecar on portal (mission-control) and pg-proxy (database).
    for (release, namespace, env_file, expected_owned_claim, expected_global_claim, expects_web) in [
        (
            "forge-portal",
            "mission-control",
            "forge-portal.yaml",
            "forge-portal-owned",
            "forge-release-binaries",
            true,
        ),
        (
            "forge-pg-proxy",
            "database",
            "forge-pg-proxy.yaml",
            "forge-pg-proxy-owned",
            "forge-release-binaries-ro",
            false,
        ),
    ] {
        let rendered = render_docs(
            &render,
            HelmTemplateInput {
                release: release.into(),
                namespace: namespace.into(),
                chart_dir: "forge-runtime".into(),
                values_files: vec![env_dir.join(env_file)],
                set_values: BTreeMap::from([("ownedRelease.stager.enabled".into(), "true".into())]),
                set_string_values: BTreeMap::from([
                    (
                        "ownedRelease.stager.dispatchOrigin".into(),
                        "https://runner.mission-control.internal".into(),
                    ),
                    (
                        "ownedRelease.stager.dispatchSecret".into(),
                        "forge-service-stager-dispatch".into(),
                    ),
                    (
                        "ownedRelease.stager.natsSecret".into(),
                        format!(
                            "forge-jetstream-release-{}",
                            release.strip_prefix("forge-").unwrap()
                        ),
                    ),
                ]),
            },
        );
        let deploy = rendered
            .iter()
            .find(|d| d["kind"] == "Deployment")
            .expect("missing Deployment");
        let pod = &deploy["spec"]["template"]["spec"];
        assert_eq!(pod["automountServiceAccountToken"], false);

        let stager = pod["containers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "release-stager")
            .expect("missing release-stager sidecar");
        assert_eq!(stager["image"], "localhost/forge-base:latest");
        assert_eq!(stager["imagePullPolicy"], "Never");
        assert_eq!(stager["securityContext"]["readOnlyRootFilesystem"], true);
        assert_eq!(stager["securityContext"]["allowPrivilegeEscalation"], false);

        let mounts = stager["volumeMounts"].as_array().unwrap();
        let owned_mount = mounts
            .iter()
            .find(|m| m["name"] == "owned-release")
            .unwrap();
        assert_eq!(owned_mount["mountPath"], "/owned");
        assert!(owned_mount.get("readOnly").is_none());

        let global_mount = mounts
            .iter()
            .find(|m| m["name"] == "global-release")
            .unwrap();
        assert_eq!(global_mount["mountPath"], "/global-release");
        assert_eq!(global_mount["readOnly"], true);

        assert_eq!(
            mounts
                .iter()
                .any(|m| m["name"] == "global-release-web" && m["readOnly"] == true),
            expects_web
        );

        let volumes = pod["volumes"].as_array().unwrap();
        let owned_vol = volumes
            .iter()
            .find(|v| v["name"] == "owned-release")
            .unwrap();
        assert_eq!(
            owned_vol["persistentVolumeClaim"]["claimName"],
            expected_owned_claim
        );
        let global_vol = volumes
            .iter()
            .find(|v| v["name"] == "global-release")
            .unwrap();
        assert_eq!(
            global_vol["persistentVolumeClaim"]["claimName"],
            expected_global_claim
        );
        assert_eq!(global_vol["persistentVolumeClaim"]["readOnly"], true);
    }

    // 4. Reject non-HTTPS dispatchOrigin on stager sidecar.
    assert!(render
        .run(HelmTemplateInput {
            release: "forge-pg-proxy".into(),
            namespace: "database".into(),
            chart_dir: "forge-runtime".into(),
            values_files: vec![env_dir.join("forge-pg-proxy.yaml")],
            set_values: BTreeMap::from([("ownedRelease.stager.enabled".into(), "true".into())]),
            set_string_values: BTreeMap::from([
                (
                    "ownedRelease.stager.dispatchOrigin".into(),
                    "http://insecure.example".into(),
                ),
                (
                    "ownedRelease.stager.dispatchSecret".into(),
                    "forge-service-stager-dispatch".into(),
                ),
                (
                    "ownedRelease.stager.natsSecret".into(),
                    "forge-jetstream-release-pg-proxy".into(),
                ),
            ]),
        })
        .is_err());
}
