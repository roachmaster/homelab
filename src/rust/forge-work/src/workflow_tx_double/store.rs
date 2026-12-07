use crate::workflow::{CoordinatorConfig, WorkflowStore};
use crate::workflow_policy::{CatalogProfile, ProjectWorkflowPolicy};

use super::catalog::{repair_policy_json, SampleCatalog};
use super::factory::ScriptedTxFactory;
use super::state::ScriptedTx;

pub(crate) fn build_store(
    tx: ScriptedTx,
    author: &str,
    reviewer: &str,
    retry_events: bool,
) -> WorkflowStore {
    let policy = ProjectWorkflowPolicy::new(author, reviewer, 20, false).unwrap();
    let cfg = CoordinatorConfig {
        owner: "forge-owner".into(),
        allowed_projects: vec!["homelab".into()],
        allowed_modes: vec!["plan".into(), "review".into(), "implement".into()],
        max_pending: 8,
        profiles: vec![
            (
                author.into(),
                CatalogProfile {
                    execution_enabled: true,
                    backend: "codex".into(),
                    model: "gpt-5".into(),
                    backup_models: vec![],
                    quota_handoff_profile: None,
                },
            ),
            (
                reviewer.into(),
                CatalogProfile {
                    execution_enabled: true,
                    backend: "codex".into(),
                    model: "gpt-5".into(),
                    backup_models: vec![],
                    quota_handoff_profile: None,
                },
            ),
        ],
        project_workflows: vec![("homelab".into(), policy)],
        repair_policy: repair_policy_json(),
        workflow_policy_compatibility: "forge-autonomy-v1".into(),
    };
    let n = Box::new(|_: Option<&str>, _: Option<&str>, _: Option<&str>| true);
    WorkflowStore::new(
        cfg,
        Box::new(SampleCatalog {
            author: author.into(),
            reviewer: reviewer.into(),
        }),
        Box::new(ScriptedTxFactory(tx)),
        n,
        retry_events,
    )
}
