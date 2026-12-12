//! Render the Mission Control broker through the same Helm client used by Forge.
use forge_clients::process::{Config as ProcessConfig, ProcessService, SystemProcessClient};
use forge_core::task::Task;
use forge_k8s::{
    config::K8sConfig,
    helm::{
        parse::parse_rendered_documents,
        tasks::{HelmTemplateInput, HelmTemplateTask},
    },
    port::CliHelmClient,
};
use std::{path::Path, sync::Arc};
pub fn documents() -> Vec<serde_json::Value> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .find(|dir| dir.join("src/rust/workspaces.yaml").is_file())
        .expect("repository root for the JetStream chart fixture");
    let mut helm = K8sConfig::default().helm;
    helm.chart_root = root.join("src/resources/deploy/k8s/charts");
    helm.kubeconfig_path = None;
    let process = Arc::new(ProcessService::from_io(SystemProcessClient::new(
        ProcessConfig::default(),
    )));
    let result = HelmTemplateTask::new(helm.clone(), CliHelmClient::new(helm, process))
        .run(HelmTemplateInput {
            release: "forge-jetstream".into(),
            namespace: "cicd".into(),
            chart_dir: "forge-jetstream".into(),
            values_files: vec![root.join(
                "src/resources/deploy/k8s/environments/mission-control/forge-jetstream.yaml",
            )],
            set_values: Default::default(),
            set_string_values: Default::default(),
        })
        .unwrap();
    parse_rendered_documents(&result.manifest_yaml)
        .unwrap()
        .into_iter()
        .map(|doc| serde_json::to_value(doc).unwrap())
        .collect()
}
