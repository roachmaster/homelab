//! Inspect the deployment inputs and render the installed chart through Forge's Helm task.
use super::SOURCE;
use crate::err;
use forge_clients::process::{boot::Config, ProcessService, SystemProcessClient};
use forge_core::task::Task;
use forge_k8s::{
    config::K8sConfig,
    helm::{
        parse::parse_rendered_documents,
        tasks::{HelmTemplateInput, HelmTemplateTask},
    },
    port::CliHelmClient,
};
use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use serde_yaml_ng::Value;
use std::{fs, path::PathBuf, sync::Arc};

const AGENTS: [&str; 4] = ["codex", "agy", "grok", "muse"];
/// Commit `492005810` (PR #142) gated `templates/distribution-claims.yaml`
/// behind `proxyInfrastructure.manageDistributionClaims` so exactly one
/// `forge-runtime` release owns the shared distribution PVCs in each namespace
/// (`muse` in `cicd`).
const DISTRIBUTION_CLAIM_OWNER: &str = "muse";
fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../..")
        .canonicalize()
        .unwrap()
        .join("src/resources/deploy/k8s")
}
fn yaml(path: PathBuf) -> Result<Value, String> {
    serde_yaml_ng::from_slice(&fs::read(path).map_err(err)?).map_err(err)
}
fn inspect_assignment(agent: &str) -> Result<(String, String, bool), String> {
    let values = yaml(root().join(format!(
        "environments/mission-control/forge-{agent}-proxy-smoke.yaml"
    )))?;
    let top = values
        .as_mapping()
        .ok_or("proxy release values must be a YAML mapping")?;
    ensure(values["role"] == "agent-proxy", "unexpected proxy role")?;
    let manages_claims = match top.get(Value::String("proxyInfrastructure".into())) {
        None => false,
        Some(infra) => {
            let infra = infra
                .as_mapping()
                .ok_or("proxyInfrastructure must be a YAML mapping")?;
            ensure(
                infra.len() == 1
                    && infra.get(Value::String("manageDistributionClaims".into()))
                        == Some(&Value::Bool(true)),
                "unexpected proxyInfrastructure inputs",
            )?;
            true
        }
    };
    let expected_top_keys = if manages_claims { 3 } else { 2 };
    ensure(
        top.len() == expected_top_keys
            && top.contains_key(Value::String("role".into()))
            && top.contains_key(Value::String("agentProxy".into())),
        "unexpected proxy release inputs",
    )?;
    ensure(
        manages_claims == (agent == DISTRIBUTION_CLAIM_OWNER),
        "only the designated cicd distribution-claim owner may set manageDistributionClaims: true",
    )?;
    let fields = values["agentProxy"]
        .as_mapping()
        .ok_or("missing proxy assignment")?;
    ensure(fields.len() == 2, "extra agent-specific configuration")?;
    Ok((
        fields["agent"].as_str().ok_or("missing agent")?.into(),
        fields["branch"].as_str().ok_or("missing branch")?.into(),
        manages_claims,
    ))
}
pub(super) fn assignment(agent: &str) -> Result<(String, String), String> {
    let (agent, branch, _) = inspect_assignment(agent)?;
    Ok((agent, branch))
}

/// Render the installed agent overlay through the same typed Forge Helm task.
pub(super) fn render_agent(agent: &str) -> Result<Vec<Value>, String> {
    render_release(&format!("forge-{agent}-proxy-smoke"), Default::default())
}
fn render_release(
    release: &str,
    overrides: std::collections::BTreeMap<String, String>,
) -> Result<Vec<Value>, String> {
    let mut config = K8sConfig::default().helm;
    config.chart_root = root().join("charts");
    let process = Arc::new(ProcessService::from_io(SystemProcessClient::new(
        Config::default(),
    )));
    let helm = HelmTemplateTask::new(config.clone(), CliHelmClient::new(config, process));
    let output = helm
        .run(HelmTemplateInput {
            values_files: vec![root().join(format!("environments/mission-control/{release}.yaml"))],
            release: release.into(),
            chart_dir: "forge-runtime".into(),
            namespace: "cicd".into(),
            set_values: Default::default(),
            set_string_values: overrides,
        })
        .map_err(err)?;
    let docs = parse_rendered_documents(&output.manifest_yaml).map_err(err)?;
    Ok(docs)
}

#[derive(Default)]
struct Declarations {
    assignments: Vec<(String, String)>,
    claim_owners: Vec<String>,
    pods: Vec<Value>,
}
#[test]
fn static_assignment_contains_only_identity_and_branch() {
    let steps = Steps::<Declarations>::new()
        .given(
            "Forge can read an agent proxy deployment declaration",
            |_, _| ensure(root().is_dir(), "missing chart directory"),
        )
        .when("the proxy release configuration is inspected", |w, _| {
            w.assignments.clear();
            w.claim_owners.clear();
            for agent in AGENTS {
                let (id, branch, manages_claims) = inspect_assignment(agent)?;
                if manages_claims {
                    w.claim_owners.push(id.clone());
                }
                w.assignments.push((id, branch));
            }
            Ok(())
        })
        .then(
            "the declaration names only the agent identity and its assigned feature branch",
            |w, _| {
                ensure(
                    w.assignments == AGENTS.map(|a| (a.to_owned(), format!("feature/{a}"))),
                    "wrong branch assignment",
                )
            },
        )
        .then(
            "the declaration records no source commit, CLI path, or binary checksum pin",
            |w, _| {
                ensure(
                    w.assignments.len() == 4
                        && w.claim_owners == vec![DISTRIBUTION_CLAIM_OWNER.to_owned()]
                        && w.assignments
                            .iter()
                            .all(|(agent, branch)| assignment(agent).is_ok_and(|a| &a.1 == branch)),
                    "invalid or overspecified release",
                )
            },
        );
    assert_eq!(
        verify_scenarios(
            SOURCE,
            &steps,
            &["The deployment configuration knows only the agent and its branch"]
        )
        .unwrap()
        .scenarios,
        1
    );
}

#[test]
#[ignore = "protected image execution is separate; this local contract requires the Helm executable"]
fn every_helm_release_uses_the_shared_rust_image() {
    let steps = Steps::<Declarations>::new()
        .given(
            "Forge can deploy an agent proxy release for any configured agent",
            |w, _| {
                w.assignments = AGENTS
                    .iter()
                    .map(|a| assignment(a))
                    .collect::<Result<_, _>>()?;
                Ok(())
            },
        )
        .when("Kubernetes creates the agent proxy pod", |w, _| {
            for (agent, _) in &w.assignments {
                let docs = render_agent(agent)?;
                let deployment = docs
                    .iter()
                    .find(|d| d["kind"] == "Deployment")
                    .ok_or("missing deployment")?;
                w.pods.push(deployment["spec"]["template"]["spec"].clone());
            }
            Ok(())
        })
        .then(
            "the pod runs the shared digest-pinned base image with the basic Rust tools",
            |w, _| {
                let shared = yaml(root().join("charts/forge-runtime/values.yaml"))?;
                let image = shared["proxyInfrastructure"]["image"]
                    .as_str()
                    .ok_or("missing image")?;
                ensure(
                    forge_k8s::base_image::is_valid_forge_base_ref(image),
                    "unpinned base",
                )?;
                let recipe = yaml(root().join("environments/mission-control/forge-base.yaml"))?;
                ensure(
                    recipe["baseImage"]["name"].as_str() == Some(image)
                        && recipe["baseImage"]["from"].as_str().is_some_and(|v| {
                            v.starts_with("docker.io/library/rust:") && !v.ends_with(":latest")
                        }),
                    "wrong base recipe",
                )?;
                for pod in &w.pods {
                    for container in pod["containers"]
                        .as_sequence()
                        .ok_or("no application containers")?
                        .iter()
                        .chain(
                            pod["initContainers"]
                                .as_sequence()
                                .ok_or("no init containers")?,
                        )
                    {
                        ensure(container["image"] == image, "per-container image override")?;
                    }
                }
                ensure(w.pods.len() == AGENTS.len(), "missing proxy release")
            },
        )
        .then(
            "no per-agent container image is built for the proxy",
            |w, _| {
                let first = &w.pods[0]["initContainers"][0]["image"];
                ensure(
                    w.pods.iter().all(|p| {
                        p["initContainers"][0]["image"] == *first
                            && p["containers"][0]["image"] == *first
                    }),
                    "agent substitution in image",
                )
            },
        );
    assert_eq!(
        verify_scenarios(SOURCE, &steps, &["A proxy pod is only the base container"])
            .unwrap()
            .scenarios,
        1
    );
}

#[test]
#[ignore = "requires real Helm rendering"]
fn agent_owned_claims_cannot_be_mounted_as_the_shared_binary_source() {
    for release in ["forge-codex-proxy-smoke", "forge-workspace-supervisor"] {
        for claim in [
            "forge-grok-proxy-smoke-workspace",
            "forge-codex-writer-evidence",
        ] {
            let error = render_release(
                release,
                [("proxyInfrastructure.distributionClaim".into(), claim.into())].into(),
            )
            .unwrap_err();
            assert!(
                error.contains("agent-owned claims cannot provide the shared binary distribution"),
                "{release} {claim}: {error}"
            );
        }
    }
}
