use super::*;
use crate::publication::publication_config::parse_config;
use crate::worker::config::WorkerConfig;
use crate::worker::config_profile::{AccountConfig, DatabaseConfig};
use std::path::PathBuf;

pub(crate) fn config() -> PublicationConfig {
    let worker = WorkerConfig {
        worker_id: "worker-1".to_string(),
        owner: "leonardo".to_string(),
        database: DatabaseConfig {
            host: PathBuf::from("/run/postgresql"),
            port: 5432,
            name: "forge_agent".to_string(),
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
        profiles: Vec::new(),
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
    };
    parse_config(
        &json!({
            "worker_config": "/srv/worker.json",
            "repositories": {"homelab": "roachmaster/homelab"},
            "github_config_dir": "/home/forge/.config/gh",
        }),
        &worker,
        None,
    )
    .expect("config")
}

pub(crate) fn job() -> Value {
    json!({
        "publication_id": "123e4567-e89b-42d3-a456-426614174000",
        "task_id": "123e4567-e89b-42d3-a456-426614174001",
        "attempt_id": "123e4567-e89b-42d3-a456-426614174002",
        "lease_token": "123e4567-e89b-42d3-a456-426614174003",
        "review_id": "123e4567-e89b-42d3-a456-426614174004",
        "plan_decision_id": "123e4567-e89b-42d3-a456-426614174005",
        "project_alias": "homelab",
        "base_revision": "a".repeat(40),
        "workspace_digest": "b".repeat(64),
        "status": "checking",
        "candidate_commit": "c".repeat(40),
        "gate_manifest_sha256": "d".repeat(64),
    })
}

#[test]
fn validate_job_accepts_a_checking_publication() {
    assert!(validate_job(&config(), &job()).is_ok());
}

#[test]
fn validate_job_rejects_prepopulated_receipts() {
    let mut value = job();
    value["pr_url"] = json!("https://github.com/roachmaster/homelab/pull/1");
    assert_eq!(
        validate_job(&config(), &value).unwrap_err().code(),
        "publication_requires_reconciliation"
    );
}

#[test]
fn validate_job_requires_authorization() {
    let mut value = job();
    value["plan_decision_id"] = Value::Null;
    assert_eq!(
        validate_job(&config(), &value).unwrap_err().code(),
        "publication_scope_not_authorized"
    );
    value["direct_implementation"] = json!(true);
    assert!(validate_job(&config(), &value).is_ok());
}

#[path = "orchestration_tests/mod.rs"]
mod orchestration;
