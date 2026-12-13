//! Static and real-Helm contract tests for Release PVC sub-slice B:
//! - Per-service `forge-<role>-owned` PVCs for all 7 consuming services
//!   (`portal`, `mcp`, `source-agent`, `ci`, `pg-proxy`, `event-relay`, `branch-guardian`).
//! - Read-only `database` PV/PVC projection + `ValidatingAdmissionPolicy` for `forge-pg-proxy`.
//! - `release-stager` sidecar container with `automountServiceAccountToken: false`,
//!   `localhost/forge-base:latest`, and manifest-digest verification before install across
//!   all seven owned-PVC roles (including `branch-guardian`).
//! - Broker ACL (`forge.orchestrator.restart.>` on `publisher`) and 7-consumer stream reconciliation.

use forge_clients::process::{
    boot::Config as ProcessConfig, EnvPolicy, ProcessOps, ProcessRequest, ProcessService,
    StdinPolicy, StdioPolicy, SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use forge_core::task::Task;
use forge_k8s::{
    config::K8sConfig,
    helm::{
        parse::parse_rendered_documents,
        tasks::{HelmTemplateInput, HelmTemplateTask},
    },
    port::CliHelmClient,
    runtime_release::distribution::sha256_bytes,
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

const OWNED_CLAIMS_TEMPLATE: &str = include_str!(
    "../../../../resources/deploy/k8s/charts/forge-runtime/templates/owned-release-claims.yaml"
);
const RUNTIME_TEMPLATE: &str =
    include_str!("../../../../resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml");
const HELPERS_TEMPLATE: &str =
    include_str!("../../../../resources/deploy/k8s/charts/forge-runtime/templates/_helpers.tpl");
const ROLE_READINESS: &str =
    include_str!("../../../../resources/deploy/k8s/charts/forge-runtime/files/role-readiness.yaml");
const OWNED_OVERLAY: &str = include_str!(
    "../../../../resources/deploy/k8s/environments/mission-control/forge-owned-release-claims.yaml"
);
const NATS_CONF: &str =
    include_str!("../../../../resources/deploy/k8s/charts/forge-jetstream/files/nats-server.conf");
const JETSTREAM_STREAMS: &str = include_str!(
    "../../../../resources/deploy/k8s/environments/mission-control/forge-jetstream-streams.yaml"
);
const RUNNER_UNIT: &str = include_str!(
    "../../../../resources/deploy/mission-control/agent-runner/forge-agent-runner.service"
);
const RUNNER_DISPATCH_UNIT: &str = include_str!(
    "../../../../resources/deploy/mission-control/agent-runner/forge-agent-runner-dispatch.service"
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
        "github-observer",
    ] {
        assert!(
            OWNED_CLAIMS_TEMPLATE.contains(role),
            "owned-release-claims template missing role {role}"
        );
        assert!(
            HELPERS_TEMPLATE.contains(&format!("\"{role}\"")),
            "_helpers.tpl missing role {role}"
        );
        assert!(
            ROLE_READINESS.contains(&format!("{role}:")),
            "role-readiness.yaml missing readiness probe for {role}"
        );
        assert!(
            JETSTREAM_STREAMS.contains(&format!("  - {role}")),
            "forge-jetstream-streams.yaml missing release consumer {role}"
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
        "supplementalGroups: [10082]",
        "FORGE_STAGER_DISPATCH_TOKEN",
        "FORGE_STAGER_SOURCE_MODE",
        "FORGE_STAGER_SOURCE_PATH",
        "manifest_sha256",
        "artifacts['bin/forge-service-stager']",
    ] {
        assert!(
            RUNTIME_TEMPLATE.contains(required),
            "runtime.yaml missing {required}"
        );
    }
    assert!(
        NATS_CONF.contains("\"forge.orchestrator.restart.>\""),
        "nats-server.conf publisher must allow publishing forge.orchestrator.restart.>"
    );
    assert!(
        NATS_CONF.contains("\"$JS.API.STREAM.INFO.FORGE_ORCHESTRATOR\""),
        "nats-server.conf publisher must allow FORGE_ORCHESTRATOR stream info"
    );
    assert!(RUNNER_UNIT.contains("FORGE_RELEASE_WEB_ROOT="));
    assert!(RUNNER_DISPATCH_UNIT.contains("FORGE_RELEASE_WEB_ROOT="));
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
fn helm_renders_orchestrator_supplemental_group_only_for_stager_enabled_pods() {
    let k8s_root = repo_root().join("src/resources/deploy/k8s");
    let mut helm = K8sConfig::default().helm;
    helm.chart_root = k8s_root.join("charts");
    let process = Arc::new(ProcessService::from_io(SystemProcessClient::new(
        ProcessConfig::default(),
    )));
    let render = HelmTemplateTask::new(helm.clone(), CliHelmClient::new(helm, process));
    let env_dir = k8s_root.join("environments/mission-control");

    // Stager-enabled runtime pods carry supplementalGroups: [10082] while preserving role UID/GID.
    let stager_cases = [
        (
            "event-relay",
            "forge-event-relay",
            "cicd",
            None,
            vec![("release.owned", "true")],
            vec![
                ("role", "event-relay"),
                ("image", "localhost/forge-base:latest"),
                ("release.sourceRef", "refs/heads/main"),
                ("relay.owner", "mission-control"),
            ],
            10081,
            10081,
        ),
        (
            "branch-guardian",
            "forge-branch-guardian",
            "cicd",
            None,
            vec![("release.owned", "true")],
            vec![
                ("role", "branch-guardian"),
                ("image", "localhost/forge-base:latest"),
                ("release.sourceRef", "refs/heads/main"),
            ],
            10085,
            10085,
        ),
        (
            "portal",
            "forge-portal",
            "mission-control",
            Some("forge-portal.yaml"),
            vec![],
            vec![],
            996,
            987,
        ),
    ];

    for (role, release, namespace, env_file, extra_sets, extra_strings, uid, gid) in stager_cases {
        let mut set_values =
            BTreeMap::from([("ownedRelease.stager.enabled".into(), "true".into())]);
        for (k, v) in extra_sets {
            set_values.insert(k.into(), v.into());
        }
        let mut set_string_values = BTreeMap::from([
            (
                "ownedRelease.stager.dispatchOrigin".into(),
                "http://192.168.4.162:18083".into(),
            ),
            (
                "ownedRelease.stager.dispatchSecret".into(),
                "forge-service-stager-dispatch".into(),
            ),
            (
                "ownedRelease.stager.natsSecret".into(),
                format!("forge-jetstream-release-{role}"),
            ),
        ]);
        for (k, v) in extra_strings {
            set_string_values.insert(k.into(), v.into());
        }
        let docs = render_docs(
            &render,
            HelmTemplateInput {
                release: release.into(),
                namespace: namespace.into(),
                chart_dir: "forge-runtime".into(),
                values_files: env_file.map(|f| vec![env_dir.join(f)]).unwrap_or_default(),
                set_values,
                set_string_values,
            },
        );
        let deploy = docs
            .iter()
            .find(|d| d["kind"] == "Deployment")
            .expect("missing Deployment");
        let sec = &deploy["spec"]["template"]["spec"]["securityContext"];
        assert_eq!(
            sec["runAsUser"], uid,
            "role {role} runAsUser must stay unchanged"
        );
        assert_eq!(
            sec["runAsGroup"], gid,
            "role {role} runAsGroup must stay unchanged"
        );
        assert_eq!(
            sec["fsGroup"], gid,
            "role {role} fsGroup must stay unchanged"
        );
        assert_eq!(
            sec["supplementalGroups"],
            serde_json::json!([10082]),
            "stager-enabled role {role} must set supplementalGroups: [10082]"
        );
    }

    // Non-stager runtime pods must NOT emit supplementalGroups.
    let non_stager_relay = render_docs(
        &render,
        HelmTemplateInput {
            release: "forge-event-relay".into(),
            namespace: "cicd".into(),
            chart_dir: "forge-runtime".into(),
            values_files: vec![],
            set_values: BTreeMap::from([
                ("release.owned".into(), "true".into()),
                ("ownedRelease.stager.enabled".into(), "false".into()),
            ]),
            set_string_values: BTreeMap::from([
                ("role".into(), "event-relay".into()),
                ("image".into(), "localhost/forge-base:latest".into()),
                ("release.sourceRef".into(), "refs/heads/main".into()),
                ("relay.owner".into(), "mission-control".into()),
            ]),
        },
    );
    let deploy = non_stager_relay
        .iter()
        .find(|d| d["kind"] == "Deployment")
        .expect("missing non-stager Deployment");
    let pod = &deploy["spec"]["template"]["spec"];
    assert!(
        pod["securityContext"].get("supplementalGroups").is_none(),
        "non-stager runtime pod must not emit supplementalGroups"
    );
    assert!(
        !pod["containers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["name"] == "release-stager"),
        "non-stager pod must not include release-stager container"
    );
}

#[test]
fn helm_renders_self_priming_first_boot_init_for_non_guardian_stagers_and_leaves_guardian_unchanged(
) {
    let k8s_root = repo_root().join("src/resources/deploy/k8s");
    let mut helm = K8sConfig::default().helm;
    helm.chart_root = k8s_root.join("charts");
    let process = Arc::new(ProcessService::from_io(SystemProcessClient::new(
        ProcessConfig::default(),
    )));
    let render = HelmTemplateTask::new(helm.clone(), CliHelmClient::new(helm, process));
    let env_dir = k8s_root.join("environments/mission-control");

    for (role, release, namespace, overlay, enable_stager, expected_uid, expects_web) in [
        (
            "portal",
            "forge-portal",
            "mission-control",
            "forge-portal.yaml",
            true,
            "996",
            true,
        ),
        (
            "mcp",
            "forge-mcp",
            "mission-control",
            "forge-mcp.yaml",
            true,
            "988",
            false,
        ),
        (
            "source-agent",
            "forge-source-agent",
            "mission-control",
            "forge-source-agent.yaml",
            true,
            "999",
            false,
        ),
        (
            "pg-proxy",
            "forge-pg-proxy",
            "database",
            "forge-pg-proxy.yaml",
            true,
            "10080",
            false,
        ),
        (
            "ci",
            "forge-ci-planner",
            "cicd",
            "forge-ci.yaml",
            false,
            "10080",
            false,
        ),
        (
            "event-relay",
            "forge-event-relay",
            "cicd",
            "forge-event-relay.yaml",
            false,
            "10081",
            false,
        ),
        (
            "github-observer",
            "forge-github-observer",
            "cicd",
            "forge-github-observer.yaml",
            false,
            "10083",
            false,
        ),
    ] {
        let mut set_values = BTreeMap::new();
        let mut set_string_values = BTreeMap::new();
        if enable_stager {
            set_values.insert("ownedRelease.stager.enabled".into(), "true".into());
            set_string_values.extend([
                (
                    "ownedRelease.stager.dispatchOrigin".into(),
                    "http://192.168.4.162:18083".into(),
                ),
                (
                    "ownedRelease.stager.dispatchSecret".into(),
                    "forge-service-stager-dispatch".into(),
                ),
                (
                    "ownedRelease.stager.natsSecret".into(),
                    format!("forge-jetstream-release-{role}"),
                ),
            ]);
        }
        let docs = render_docs(
            &render,
            HelmTemplateInput {
                release: release.into(),
                namespace: namespace.into(),
                chart_dir: "forge-runtime".into(),
                values_files: vec![env_dir.join(overlay)],
                set_values,
                set_string_values,
            },
        );
        let deploy = docs
            .iter()
            .find(|d| d["kind"] == "Deployment")
            .expect("missing Deployment");
        let inits = deploy["spec"]["template"]["spec"]["initContainers"]
            .as_array()
            .expect("missing initContainers");
        let pos = |name: &str| {
            inits
                .iter()
                .position(|c| c["name"] == name)
                .unwrap_or_else(|| panic!("{overlay} missing initContainer {name}"))
        };
        let stager_pos = pos("stage-service-stager");
        let prime_pos = pos("prime-owned-release");
        let bin_pos = pos("stage-owned-release");
        let lib_pos = pos("stage-owned-libraries");
        assert!(
            stager_pos < prime_pos && prime_pos < bin_pos && bin_pos < lib_pos,
            "{overlay} init order must be stage-service-stager < prime-owned-release < stage-owned-release < stage-owned-libraries"
        );
        let prime = &inits[prime_pos];
        assert_eq!(
            prime["command"],
            serde_json::json!([
                "/run/forge-stager/forge-service-stager",
                "--prime-first-boot"
            ])
        );
        let env = prime["env"].as_array().expect("prime env");
        assert!(
            env.contains(
                &serde_json::json!({"name": "FORGE_STAGER_OWNED_UID", "value": expected_uid})
            ),
            "{overlay} prime-owned-release must declare FORGE_STAGER_OWNED_UID={expected_uid}"
        );
        assert!(
            env.contains(&serde_json::json!({"name": "FORGE_STAGER_OWNED_GID", "value": "10082"})),
            "{overlay} prime-owned-release must declare FORGE_STAGER_OWNED_GID=10082"
        );
        assert_eq!(prime["securityContext"]["runAsUser"], 0);
        assert_eq!(prime["securityContext"]["runAsNonRoot"], false);
        assert_eq!(prime["securityContext"]["readOnlyRootFilesystem"], true);
        assert_eq!(prime["securityContext"]["allowPrivilegeEscalation"], false);
        let mounts = prime["volumeMounts"].as_array().expect("prime mounts");
        assert!(mounts.iter().any(|m| m["name"] == "owned-release"
            && m["mountPath"] == "/owned"
            && m.get("readOnly").is_none()));
        assert!(mounts.iter().any(|m| m["name"] == "global-release"
            && m["mountPath"] == "/global-release"
            && m["readOnly"] == true));
        assert_eq!(
            mounts
                .iter()
                .any(|m| m["name"] == "global-release-web" && m["readOnly"] == true),
            expects_web
        );
    }

    // Guardian must remain untouched (no prime-owned-release initContainer).
    let guardian_docs = render_docs(
        &render,
        HelmTemplateInput {
            release: "forge-branch-guardian".into(),
            namespace: "cicd".into(),
            chart_dir: "forge-runtime".into(),
            values_files: vec![env_dir.join("forge-branch-guardian.yaml")],
            set_values: BTreeMap::new(),
            set_string_values: BTreeMap::new(),
        },
    );
    let guardian_inits = guardian_docs
        .iter()
        .find(|d| d["kind"] == "Deployment")
        .unwrap()["spec"]["template"]["spec"]["initContainers"]
        .as_array()
        .unwrap();
    assert!(
        !guardian_inits
            .iter()
            .any(|c| c["name"] == "prime-owned-release"),
        "forge-branch-guardian must not add prime-owned-release"
    );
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
    let render = HelmTemplateTask::new(helm.clone(), CliHelmClient::new(helm, process.clone()));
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
        ("forge-github-observer-owned", "cicd"),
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

    // 3. Render ALL SEVEN owned-PVC roles with release-stager sidecar enabled.
    struct RoleCase {
        role: &'static str,
        release: &'static str,
        namespace: &'static str,
        env_file: Option<&'static str>,
        extra_sets: &'static [(&'static str, &'static str)],
        extra_strings: &'static [(&'static str, &'static str)],
        expected_global_claim: &'static str,
        expects_web: bool,
    }
    let cases = [
        RoleCase {
            role: "portal",
            release: "forge-portal",
            namespace: "mission-control",
            env_file: Some("forge-portal.yaml"),
            extra_sets: &[],
            extra_strings: &[],
            expected_global_claim: "forge-release-binaries",
            expects_web: true,
        },
        RoleCase {
            role: "mcp",
            release: "forge-mcp",
            namespace: "mission-control",
            env_file: Some("forge-mcp.yaml"),
            extra_sets: &[],
            extra_strings: &[],
            expected_global_claim: "forge-release-binaries",
            expects_web: false,
        },
        RoleCase {
            role: "source-agent",
            release: "forge-source-agent",
            namespace: "mission-control",
            env_file: Some("forge-source-agent.yaml"),
            extra_sets: &[],
            extra_strings: &[],
            expected_global_claim: "forge-release-binaries",
            expects_web: false,
        },
        RoleCase {
            role: "ci",
            release: "forge-ci-planner",
            namespace: "cicd",
            env_file: None,
            extra_sets: &[
                ("release.owned", "true"),
                ("ci.logging.maxOutputBytes", "8388608"),
                ("ci.logging.maxRetainedLogBytes", "134217728"),
                ("ci.logging.maxRetainedLogs", "32"),
            ],
            extra_strings: &[
                ("role", "ci"),
                ("image", "localhost/forge-base:latest"),
                ("release.sourceRef", "refs/heads/main"),
            ],
            expected_global_claim: "forge-release-binaries",
            expects_web: false,
        },
        RoleCase {
            role: "pg-proxy",
            release: "forge-pg-proxy",
            namespace: "database",
            env_file: Some("forge-pg-proxy.yaml"),
            extra_sets: &[],
            extra_strings: &[],
            expected_global_claim: "forge-release-binaries-ro",
            expects_web: false,
        },
        RoleCase {
            role: "event-relay",
            release: "forge-event-relay",
            namespace: "cicd",
            env_file: None,
            extra_sets: &[("release.owned", "true")],
            extra_strings: &[
                ("role", "event-relay"),
                ("image", "localhost/forge-base:latest"),
                ("release.sourceRef", "refs/heads/main"),
                ("relay.owner", "mission-control"),
            ],
            expected_global_claim: "forge-release-binaries",
            expects_web: false,
        },
        RoleCase {
            role: "branch-guardian",
            release: "forge-branch-guardian",
            namespace: "cicd",
            env_file: None,
            extra_sets: &[("release.owned", "true")],
            extra_strings: &[
                ("role", "branch-guardian"),
                ("image", "localhost/forge-base:latest"),
                ("release.sourceRef", "refs/heads/main"),
            ],
            expected_global_claim: "forge-release-binaries",
            expects_web: false,
        },
        RoleCase {
            role: "github-observer",
            release: "forge-github-observer",
            namespace: "cicd",
            env_file: Some("forge-github-observer.yaml"),
            extra_sets: &[],
            extra_strings: &[],
            expected_global_claim: "forge-release-binaries",
            expects_web: false,
        },
    ];

    let mut verifier_script: Option<String> = None;
    for case in cases {
        let mut set_values =
            BTreeMap::from([("ownedRelease.stager.enabled".into(), "true".into())]);
        for (k, v) in case.extra_sets {
            set_values.insert((*k).into(), (*v).into());
        }
        let mut set_string_values = BTreeMap::from([
            (
                "ownedRelease.stager.dispatchOrigin".into(),
                "http://192.168.4.162:18083".into(),
            ),
            (
                "ownedRelease.stager.dispatchSecret".into(),
                "forge-service-stager-dispatch".into(),
            ),
            (
                "ownedRelease.stager.natsSecret".into(),
                format!("forge-jetstream-release-{}", case.role),
            ),
        ]);
        for (k, v) in case.extra_strings {
            set_string_values.insert((*k).into(), (*v).into());
        }
        let rendered = render_docs(
            &render,
            HelmTemplateInput {
                release: case.release.into(),
                namespace: case.namespace.into(),
                chart_dir: "forge-runtime".into(),
                values_files: case
                    .env_file
                    .map(|f| vec![env_dir.join(f)])
                    .unwrap_or_default(),
                set_values,
                set_string_values,
            },
        );
        let deploy = rendered
            .iter()
            .find(|d| d["kind"] == "Deployment")
            .expect("missing Deployment");
        let pod = &deploy["spec"]["template"]["spec"];
        assert_eq!(pod["automountServiceAccountToken"], false);
        assert_eq!(
            pod["securityContext"]["supplementalGroups"],
            serde_json::json!([10082]),
            "stager-enabled pod for role {} must carry orchestrator supplementalGroup 10082",
            case.role
        );

        let stage_init = pod["initContainers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "stage-service-stager")
            .expect("missing stage-service-stager initContainer");
        assert_eq!(stage_init["image"], "localhost/forge-base:latest");
        assert_eq!(stage_init["imagePullPolicy"], "Never");
        assert_eq!(
            stage_init["command"],
            serde_json::json!(["/usr/bin/node", "-e"])
        );
        let script = stage_init["args"][0].as_str().unwrap().to_string();
        assert!(script.contains("manifest.json"));
        assert!(script.contains("sha256"));
        if verifier_script.is_none() {
            verifier_script = Some(script);
        }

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
        assert!(stager["env"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!({
                "name": "FORGE_STAGER_DISPATCH_ORIGIN",
                "value": "http://192.168.4.162:18083",
            })));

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
            case.expects_web
        );

        let volumes = pod["volumes"].as_array().unwrap();
        let owned_vol = volumes
            .iter()
            .find(|v| v["name"] == "owned-release")
            .unwrap();
        assert_eq!(
            owned_vol["persistentVolumeClaim"]["claimName"],
            format!("forge-{}-owned", case.role)
        );
        let global_vol = volumes
            .iter()
            .find(|v| v["name"] == "global-release")
            .unwrap();
        assert_eq!(
            global_vol["persistentVolumeClaim"]["claimName"],
            case.expected_global_claim
        );
        assert_eq!(global_vol["persistentVolumeClaim"]["readOnly"], true);
        let dist_vol = volumes
            .iter()
            .find(|v| v["name"] == "stager-distribution")
            .unwrap();
        assert_eq!(
            dist_vol["persistentVolumeClaim"]["claimName"],
            case.expected_global_claim
        );
        assert_eq!(dist_vol["persistentVolumeClaim"]["readOnly"], true);
    }

    // 4. Execute the rendered `stage-service-stager` initContainer script against both a valid
    //    release bundle and a tampered binary to prove digest verification before install.
    let script = verifier_script.expect("captured rendered verifier script");
    let tmp = std::env::temp_dir().join(format!("forge-stager-init-check-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let rel_dir = tmp.join("dist/releases/000148-ee58a139");
    let dest_dir = tmp.join("run-stager");
    fs::create_dir_all(rel_dir.join("bin")).unwrap();
    fs::create_dir_all(&dest_dir).unwrap();
    let stager_bytes = b"\x7fELF-verified-forge-service-stager";
    fs::write(rel_dir.join("bin/forge-service-stager"), stager_bytes).unwrap();
    let manifest_bytes = serde_json::to_vec(&serde_json::json!({
        "version": "000148-ee58a139",
        "artifacts": {
            "bin/forge-service-stager": sha256_bytes(stager_bytes)
        }
    }))
    .unwrap();
    fs::write(rel_dir.join("manifest.json"), &manifest_bytes).unwrap();
    fs::write(
        rel_dir.join("latest.json"),
        serde_json::to_vec(&serde_json::json!({
            "version": "000148-ee58a139",
            "manifest_sha256": sha256_bytes(&manifest_bytes)
        }))
        .unwrap(),
    )
    .unwrap();
    std::os::unix::fs::symlink("releases/000148-ee58a139", tmp.join("dist/latest")).unwrap();

    let run_verifier = |dest: &PathBuf| {
        process
            .execute(ProcessRequest {
                argv: vec!["/usr/bin/node".into(), "-e".into(), script.clone()],
                cwd: None,
                env: EnvPolicy::Cleared {
                    retain: vec!["PATH".into()],
                    set: BTreeMap::from([
                        (
                            "FORGE_STAGER_SOURCE_PATH".into(),
                            tmp.join("dist/latest/bin/forge-service-stager")
                                .display()
                                .to_string(),
                        ),
                        ("FORGE_STAGER_DEST_DIR".into(), dest.display().to_string()),
                    ]),
                },
                stdin: StdinPolicy::Null,
                stdio: StdioPolicy::Capture {
                    max_stdout: Some(4096),
                    max_stderr: Some(4096),
                    discard_stderr: false,
                },
                timeout: TimeoutPolicy::Bounded(Duration::from_secs(10)),
                teardown: TeardownPolicy::KillChild,
                credentials: None,
            })
            .unwrap()
    };

    let ok_res = run_verifier(&dest_dir);
    assert_eq!(
        ok_res.status.code(),
        Some(0),
        "verified stager install must succeed: stderr={}",
        String::from_utf8_lossy(&ok_res.stderr)
    );
    let installed = dest_dir.join("forge-service-stager");
    assert_eq!(fs::read(&installed).unwrap(), stager_bytes);
    assert_eq!(
        fs::metadata(&installed).unwrap().permissions().mode() & 0o777,
        0o555
    );

    // Tamper binary on disk: verifier must exit non-zero and leave destination absent.
    let tamper_dest = tmp.join("run-stager-tampered");
    fs::create_dir_all(&tamper_dest).unwrap();
    fs::write(
        rel_dir.join("bin/forge-service-stager"),
        b"\x7fELF-TAMPERED",
    )
    .unwrap();
    let bad_res = run_verifier(&tamper_dest);
    assert_ne!(
        bad_res.status.code(),
        Some(0),
        "tampered stager must fail verification"
    );
    assert!(!tamper_dest.join("forge-service-stager").exists());
    let _ = fs::remove_dir_all(&tmp);

    // 5. Accept HTTPS dispatchOrigin as well, reject non-http(s) dispatchOrigin,
    //    AND reject mutable `current/bin/forge-service-stager`.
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
                    "https://runner.example".into(),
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
        .is_ok());

    for invalid_origin in ["ftp://insecure.example", ""] {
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
                        invalid_origin.into(),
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

    assert!(render
        .run(HelmTemplateInput {
            release: "forge-branch-guardian".into(),
            namespace: "cicd".into(),
            chart_dir: "forge-runtime".into(),
            values_files: vec![],
            set_values: BTreeMap::from([
                ("release.owned".into(), "true".into()),
                ("ownedRelease.stager.enabled".into(), "true".into()),
            ]),
            set_string_values: BTreeMap::from([
                ("role".into(), "branch-guardian".into()),
                ("image".into(), "localhost/forge-base:latest".into()),
                ("release.sourceRef".into(), "refs/heads/main".into()),
                (
                    "ownedRelease.stager.binarySubPath".into(),
                    "current/bin/forge-service-stager".into(),
                ),
                (
                    "ownedRelease.stager.dispatchOrigin".into(),
                    "http://192.168.4.162:18083".into(),
                ),
                (
                    "ownedRelease.stager.dispatchSecret".into(),
                    "forge-service-stager-dispatch".into(),
                ),
                (
                    "ownedRelease.stager.natsSecret".into(),
                    "forge-jetstream-release-branch-guardian".into(),
                ),
            ]),
        })
        .is_err());
}
