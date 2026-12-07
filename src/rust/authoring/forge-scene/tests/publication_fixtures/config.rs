//! Boot the publication worker with an owned canonical worktree and local state.
use forge_work::publication::publication_config::{
    parse_config as parse_pub_config, PublicationConfig,
};
use forge_work::worker::config::WorkerConfig;
use forge_work::worker::config_profile::{AccountConfig, DatabaseConfig};
use serde_json::json;
use std::path::{Path, PathBuf};

pub(super) fn build_worker_and_pub_config(root: &Path) -> (WorkerConfig, PublicationConfig) {
    let canonical = root.join("canonical");
    let home = root.join("home");
    let workspaces = root.join("workspaces");
    let state = root.join("state");
    for dir in [&canonical, &home, &workspaces, &state] {
        std::fs::create_dir_all(dir).expect("create temp dir");
    }
    let worker = WorkerConfig {
        worker_id: "pub-worker-1".to_string(),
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
            home: home.clone(),
        },
        workspace_root: workspaces,
        state_root: state,
        projects: vec![("homelab".to_string(), canonical)],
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
    let raw = json!({
        "worker_config": "/srv/worker.json",
        "repositories": {"homelab": "roachmaster/homelab"},
        "github_config_dir": home.join(".config/gh").to_string_lossy(),
        "merge_enabled": true,
    });
    let pub_cfg = parse_pub_config(&raw, &worker, None).expect("valid publication config");
    std::fs::create_dir_all(pub_cfg.state_root()).expect("create publication state root");
    (worker, pub_cfg)
}
