//! Catalog requests, scope checks, and projected responses.

use super::*;
use crate::config::PgConfig;
use crate::dao::catalog::CatalogDao;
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
    let pg = PgConfig::new("fixture");
    let catalog = PgWorkCatalog {
        dao: CatalogDao::new(std::sync::Arc::new(
            crate::boot::DatabaseSessionFactory::new(pg.clone()),
        )),
        transactions: WorkflowTransactions::new(crate::boot::native_transactions(pg)),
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

#[test]
fn catalog_uses_injected_observations_for_readiness_revisions_and_branch_defaults() {
    use crate::io_client::{
        DatabaseRow, FixtureColumn, ScriptedReads, ScriptedTransactions, StatementKind,
        StatementResult, Step, TransactionMode,
    };
    use std::sync::Arc;
    use tokio_postgres::types::Type;

    let config = config();
    let advertised = "a".repeat(40);
    let merged = "b".repeat(40);
    let observed = "2026-12-03T21:00:00Z"
        .parse::<chrono::DateTime<chrono::Utc>>()
        .unwrap();
    let reads = Arc::new(ScriptedReads::default());
    reads.expect([
        Step::new(
            "FROM forge_agent.coding_worker_readiness",
            StatementKind::Rows,
            2,
            StatementResult::Rows(vec![DatabaseRow::fixture(vec![
                FixtureColumn::new("observed_at", Type::TIMESTAMPTZ, &observed),
                FixtureColumn::new("is_fresh", Type::BOOL, &true),
                FixtureColumn::new(
                    "projects",
                    Type::JSONB,
                    &json!([
                        {"alias":"homelab", "base_revision":advertised},
                        {"alias":"docs", "base_revision":"invalid"},
                        {"alias":"other", "base_revision":advertised},
                    ]),
                ),
                FixtureColumn::new("policy_digest", Type::TEXT, &"unrecognized"),
            ])]),
        ),
        Step::new(
            "SELECT DISTINCT ON (a.project_alias)",
            StatementKind::Rows,
            1,
            StatementResult::Rows(vec![DatabaseRow::fixture(vec![
                FixtureColumn::new("project_alias", Type::TEXT, &"homelab"),
                FixtureColumn::new("merge_commit", Type::TEXT, &merged),
            ])]),
        ),
        Step::new(
            "to_regclass('forge_agent.agent_branch_state')",
            StatementKind::OptionalRow,
            0,
            StatementResult::OptionalRow(None),
        ),
    ]);
    let transactions = Arc::new(ScriptedTransactions::default());
    transactions.expect(
        TransactionMode::Default,
        [Step::new(
            "to_regprocedure('forge_agent.coding_identity_register",
            StatementKind::Rows,
            0,
            StatementResult::Rows(Vec::new()),
        )],
    );
    let catalog = PgWorkCatalog {
        dao: CatalogDao::new(reads),
        transactions: WorkflowTransactions::new(transactions.clone()),
        owner: config.owner.clone(),
        has_external_profiles: false,
        delivery_enabled: false,
        retry_events: false,
    };
    let value = catalog.catalog_options(&config, false).unwrap();
    assert_eq!(value["worker_status"], "ready");
    assert_eq!(value["observed_at"], "2026-12-03T21:00:00Z");
    let projects = value["projects"].as_array().unwrap();
    assert_eq!(projects.len(), 2);
    assert_eq!(
        projects.iter().find(|p| p["alias"] == "homelab").unwrap()["base_revision"],
        merged
    );
    assert!(projects.iter().find(|p| p["alias"] == "docs").unwrap()["base_revision"].is_null());
    assert_eq!(value["profiles"], json!([]));
    let branches = value["agent_branches"].as_array().unwrap();
    assert_eq!(branches.len(), 6);
    assert!(branches
        .iter()
        .all(|branch| branch["sync_status"] == "unknown"));
    assert_eq!(transactions.finished(), [true]);
}
