use super::*;
use forge_work::work_config::parse_work_config;

fn config() -> WorkApiConfig {
    parse_work_config(&json!({
        "owner": "fixture",
        "allowed_projects": ["homelab", "docs"],
        "allowed_modes": ["review", "implement", "plan"],
        "profiles": {
            "codex-author": {
                "backend": "codex", "model": "gpt-5", "label": "Codex author",
                "resource_profile": "forge-coding-v10", "branch": "feature/codex"
            },
            "codex-primary": {
                "backend": "codex", "model": "gpt-5",
                "resource_profile": "forge-coding-v10"
            },
            "grok-primary": {
                "backend": "grok", "model": "fixture", "resource_profile": "forge-coding-v10",
                "branch": "feature/grok", "execution_enabled": true
            }
        },
        "project_workflows": {
            "homelab": {"author_profile":"grok-primary","reviewer_profile":"codex-primary"}
        },
        "workflow_policy_compatibility": "forge-frozen-workflow-roles-v1"
    }))
    .unwrap()
}

#[test]
fn frozen_catalog_keeps_recipes_and_workflow_bound_to_the_project() {
    let config = config();
    let catalog = bridge_catalog(&config);
    assert_eq!(
        catalog
            .projects()
            .iter()
            .map(|p| p.alias.as_str())
            .collect::<Vec<_>>(),
        ["docs", "homelab"]
    );
    let renderer_profile = catalog.profile("homelab", "codex-author").unwrap();
    assert_eq!(renderer_profile.transport, "native");
    assert_eq!(renderer_profile.backend, "codex");
    assert_eq!(renderer_profile.modes, ["implement", "plan", "review"]);
    let policy = catalog
        .project("homelab")
        .unwrap()
        .workflow
        .as_ref()
        .unwrap();
    assert_eq!(
        Some(policy.digest.as_str()),
        policy.document["policy_digest"].as_str()
    );
    assert_eq!(catalog.workflow_digest("docs"), None);
    for project in ["homelab", "docs"] {
        let expected = config.resolve_recipe("codex-author", "plan").unwrap();
        assert_eq!(
            catalog.recipe(project, "codex-author:plan").unwrap().digest,
            expected.digest
        );
        assert!(catalog.recipe(project, "missing:plan").is_none());
    }
    assert!(catalog.project("undeclared").is_none());
    assert_eq!(profile_label(&config, "codex-author"), "Codex author");
    assert_eq!(profile_label(&config, "grok-primary"), "grok-primary");
}

#[test]
fn catalog_owner_scope_rejects_other_configuration_before_connecting() {
    let config = config();
    let catalog = PgWorkCatalog {
        pg: PgConfig::new("fixture"),
        owner: "other-owner".into(),
        has_external_profiles: false,
        delivery_enabled: false,
        retry_events: false,
    };
    for options in [true, false] {
        let error = catalog.catalog_options(&config, options).unwrap_err();
        assert!(error
            .to_string()
            .contains("Catalog requires matching frozen WorkConfig"));
    }
    let mut projects = vec![json!({"alias":"docs","workflow":null,"external_workflow":null})];
    catalog
        .attach_policy_identities(&mut projects, &config)
        .unwrap();
    assert_eq!(
        projects[0],
        json!({"alias":"docs","workflow":null,"external_workflow":null})
    );
}
