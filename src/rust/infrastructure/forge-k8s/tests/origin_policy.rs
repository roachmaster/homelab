//! Render the actual runtime releases and independently configured database gateway through Forge.
use forge_clients::process::{Config, ProcessService, SystemProcessClient};
use forge_core::task::Task;
use forge_k8s::{
    config::K8sConfig,
    helm::{
        parse::parse_rendered_documents,
        tasks::{HelmTemplateInput, HelmTemplateTask},
    },
    port::CliHelmClient,
};
use serde_json::{json, Value};
use std::{io::Write, path::Path, sync::Arc};

#[test]
#[ignore = "requires the installed Helm client"]
fn installed_origins_load_the_declared_public_policy_readonly_and_rotate_on_change() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../..")
        .canonicalize()
        .unwrap();
    let mut helm = K8sConfig::default().helm;
    helm.chart_root = root.join("src/resources/deploy/k8s/charts");
    let process = Arc::new(ProcessService::from_io(SystemProcessClient::new(
        Config::default(),
    )));
    let render = HelmTemplateTask::new(helm.clone(), CliHelmClient::new(helm, process));
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/cloudflare-access.json"
    ))
    .unwrap();
    for (chart, release, values, ns) in [
        (
            "forge-runtime",
            "forge-portal",
            "forge-portal",
            "mission-control",
        ),
        ("forge-runtime", "forge-mcp", "forge-mcp", "mission-control"),
        (
            "forge-mcp-postgres",
            "forge-mcp-postgres",
            "mcp-postgres",
            "database",
        ),
    ] {
        let gateway = chart == "forge-mcp-postgres";
        let mut checksums = std::collections::BTreeSet::new();
        let mut policy = fixture["policy"].clone();
        if release == "forge-portal" {
            policy["operator_subject"] = json!("human-fixture");
        }
        for inline in [false, true] {
            let mut inputs = vec![root.join(format!(
                "src/resources/deploy/k8s/environments/mission-control/{values}.yaml"
            ))];
            if gateway {
                inputs.push(
                    root.join("src/resources/deploy/k8s/examples/mcp-postgres-values.example.yaml"),
                );
            }
            let overlay = std::env::temp_dir()
                .join(format!("forge-access-values-{}.json", std::process::id()));
            if inline {
                let data = if gateway {
                    json!({"gateway":{"accessPolicy":policy}})
                } else {
                    json!({"accessPolicy":policy})
                };
                std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&overlay)
                    .unwrap()
                    .write_all(data.to_string().as_bytes())
                    .unwrap();
                inputs.push(overlay.clone());
            }
            let result = render.run(HelmTemplateInput {
                chart_dir: chart.into(),
                release: release.into(),
                namespace: ns.into(),
                values_files: inputs,
                set_values: Default::default(),
                set_string_values: Default::default(),
            });
            if inline {
                std::fs::remove_file(&overlay).unwrap();
            }
            let docs: Vec<Value> = parse_rendered_documents(&result.unwrap().manifest_yaml)
                .unwrap()
                .into_iter()
                .map(|d| serde_json::to_value(d).unwrap())
                .collect();
            let layout =
                &docs.iter().find(|d| d["kind"] == "Deployment").unwrap()["spec"]["template"];
            let pod = &layout["spec"];
            let checksum = layout["metadata"]["annotations"]["checksum/config"]
                .as_str()
                .unwrap();
            assert!(checksums.insert(checksum.to_owned()));
            let role = &pod["containers"][0];
            assert!(role["env"].as_array().unwrap().contains(
                &json!({"name":"FORGE_ACCESS_POLICY_FILE","value":"/run/forge-access/policy.json"})
            ));
            assert!(role["volumeMounts"].as_array().unwrap().contains(
                &json!({"name":"access","mountPath":"/run/forge-access","readOnly":true})
            ));
            let source = &pod["volumes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|v| v["name"] == "access")
                .unwrap()["configMap"];
            assert_eq!(
                source["items"],
                json!([{"key":"policy.json","path":"policy.json"}])
            );
            assert_ne!(source["optional"], true);
            if inline {
                let config = docs
                    .iter()
                    .find(|d| d["kind"] == "ConfigMap" && d["metadata"]["name"] == source["name"])
                    .unwrap();
                assert_eq!(
                    serde_json::from_str::<Value>(config["data"]["policy.json"].as_str().unwrap())
                        .unwrap(),
                    policy
                );
            } else {
                assert_eq!(
                    source["name"],
                    if release == "forge-portal" {
                        "forge-portal-access"
                    } else {
                        "forge-mcp-access"
                    }
                );
            }
            if gateway {
                assert_eq!(role["readinessProbe"]["httpGet"]["path"], "/healthz");
            } else {
                assert!(role["readinessProbe"]["exec"]["command"]
                    .as_array()
                    .unwrap()
                    .last()
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .ends_with("/healthz"));
            }
        }
    }
}
