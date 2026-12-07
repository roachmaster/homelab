use super::*;
use serde_json::json;

fn raw_config() -> Value {
    json!({
        "owner": "leonardo",
        "allowed_projects": ["homelab"],
        "allowed_instances": {
            "primary": {"origin": "https://jenkins.example.com", "hmac_secret_env": "FORGE_JENKINS_SECRET"}
        },
        "allowed_jobs": {"homelab": ["forge-native-candidate", "forge-exact-candidate"]},
        "consumers": [
            {"name": "observer", "handler": "observation", "event_kinds": ["build_completed"]},
            {"name": "audit", "handler": "observation", "enabled": false}
        ]
    })
}

#[test]
fn minimal_config_parses_with_defaults() {
    let config = parse_jenkins_config(&raw_config()).expect("config");
    assert_eq!(config.owner, "leonardo");
    assert_eq!(config.lease_seconds, 30);
    assert_eq!(config.renew_seconds, 10);
    assert_eq!(
        config.instance_origin("primary"),
        Some("https://jenkins.example.com")
    );
    assert!(config.is_job_allowed("homelab", "forge-native-candidate"));
    assert!(!config.is_job_allowed("homelab", "other-job"));
    let subscribed = config.subscribed_consumers("homelab", JenkinsEventKind::BuildCompleted);
    assert_eq!(subscribed.len(), 1);
    assert_eq!(subscribed[0].name, "observer");
    assert!(config
        .subscribed_consumers("homelab", JenkinsEventKind::BuildQueued)
        .is_empty());
}

#[test]
fn strictness_of_keys_duplicates_and_ranges() {
    let mut raw = raw_config();
    raw["surprise"] = json!(true);
    assert!(parse_jenkins_config(&raw).is_err());
    let mut raw = raw_config();
    raw["allowed_projects"] = json!(["homelab", "homelab"]);
    assert_eq!(
        parse_jenkins_config(&raw).unwrap_err(),
        "Duplicate entry in Jenkins allowed_projects"
    );
    let mut raw = raw_config();
    raw["renew_seconds"] = json!(30);
    assert_eq!(
        parse_jenkins_config(&raw).unwrap_err(),
        "Jenkins renew_seconds must be less than lease_seconds"
    );
    let mut raw = raw_config();
    raw["allowed_jobs"] = json!({"other": ["forge-native-candidate"]});
    assert!(parse_jenkins_config(&raw).is_err());
}

#[test]
fn load_rejects_relative_and_control_paths() {
    assert_eq!(
        load_jenkins_config(Some("relative.json")).unwrap_err(),
        "Jenkins configuration path must be absolute"
    );
    assert_eq!(load_jenkins_config(None).unwrap(), None);
    assert_eq!(
        load_jenkins_config(Some("/nonexistent/jenkins.json")).unwrap_err(),
        "Unable to read Jenkins configuration file"
    );
}
