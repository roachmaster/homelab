//! Render the tracked installation through the Forge Helm client and compare actual Pod specs.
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
use serde_json::Value;
use std::{path::Path, sync::Arc};

#[test]
#[ignore = "requires the installed Helm client"]
fn supervisor_renders_one_confined_job_and_grant_destination_per_agent() {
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
    let out = render
        .run(HelmTemplateInput {
            release: "forge-workspace-supervisor".into(),
            namespace: "cicd".into(),
            chart_dir: "forge-runtime".into(),
            values_files: vec![root
                .join("src/resources/deploy/k8s/environments/mission-control/forge-workspace-supervisor.yaml")],
            set_values: Default::default(),
            set_string_values: Default::default(),
        })
        .unwrap();
    let docs: Vec<Value> = parse_rendered_documents(&out.manifest_yaml)
        .unwrap()
        .into_iter()
        .map(|doc| serde_json::to_value(doc).unwrap())
        .collect();
    let get = |kind: &str, name: &str| {
        docs.iter()
            .find(|d| d["kind"] == kind && d["metadata"]["name"] == name)
            .unwrap()
    };
    let bundle: Value = serde_json::from_str(
        get("ConfigMap", "forge-workspace-job-templates")["data"]["job.json"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(bundle.as_object().unwrap().len(), 4);
    assert!(docs.iter().all(|d| d["kind"] != "Job"));
    for name in ["grok", "codex", "agy", "muse"] {
        let param = format!("forge-{name}-writer");
        let spec = &bundle[name]["spec"]["template"]["spec"];
        assert_eq!(spec, &get("PodTemplate", &param)["template"]["spec"]);
        assert_eq!(spec["automountServiceAccountToken"], false);
        assert!(!spec["volumes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.get("hostPath").is_some()));
        assert_eq!(spec["initContainers"][0]["name"], "stage-writer-tools");
        assert_eq!(spec["initContainers"][0]["command"][0], "/usr/bin/install");
        assert_eq!(
            spec["initContainers"][1]["command"],
            serde_json::json!([
                "/run/forge-tools/forge-proxy-bootstrap",
                "--writer"
            ])
        );
        assert_eq!(spec["initContainers"][2]["command"][1], "--await-grant");
        assert_eq!(
            spec["containers"][0]["command"][0],
            "/run/forge-version/forge-workspace-job"
        );
        // The muse CLI's bwrap sandbox needs root + privileged (see the
        // workspace-writer template comment); the other agents stay confined.
        let writer_security = &spec["containers"][0]["securityContext"];
        if name == "muse" {
            assert_eq!(spec["securityContext"]["runAsUser"], 0);
            assert_eq!(spec["securityContext"]["runAsNonRoot"], false);
            assert_eq!(writer_security["privileged"], true);
            assert!(writer_security["capabilities"]["add"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c == "NET_ADMIN"));
        } else {
            assert_eq!(spec["securityContext"]["runAsUser"], 1000);
            assert_eq!(spec["securityContext"]["runAsNonRoot"], true);
            assert!(writer_security.get("privileged").is_none());
        }
        let volumes = spec["volumes"].as_array().unwrap();
        assert!(volumes
            .iter()
            .any(|v| v["persistentVolumeClaim"]["claimName"]
                == format!("forge-{name}-proxy-smoke-workspace")));
        let grant = format!("forge-{name}-writer-grant");
        assert!(volumes.iter().any(|v| v["configMap"]["name"] == grant));
        get("ConfigMap", &grant);
        for policy in [
            format!("forge-workspace-writer-{name}"),
            format!("forge-{name}-workspace-pods"),
        ] {
            let bound = &get("ValidatingAdmissionPolicyBinding", &policy)["spec"];
            assert_eq!(bound["validationActions"], serde_json::json!(["Deny"]));
            assert_eq!(bound["paramRef"]["name"], param);
            assert_eq!(bound["paramRef"]["parameterNotFoundAction"], "Deny");
            assert_eq!(
                get("ValidatingAdmissionPolicy", &policy)["spec"]["failurePolicy"],
                "Fail"
            );
        }
    }
    let rules = get("Role", "forge-workspace-supervisor")["rules"]
        .as_array()
        .unwrap();
    assert!(rules.iter().all(
        |r| r["resources"].as_array().unwrap().iter().all(|k| matches!(
            k.as_str(),
            Some("jobs" | "pods" | "configmaps" | "podtemplates")
        ))
    ));
    for r in rules
        .iter()
        .filter(|r| r["verbs"].as_array().unwrap().iter().any(|v| v == "update"))
    {
        assert_eq!(r["resources"], serde_json::json!(["configmaps"]));
        assert_eq!(r["resourceNames"].as_array().unwrap().len(), 4);
    }
    let sup_pod = &get("Deployment", "forge-workspace-supervisor")["spec"]["template"]["spec"];
    assert_eq!(
        sup_pod["initContainers"][0]["name"],
        "stage-supervisor-tools"
    );
    assert_eq!(
        sup_pod["containers"][0]["command"],
        serde_json::json!([
            "/run/forge-tools/forge-workspace-control",
            "--supervise"
        ])
    );
}
