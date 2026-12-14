//! Stage-1 contract test verifying that every `ownedRelease.services` role
//! binary (plus `forge-branch-guardian` and `forge-github-ingress`) is declared
//! in `forge-runtime-build/values.yaml` `publisher.targets` and rendered into
//! the immutable release publisher `build.yaml` ConfigMap.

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
use serde_yaml_ng::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
    sync::Arc,
};

fn repo_root() -> PathBuf {
    let raw = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    fs::canonicalize(&raw).expect("canonicalize repo root")
}

/// Extract the authoritative `role -> binary` mapping from `forge-runtime/templates/_helpers.tpl`.
fn parse_runtime_role_binaries(helpers_tpl: &str) -> BTreeMap<String, String> {
    let roles_line = helpers_tpl
        .lines()
        .find(|line| line.contains("$roles := dict"))
        .expect("forge-runtime/_helpers.tpl must define $roles := dict");
    let mut map = BTreeMap::new();
    let mut rest = roles_line;
    while let Some(dict_idx) = rest.find("(dict ") {
        let before = &rest[..dict_idx];
        let role = before
            .rsplit('"')
            .nth(1)
            .expect("role name before (dict ...)");
        let after = &rest[dict_idx..];
        let end = after.find(')').expect("closing paren for role dict");
        let block = &after[..end];
        let bin_marker = "\"binary\" \"";
        let bin_start =
            block.find(bin_marker).expect("binary entry in role dict") + bin_marker.len();
        let bin_end = block[bin_start..]
            .find('"')
            .expect("closing quote for binary name");
        let binary = &block[bin_start..bin_start + bin_end];
        map.insert(role.to_owned(), binary.to_owned());
        rest = &after[end + 1..];
    }
    assert!(
        !map.is_empty(),
        "parsed zero role->binary entries from _helpers.tpl"
    );
    map
}

/// Verify that every role in `ownedRelease.services` has a matching entry in
/// `publisher.targets` carrying both the role name and the expected role binary.
fn verify_publisher_targets_cover_owned_roles(
    runtime_values: &Value,
    publisher_values: &Value,
    role_binaries: &BTreeMap<String, String>,
) -> Result<(), Vec<String>> {
    let services = runtime_values["ownedRelease"]["services"]
        .as_mapping()
        .expect("forge-runtime/values.yaml must declare ownedRelease.services mapping");
    assert!(
        !services.is_empty(),
        "ownedRelease.services must not be empty"
    );

    let targets = publisher_values["publisher"]["targets"]
        .as_sequence()
        .expect("forge-runtime-build/values.yaml must declare publisher.targets sequence");

    let mut targets_by_role: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for target in targets {
        let artifact = target["artifact"]
            .as_str()
            .expect("publisher target must specify string artifact");
        let roles = target["roles"]
            .as_sequence()
            .expect("publisher target must specify roles list");
        for role in roles {
            let role_name = role.as_str().expect("publisher target role must be string");
            targets_by_role
                .entry(role_name.to_owned())
                .or_default()
                .insert(artifact.to_owned());
        }
    }

    let mut errors = Vec::new();
    for (role_key, _) in services {
        let role = role_key
            .as_str()
            .expect("ownedRelease.services key must be string");
        let Some(expected_binary) = role_binaries.get(role) else {
            errors.push(format!(
                "ownedRelease role `{role}` is missing from forge-runtime/_helpers.tpl $roles map"
            ));
            continue;
        };
        match targets_by_role.get(role) {
            None => errors.push(format!(
                "ownedRelease role `{role}` (binary `{expected_binary}`) is missing from publisher.targets"
            )),
            Some(artifacts) if !artifacts.contains(expected_binary) => errors.push(format!(
                "ownedRelease role `{role}` expects artifact `{expected_binary}` in publisher.targets, found {artifacts:?}"
            )),
            Some(_) => {}
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

#[test]
fn every_owned_release_role_binary_is_present_in_publisher_targets() {
    let charts = repo_root().join("src/resources/deploy/k8s/charts");
    let runtime_values: Value = serde_yaml_ng::from_str(
        &fs::read_to_string(charts.join("forge-runtime/values.yaml"))
            .expect("read forge-runtime/values.yaml"),
    )
    .expect("parse forge-runtime/values.yaml");
    let publisher_values: Value = serde_yaml_ng::from_str(
        &fs::read_to_string(charts.join("forge-runtime-build/values.yaml"))
            .expect("read forge-runtime-build/values.yaml"),
    )
    .expect("parse forge-runtime-build/values.yaml");
    let helpers_tpl = fs::read_to_string(charts.join("forge-runtime/templates/_helpers.tpl"))
        .expect("read forge-runtime/templates/_helpers.tpl");
    let role_binaries = parse_runtime_role_binaries(&helpers_tpl);

    verify_publisher_targets_cover_owned_roles(&runtime_values, &publisher_values, &role_binaries)
        .unwrap_or_else(|errors| {
            panic!(
                "publisher.targets parity check failed:\n  - {}",
                errors.join("\n  - ")
            )
        });

    // Explicitly pin the two D1-remediated roles and binaries.
    let services = runtime_values["ownedRelease"]["services"]
        .as_mapping()
        .unwrap();
    for (role, artifact) in [
        ("branch-guardian", "forge-branch-guardian"),
        ("github-ingress", "forge-github-ingress"),
    ] {
        assert!(
            services.contains_key(Value::String(role.into())),
            "ownedRelease.services must declare `{role}`"
        );
        let targets = publisher_values["publisher"]["targets"]
            .as_sequence()
            .unwrap();
        let entry = targets
            .iter()
            .find(|t| t["artifact"].as_str() == Some(artifact))
            .unwrap_or_else(|| panic!("publisher.targets missing artifact `{artifact}`"));
        assert_eq!(entry["workspace"].as_str(), Some("infrastructure"));
        assert_eq!(entry["package"].as_str(), Some("forge-host"));
        assert_eq!(entry["no_default_features"].as_bool(), Some(true));
        let roles: Vec<&str> = entry["roles"]
            .as_sequence()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(
            roles.contains(&role),
            "publisher target `{artifact}` must list role `{role}`"
        );
        let features: Vec<&str> = entry["features"]
            .as_sequence()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(
            features.contains(&"host"),
            "publisher target `{artifact}` must enable `host` feature"
        );
    }

    // Negative check: removing either D1 target must trip the parity invariant.
    for omitted in ["forge-branch-guardian", "forge-github-ingress"] {
        let mut degraded = publisher_values.clone();
        degraded["publisher"]["targets"]
            .as_sequence_mut()
            .unwrap()
            .retain(|t| t["artifact"].as_str() != Some(omitted));
        let err =
            verify_publisher_targets_cover_owned_roles(&runtime_values, &degraded, &role_binaries)
                .expect_err("parity check must fail when an ownedRelease binary is omitted");
        assert!(
            err.iter().any(|msg| msg.contains(omitted)),
            "expected error mentioning `{omitted}`, got {err:?}"
        );
    }
}

#[test]
fn helm_rendered_publisher_build_yaml_includes_all_owned_release_binaries() {
    let charts = repo_root().join("src/resources/deploy/k8s/charts");
    let runtime_values: Value = serde_yaml_ng::from_str(
        &fs::read_to_string(charts.join("forge-runtime/values.yaml")).unwrap(),
    )
    .unwrap();
    let helpers_tpl =
        fs::read_to_string(charts.join("forge-runtime/templates/_helpers.tpl")).unwrap();
    let role_binaries = parse_runtime_role_binaries(&helpers_tpl);

    let mut helm = K8sConfig::default().helm;
    helm.chart_root = charts;
    let process = Arc::new(ProcessService::from_io(SystemProcessClient::new(
        ProcessConfig::default(),
    )));
    let task = HelmTemplateTask::new(helm.clone(), CliHelmClient::new(helm, process));

    let rendered = task
        .run(HelmTemplateInput {
            release: "forge-build".into(),
            namespace: "cicd".into(),
            chart_dir: "forge-runtime-build".into(),
            values_files: vec![],
            set_values: [
                ("role", "release-publisher"),
                ("sourceCommit", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
                ("sourcePath", "/mnt/data/homelab-build/pvc-a/source"),
                ("outputPath", "/mnt/data/homelab-build/pvc-a/output"),
                ("image", "localhost/forge-base:latest"),
                ("publisher.promotionSeq", "9"),
                ("publisher.abiEpoch", "12"),
                ("publisher.minCompatibleAbiEpoch", "12"),
                ("publisher.dispatchOrigin", "http://192.168.4.162:18083"),
                ("publisher.dispatchSecret", "forge-release-publish"),
            ]
            .into_iter()
            .map(|(k, v)| (k.into(), v.into()))
            .collect(),
            set_string_values: BTreeMap::new(),
        })
        .expect("helm template for forge-runtime-build release-publisher must succeed");

    let docs = parse_rendered_documents(&rendered.manifest_yaml).expect("parse rendered YAML");
    let cm = docs
        .iter()
        .find(|d| d["kind"] == "ConfigMap")
        .expect("missing publisher ConfigMap");
    let build_yaml_raw = cm["data"]["build.yaml"]
        .as_str()
        .expect("missing build.yaml in publisher ConfigMap");
    let build_yaml: Value = serde_yaml_ng::from_str(build_yaml_raw).expect("parse build.yaml");
    let mut wrapped = serde_yaml_ng::Mapping::new();
    wrapped.insert(Value::String("publisher".into()), build_yaml);

    verify_publisher_targets_cover_owned_roles(
        &runtime_values,
        &Value::Mapping(wrapped),
        &role_binaries,
    )
    .unwrap_or_else(|errors| {
        panic!(
            "rendered publisher build.yaml missing ownedRelease targets:\n  - {}",
            errors.join("\n  - ")
        )
    });
}
