use super::*;
use forge_work_worker::config_profile::{AccountConfig, DatabaseConfig, WorkerProfile};
use serde_json::json;

fn worker() -> WorkerConfig {
    WorkerConfig {
        worker_id: "worker-1".to_string(),
        owner: "owner".to_string(),
        database: DatabaseConfig {
            host: PathBuf::from("/run/postgresql"),
            port: 5432,
            name: "forge".to_string(),
            user: "forge".to_string(),
            reconciler_user: "forge_coding_reconciler".to_string(),
            passfile: None,
        },
        account: AccountConfig {
            user: "forge".to_string(),
            uid: 1000,
            gid: 1000,
            home: PathBuf::from("/home/forge"),
        },
        workspace_root: PathBuf::from("/srv/workspaces"),
        state_root: PathBuf::from("/srv/state"),
        projects: vec![("homelab".to_string(), PathBuf::from("/srv/homelab"))],
        profiles: vec![WorkerProfile::new(
            "codex-primary".to_string(),
            "codex".to_string(),
            "gpt".to_string(),
            vec!["plan".to_string()],
            None,
            Vec::new(),
            None,
        )
        .unwrap()],
        binaries: Vec::new(),
        allow_implement: false,
        usage: None,
        autonomous_projects: vec!["homelab".to_string()],
        codex_session_ttl_seconds: 3600,
        usage_only_profiles: Vec::new(),
        external_reviews: false,
        grok_transport: "headless-v1".to_string(),
        resource_profile: "forge-native".to_string(),
        build_results_root: None,
        source_path: None,
    }
}

fn base_raw() -> Value {
    json!({
        "worker_config": "/srv/worker.json",
        "repositories": {"homelab": "roachmaster/homelab"},
        "github_config_dir": "/home/forge/.config/gh",
    })
}

#[test]
fn minimal_config_parses_with_defaults() {
    let config = parse_config(&base_raw(), &worker(), None).unwrap();
    assert_eq!(config.jenkins_verification_profile, LEGACY_PROFILE);
    assert_eq!(config.checks.len(), 3);
    assert!(!config.merge_enabled);
    assert_eq!(config.state_root(), PathBuf::from("/srv/state/publication"));
    assert_eq!(config.required_hosted_checks[2][2], "browser-harness");
    assert!(config.resolved_branch_policy().is_ok());
}

#[test]
fn field_set_and_grants_are_strict() {
    let mut raw = base_raw();
    raw["surprise"] = json!(true);
    assert_eq!(
        parse_config(&raw, &worker(), None).unwrap_err(),
        "Invalid publication configuration fields"
    );
    let mut raw = base_raw();
    raw["repositories"] = json!({"homelab": "roachmaster/homelab.git"});
    assert_eq!(
        parse_config(&raw, &worker(), None).unwrap_err(),
        "Invalid publication repository grant"
    );
    let mut raw = base_raw();
    raw["github_config_dir"] = json!("/elsewhere/gh");
    assert_eq!(
        parse_config(&raw, &worker(), None).unwrap_err(),
        "Publisher uses only the existing configured GitHub account"
    );
}

#[test]
fn jenkins_requires_frozen_exact_suite() {
    let mut raw = base_raw();
    raw["hosted_provider"] = json!("jenkins");
    let error = parse_config(&raw, &worker(), None).unwrap_err();
    assert_eq!(
        error,
        "Jenkins verification requires explicit delivery configuration"
    );
    raw["jenkins_delivery_config"] = json!("/srv/delivery.json");
    // Legacy plan checks are the defaults, so the suite matches and retains real-browser.
    let config = parse_config(&raw, &worker(), None).unwrap();
    assert_eq!(
        config.jenkins_delivery_config,
        Some(PathBuf::from("/srv/delivery.json"))
    );
    assert_eq!(config.required_hosted_checks[2][2], "real-browser");
}
