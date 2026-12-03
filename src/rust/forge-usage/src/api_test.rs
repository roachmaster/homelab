use super::*;
use crate::store::UsageProfileInfo;
use serde_json::json;
use std::collections::BTreeMap;

fn config() -> UsageConfig {
    let mut profiles = BTreeMap::new();
    profiles.insert(
        "codex-primary".to_string(),
        UsageProfileInfo {
            label: "Codex".to_string(),
            backend: "codex".to_string(),
            model: "gpt-5".to_string(),
        },
    );
    UsageConfig {
        owner: "homelab".to_string(),
        allowed_projects: vec!["homelab".to_string()],
        profiles,
    }
}

struct StubStore;

impl UsageReadStore for StubStore {
    fn overview(
        &self,
        project_alias: &str,
        _profiles: Option<&[String]>,
    ) -> Result<Value, UsageStoreError> {
        Ok(json!({
            "project_alias": project_alias,
            "providers": [{
                "alias": "codex-primary", "label": "Codex", "provider": "codex",
                "model": "gpt-5", "worker_state": "idle", "active_task_id": null,
                "snapshot_state": "unknown", "observed_at": null,
                "source": "unobserved", "version": "unknown", "last_error": null,
                "refresh_pending": false,
                "allowance": {"state": "unknown", "reason": null,
                              "ordinary_usage_allowed": null, "buckets": []},
                "jobs": {"scope": "forge_project", "input_tokens": null,
                         "output_tokens": null, "cached_input_tokens": null,
                         "total_tokens": null, "known_attempts": 0,
                         "unknown_attempts": 0, "elapsed_ms": null},
                "account_activity": {"state": "unknown", "lifetime_tokens": null, "daily": []},
            }],
        }))
    }

    fn request_refresh(
        &self,
        project_alias: &str,
        _agent_profile: Option<&str>,
    ) -> Result<Value, UsageStoreError> {
        Ok(json!({
            "project_alias": project_alias,
            "refresh_id": "123e4567-e89b-12d3-a456-426614174000",
            "profiles": ["codex-primary"], "coalesced": true,
        }))
    }
}

#[test]
fn decode_and_dispatch() {
    let body = json!({"kind": "usage_overview", "request_id": "req-1",
                      "project_alias": "homelab"});
    let command = decode(UsageDestination::Overview, "req-1", &body).unwrap();
    assert_eq!(
        command,
        UsageCommand::Overview {
            project_alias: "homelab".to_string()
        }
    );
    assert!(decode(UsageDestination::Overview, "other", &body).is_err());
    let service = UsageService::new(config(), Arc::new(StubStore)).unwrap();
    let (status, body) = dispatch(
        UsageDestination::Overview,
        "req-1",
        &command,
        Some(&service),
    )
    .unwrap();
    assert_eq!(status, 200);
    assert_eq!(body["event"]["kind"], json!("usage_overview"));
    assert_eq!(
        body["event"]["providers"][0]["alias"],
        json!("codex-primary")
    );
    let refresh_body = json!({"kind": "usage_refresh", "request_id": "req-2",
                              "project_alias": "homelab"});
    let command = decode(UsageDestination::Refresh, "req-2", &refresh_body).unwrap();
    let (status, body) =
        dispatch(UsageDestination::Refresh, "req-2", &command, Some(&service)).unwrap();
    assert_eq!(status, 202);
    assert_eq!(body["event"]["kind"], json!("usage_refresh_queued"));
    assert_eq!(body["event"]["coalesced"], json!(true));
}

#[test]
fn failed_mapping() {
    let (status, body) = failed(Some("r"), &RejectedError::new(403, "denied"));
    assert_eq!(status, 403);
    assert_eq!(body["event"]["code"], json!("denied"));
    let (status, body) = failed(None, &RejectedError::new(500, "boom"));
    assert_eq!(status, 503);
    assert_eq!(body, json!({"error": "invalid_request"}));
    let (status, _) = failed(Some("r"), &RejectedError::new(404, "not_found"));
    assert_eq!(status, 404);
}

#[test]
fn handles_and_destination() {
    assert!(handles("ide.usage.overview"));
    assert!(!handles("ide.chat.history"));
    assert_eq!(
        destination("ide.usage.detail").unwrap(),
        UsageDestination::Detail
    );
    assert!(destination("ide.usage.nope").is_err());
}
