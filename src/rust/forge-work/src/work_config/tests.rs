use super::*;
use crate::canonical::{canonical_json, sha256_hex};

fn sample() -> Value {
    json!({
        "owner": "forge-owner",
        "allowed_projects": ["homelab"],
        "allowed_modes": ["plan", "review", "implement"],
        "profiles": {
            "codex-author": {
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": "forge-coding-v10",
            },
            "plain": {
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": "forge-local-v1",
            },
        },
    })
}

fn repair_sample() -> Value {
    let mut value = sample();
    value["profiles"]["codex-author"]["branch"] = json!("feature/codex");
    value["profiles"]["codex-primary"] =
        json!({"backend":"codex","model":"gpt-5","resource_profile":"forge-coding-v10"});
    value["profiles"]["grok-primary"] = json!({"backend":"grok","model":"fixture","resource_profile":"forge-coding-v10","branch":"feature/grok","execution_enabled":true});
    value["project_workflows"] =
        json!({"homelab":{"author_profile":"grok-primary","reviewer_profile":"codex-primary"}});
    value["workflow_policy_compatibility"] = json!("forge-frozen-workflow-roles-v1");
    value["delivery_enabled"] = json!(true);
    value["delivery_repair_projects"] = json!(["homelab"]);
    value
}

fn author_options_sample() -> Value {
    let mut raw = repair_sample();
    raw["profiles"]["agy-primary"] = json!({"backend":"antigravity","model":"fixture","resource_profile":"forge-coding-v10","branch":"feature/agy"});
    raw["project_workflows"]["homelab"]["additional_author_profiles"] = json!(["agy-primary"]);
    raw
}

#[test]
fn additional_author_freezes_only_selected_roles_and_leaves_default_and_repairs_intact() {
    let legacy = parse_work_config(&repair_sample()).unwrap();
    let mut raw = author_options_sample();
    raw["delivery_repair_authors"] = json!({"homelab":"codex-author"});
    let selected = parse_work_config(&raw).unwrap();
    let snapshot = |config: &WorkApiConfig, author: &str| {
        config
            .project_workflow("homelab")
            .unwrap()
            .for_author(author)
            .unwrap()
            .snapshot(config, &config.repair_policy, &native_policy_matches)
            .unwrap()
    };
    assert_eq!(
        snapshot(&legacy, "grok-primary"),
        snapshot(&selected, "grok-primary")
    );
    let extra = snapshot(&selected, "agy-primary");
    assert_eq!(extra["author_profile"], "agy-primary");
    assert_eq!(extra["reviewer_profile"], "codex-primary");
    assert_ne!(
        extra["policy_digest"],
        snapshot(&legacy, "grok-primary")["policy_digest"]
    );
    assert!(extra.get("additional_author_profiles").is_none());
    assert_eq!(
        selected
            .delivery_repair_workflow("homelab")
            .unwrap()
            .author_profile,
        "codex-author"
    );
    assert!(selected
        .workflow_snapshot(
            "homelab",
            "plan",
            "agy-primary",
            extra["policy_digest"].as_str(),
            None,
            &|_, _, _| None
        )
        .unwrap()
        .is_some());
    assert!(selected
        .workflow_snapshot(
            "homelab",
            "plan",
            "agy-primary",
            snapshot(&legacy, "grok-primary")["policy_digest"].as_str(),
            None,
            &|_, _, _| None
        )
        .is_err());
    assert!(legacy
        .workflow_snapshot(
            "homelab",
            "plan",
            "agy-primary",
            extra["policy_digest"].as_str(),
            None,
            &|_, _, _| None
        )
        .is_err());
    raw["project_workflows"]["homelab"]["additional_author_profiles"] = json!([]);
    assert!(parse_work_config(&raw)
        .unwrap()
        .project_workflow("homelab")
        .unwrap()
        .additional_author_profiles
        .is_empty());
}

#[test]
fn additional_authors_reject_unknown_duplicate_default_reviewer_external_disabled_and_unowned() {
    for aliases in [
        json!(["unknown"]),
        json!(["agy-primary", "agy-primary"]),
        json!(["grok-primary"]),
        json!(["codex-primary"]),
        json!(null),
        json!("agy-primary"),
    ] {
        let mut raw = author_options_sample();
        raw["project_workflows"]["homelab"]["additional_author_profiles"] = aliases;
        assert!(parse_work_config(&raw).is_err());
    }
    for (field, value) in [
        ("execution_enabled", json!(false)),
        ("branch", json!("forge/agent/agy-primary")),
        ("branch", json!("feature/grok")),
        ("resource_profile", json!("forge-local-v1")),
        ("quota_handoff_profile", json!("codex-primary")),
    ] {
        let mut raw = author_options_sample();
        raw["profiles"]["agy-primary"][field] = value;
        assert!(parse_work_config(&raw).is_err(), "{field}");
    }
    let mut raw = author_options_sample();
    raw["profiles"]["agy-primary"] = json!({"backend":"muse","model":"external-runner","resource_profile":"forge-external-db-v2","execution_enabled":true,"branch":"feature/agy"});
    let mut unselected_external = raw.clone();
    unselected_external["project_workflows"]["homelab"]["additional_author_profiles"] = json!([]);
    assert!(parse_work_config(&unselected_external).is_ok());
    assert!(parse_work_config(&raw).is_err());
}

#[test]
fn repair_author_is_private_derived_policy_and_preserves_old_intents() {
    let legacy = parse_work_config(&repair_sample()).unwrap();
    assert!(legacy.delivery_repair_authors.is_empty());
    let mut value = repair_sample();
    value["delivery_repair_authors"] = json!({"homelab":"codex-author"});
    let config = parse_work_config(&value).unwrap();
    assert_eq!(
        config.project_workflow("homelab").unwrap().author_profile,
        "grok-primary"
    );
    let derived = config.delivery_repair_workflow("homelab").unwrap();
    assert_eq!(derived.author_profile, "codex-author");
    assert_eq!(derived.reviewer_profile, "codex-primary");
    let snapshot = derived
        .snapshot(&config, &config.repair_policy, &native_policy_matches)
        .unwrap();
    let selected = config
        .delivery_submission_config(
            "homelab",
            "codex-author",
            snapshot["policy_digest"].as_str(),
        )
        .unwrap();
    assert_eq!(
        selected.project_workflow("homelab").unwrap().author_profile,
        "codex-author"
    );
    let normal = legacy
        .project_workflow("homelab")
        .unwrap()
        .snapshot(&legacy, &legacy.repair_policy, &native_policy_matches)
        .unwrap();
    let selected = config
        .delivery_submission_config("homelab", "grok-primary", normal["policy_digest"].as_str())
        .unwrap();
    assert_eq!(
        selected.project_workflow("homelab").unwrap().author_profile,
        "grok-primary"
    );
    assert_eq!(
        normal,
        selected
            .project_workflow("homelab")
            .unwrap()
            .snapshot(&selected, &selected.repair_policy, &native_policy_matches)
            .unwrap()
    );
    assert!(config
        .delivery_submission_config("other", "codex-author", None)
        .is_err());
    let mut disabled = config;
    disabled.delivery_enabled = false;
    assert!(disabled
        .delivery_submission_config(
            "homelab",
            "codex-author",
            snapshot["policy_digest"].as_str()
        )
        .is_err());
}

#[test]
fn repair_author_requires_current_independent_owned_role() {
    for author in [json!("missing"), json!("codex-primary"), json!(false)] {
        let mut value = repair_sample();
        value["delivery_repair_authors"] = json!({"homelab":author});
        assert!(parse_work_config(&value).is_err());
    }
    for (field, setting) in [
        ("branch", json!("forge/agent/codex-author")),
        ("execution_enabled", json!(false)),
        ("quota_handoff_profile", json!("codex-primary")),
    ] {
        let mut value = repair_sample();
        value["delivery_repair_authors"] = json!({"homelab":"codex-author"});
        value["profiles"]["codex-author"][field] = setting;
        assert!(parse_work_config(&value).is_err(), "{field}");
    }
    let mut value = repair_sample();
    value["delivery_repair_authors"] = json!({"homelab":"codex-author"});
    value["workflow_policy_compatibility"] = json!("strict-defaults-v1");
    assert!(parse_work_config(&value).is_err());
}

#[test]
fn parse_and_resolve() {
    let config = parse_work_config(&sample()).expect("config parses");
    assert_eq!(config.owner, "forge-owner");
    assert_eq!(config.max_pending, 32);
    let native = config
        .resolve_recipe("codex-author", "plan")
        .expect("native recipe");
    assert_eq!(native.version, 2);
    assert_eq!(
        native.policy_digest.as_deref(),
        Some(NATIVE_POLICY_DIGESTS[0])
    );
    // The digest is the canonical sha256 of the recipe document.
    assert_eq!(
        native.digest,
        sha256_hex(canonical_json(&native.to_dict()).as_bytes())
    );
    let plain = config.resolve_recipe("plain", "plan").expect("v1 recipe");
    assert_eq!(plain.version, 1);
    assert!(plain.policy_digest.is_none());
    assert!(config.resolve_recipe("missing", "plan").is_none());
    assert!(config.resolve_recipe("plain", "bogus").is_none());
    let author = config.profile("codex-author").expect("profile");
    // No explicit branch in config: Python's default is always
    // forge/agent/<slug>; the owned feature/* table only
    // constrains explicitly configured branches.
    assert_eq!(author.branch, "forge/agent/codex-author");
    assert!(author.execution_enabled);
}

#[test]
fn parse_rejects_bad_keys_and_duplicates() {
    let mut bad = sample();
    bad["surprise"] = json!(true);
    assert!(parse_work_config(&bad).is_err());
    let mut dup = sample();
    dup["allowed_projects"] = json!(["homelab", "homelab"]);
    assert!(parse_work_config(&dup).is_err());
}

#[test]
fn branch_helpers() {
    assert_eq!(
        default_agent_branch("new-agent").expect("branch"),
        "forge/agent/new-agent"
    );
    assert_eq!(
        canonical_profile_slug("Claude_DB.Primary").expect("slug"),
        "claude_db.primary"
    );
    assert!(canonical_profile_slug("has spaces").is_err());
    assert!(validate_git_branch_name("forge/task-x").is_ok());
    assert!(validate_persistent_branch("forge/task-x", false).is_err());
    assert!(validate_profile_branch("muse-primary", "feature/codex", false).is_err());
    assert_eq!(
        validate_profile_branch("muse-primary", "feature/muse", false).expect("branch"),
        "feature/muse"
    );
}

#[test]
fn repair_policy_freeze() {
    let frozen = freeze_repair_policy(&json!({"max_rounds": 3})).expect("frozen");
    assert_eq!(frozen["max_rounds"], json!(3));
    assert_eq!(frozen["max_stagnant_rounds"], json!(AGENT_RETRY_LIMIT));
    assert!(freeze_repair_policy(&json!({"max_rounds": 21})).is_err());
    assert!(freeze_repair_policy(&json!({"unknown": 1})).is_err());
}
