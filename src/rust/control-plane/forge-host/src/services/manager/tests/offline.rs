//! Inventory grammar and process-client checks.

use super::super::inventory::{valid_drop_in, valid_service_name};
use super::super::{load_inventory, subprocess_run_with, Service};
use forge_clients::process::{EnvPolicy, StdinPolicy, TimeoutPolicy};
use serde_yaml_ng::Value as Yaml;
use std::path::PathBuf;

#[test]
fn name_grammars() {
    assert!(valid_service_name("forge-agent-runner.service"));
    assert!(!valid_service_name("-bad.service"));
    assert!(!valid_service_name("no-suffix"));
    assert!(valid_drop_in("40-forge.conf"));
    assert!(!valid_drop_in("bad.txt"));
}

#[test]
fn inventory_rejects_duplicate_listeners() {
    let directory = std::env::temp_dir().join(format!("forge-services-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("inventory.yaml");
    std::fs::write(
        &path,
        "components:\n  - id: a\n    placement: mission-control\n    listener: '127.0.0.1:9000'\n  - id: b\n    placement: mission-control\n    listener: '127.0.0.1:9000'\n",
    )
    .unwrap();
    assert!(load_inventory(&path).is_err());
    std::fs::write(
        &path,
        "components:\n  - id: a\n    placement: mission-control\n    listener: '127.0.0.1:9000'\n",
    )
    .unwrap();
    assert_eq!(load_inventory(&path).unwrap().len(), 1);
    std::fs::remove_dir_all(&directory).ok();
}

#[test]
fn service_from_component_validates() {
    let item: Yaml = serde_yaml_ng::from_str(
        "id: runner\nplacement: mission-control\nservice: forge-runner.service\nlifecycle:\n  drop_ins: [40-forge.conf]\nlistener: '127.0.0.1:9001'\n",
    )
    .unwrap();
    let service = Service::from_component(&item).unwrap();
    assert_eq!(service.unit, "forge-runner.service");
    assert_eq!(
        service.paths(),
        vec![
            PathBuf::from("forge-runner.service"),
            PathBuf::from("forge-runner.service.d/40-forge.conf")
        ]
    );
}

#[test]
fn subprocess_run_with_translates_request_and_checks_exit() {
    let double = forge_clients::process::boot::memory::MemoryProcessClient::allowing_unbounded();
    double.push_exit(0, b"ActiveState=active\n", b"");
    double.push_exit(3, b"", b"failed");

    let argv = vec!["systemctl".into(), "show".into(), "forge.service".into()];
    let out = subprocess_run_with(&double, &argv).unwrap();
    assert_eq!(out, "ActiveState=active\n");

    let err = subprocess_run_with(&double, &argv).unwrap_err();
    assert!(err.0.contains("exited with"));

    let recorded = double.recorded_requests();
    assert_eq!(recorded.len(), 2);
    assert_eq!(recorded[0].argv, argv);
    assert_eq!(recorded[0].env, EnvPolicy::Inherit);
    assert_eq!(recorded[0].stdin, StdinPolicy::Null);
    assert_eq!(recorded[0].timeout, TimeoutPolicy::Unbounded);
}
