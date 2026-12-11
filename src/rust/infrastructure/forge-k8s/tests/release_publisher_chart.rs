//! Publisher chart contract for build ownership and PVC access.

const PUBLISHER: &str = include_str!(
    "../../../../resources/deploy/k8s/charts/forge-runtime-build/templates/publisher.yaml"
);

#[test]
fn publisher_chart_uses_separate_claims_and_a_tool_only_base() {
    for declaration in [
        "claimName: forge-release-binaries",
        "claimName: forge-release-web",
        "mountPath: /global-release}",
        "mountPath: /global-release-web}",
        "image: localhost/forge-base:latest",
        "imagePullPolicy: Never",
        "automountServiceAccountToken: false",
        "name: compile-publisher",
        "\"--locked\", \"--offline\", \"--release\"",
        "secretKeyRef:",
    ] {
        assert!(PUBLISHER.contains(declaration), "{declaration}");
    }
    let (_, init) = PUBLISHER.split_once("initContainers:").unwrap();
    let (init, _) = init.split_once("\n      containers:").unwrap();
    assert!(!init.contains("mountPath: /global-release"));
    assert!(!init.contains("FORGE_RELEASE_PUBLISH_TOKEN"));
}

#[test]
#[ignore = "requires the installed Helm client"]
fn helm_renders_publisher_and_preserves_single_role_builds() {
    use forge_clients::process::{ProcessService, SystemProcessClient};
    use forge_core::task::Task;
    use forge_k8s::{
        config::K8sConfig,
        helm::tasks::{HelmTemplateInput, HelmTemplateTask},
        port::CliHelmClient,
    };
    use std::path::PathBuf;
    use std::sync::Arc;
    let mut helm = K8sConfig::default().helm;
    helm.chart_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../resources/deploy/k8s/charts")
        .canonicalize()
        .unwrap();
    let process = Arc::new(ProcessService::from_io(SystemProcessClient::default()));
    let task = HelmTemplateTask::new(helm.clone(), CliHelmClient::new(helm, process));
    let mut input = HelmTemplateInput {
        release: "forge-build".into(),
        namespace: "cicd".into(),
        chart_dir: "forge-runtime-build".into(),
        values_files: vec![],
        set_values: [
            ("sourceCommit", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
            ("sourcePath", "/mnt/data/homelab-build/pvc-a/source"),
            ("outputPath", "/mnt/data/homelab-build/pvc-a/output"),
            ("image", "localhost/forge-base:latest"),
        ]
        .into_iter()
        .map(|(key, value)| (key.into(), value.into()))
        .collect(),
        set_string_values: Default::default(),
    };
    let legacy = task.run(input.clone()).unwrap().manifest_yaml;
    assert!(legacy.contains("forge-proxy-main-build-"));
    assert!(!legacy.contains("forge-release-web"));
    for (key, value) in [
        ("role", "release-publisher"),
        ("publisher.promotionSeq", "148"),
        ("publisher.abiEpoch", "12"),
        ("publisher.minCompatibleAbiEpoch", "12"),
        ("publisher.dispatchOrigin", "https://runner.example"),
        ("publisher.dispatchSecret", "release-publish"),
    ] {
        input.set_values.insert(key.into(), value.into());
    }
    let publisher = task.run(input.clone()).unwrap().manifest_yaml;
    assert!(publisher.contains("name: forge-release-publisher-148-aaaaaaaa"));
    assert!(publisher.contains("claimName: forge-release-binaries"));
    assert!(publisher.contains("claimName: forge-release-web"));
    assert!(publisher.contains("\"artifact\":\"forge-github-observer\""));
    assert!(publisher.contains("\"roles\":[\"github-observer\"]"));
    assert!(!publisher.contains("forge-proxy-main-build-"));
    input.namespace = "database".into();
    assert!(task.run(input).is_err());
}
