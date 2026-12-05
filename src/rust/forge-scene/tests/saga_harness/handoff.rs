//! Transactional row operations used by the production quota-handoff coordinator.

use super::{lock_db, record_event, text, uuid_of, SagaDb, SagaTx, SagaTxFactory};
use forge_work::agent_handoff::{BoundAuthorHandoffAuthority, HANDOFF_PREFIX};
use forge_work::operator_dtos::AuthorHandoff;
use forge_work::pinned_recipe::PinnedRecipe;
use forge_work::work_error::WorkError;
use forge_work::workflow::coordinator_actor;
use serde_json::{json, Value};
use uuid::Uuid;

impl SagaTx {
    pub(super) fn completed_handoffs(&self, project: &str, workflow: Uuid) -> Vec<Value> {
        let db = lock_db(&self.db);
        let mut rows: Vec<_> = db
            .actions
            .values()
            .filter(|r| {
                r["owner_id"] == self.owner
                    && r["project_alias"] == project
                    && uuid_of(r, "workflow_id") == Some(workflow)
                    && r["kind"] == "decide"
                    && r["status"] == "completed"
                    && text(r, "source_key").starts_with(HANDOFF_PREFIX)
            })
            .cloned()
            .collect();
        rows.sort_by_key(|r| (text(r, "created_at").to_owned(), uuid_of(r, "action_id")));
        rows.truncate(2);
        rows
    }

    pub(super) fn stopped_quota_source(
        &self,
        project: &str,
        profile: &str,
        model: &str,
    ) -> Option<Value> {
        let db = lock_db(&self.db);
        let attempts = || {
            db.attempts.values().filter(|r| {
                r["owner_id"] == self.owner
                    && r["project_alias"] == project
                    && r["agent_profile"] == profile
                    && r["pinned_recipe"]["model"] == model
                    && !r["published_at"].is_null()
            })
        };
        attempts()
            .filter(|a| {
                a["pinned_recipe"]["backend"] == "antigravity"
                    && a["outcome"] == "quota_blocked"
                    && a["phase"] == "stopped"
                    && a["finished_at"].is_string()
                    && a["reservation_active"] == false
                    && a["lease_expires_at"].is_null()
                    && db.receipts.values().any(|r| {
                        r["owner_id"] == a["owner_id"]
                            && r["project_alias"] == a["project_alias"]
                            && r["attempt_id"] == a["attempt_id"]
                            && r["task_id"] == a["task_id"]
                            && r["stop_proof"]["scope_stopped"] == true
                            && r["stop_proof"]["source"] == "systemd"
                            && r["stop_proof"]["unit_name"] == a["unit_name"]
                    })
                    && !attempts().any(|s| {
                        s["outcome"] == "awaiting_review"
                            && text(s, "finished_at") > text(a, "finished_at")
                    })
            })
            .max_by_key(|a| (text(a, "finished_at"), uuid_of(a, "attempt_id")))
            .cloned()
    }

    pub(super) fn transfer_task(
        &self,
        command: &AuthorHandoff,
        target: &str,
        recipe: &PinnedRecipe,
        workspace: Option<&str>,
        authority: &BoundAuthorHandoffAuthority,
    ) -> Result<Value, WorkError> {
        let mut db = lock_db(&self.db);
        let task = db
            .tasks
            .get_mut(&command.task_id.to_string())
            .ok_or_else(|| WorkError::not_found("task"))?;
        authority.validate(task, "author_handoff")?;
        if task["revision"].as_i64() != Some(command.expected_revision)
            || target != authority.target_profile
            || recipe.digest != authority.recipe_digest
            || workspace != authority.workspace_digest.as_deref()
        {
            return Err(WorkError::rejected(409, "revision_conflict"));
        }
        let next = command.expected_revision + 1;
        task["agent_profile"] = json!(target);
        task["pinned_recipe"] = recipe.to_dict();
        task["recipe_digest"] = json!(recipe.digest);
        task["revision"] = json!(next);
        task["status"] = json!("queued");
        task["resume_workspace_digest"] = json!(workspace);
        record_event(
            &mut db,
            &command.project_alias,
            command.task_id,
            "resumed",
            json!({"base_revision":command.expected_revision,"revision":next,"agent_profile":target,
                "recipe_digest":recipe.digest,"workspace_digest":workspace,"reason":"provider_author_handoff"}),
            &coordinator_actor(),
            None,
            None,
            false,
        );
        Ok(
            json!({"project_alias":command.project_alias, "task_id":command.task_id, "base_revision":command.expected_revision,
            "revision":next,"status":"queued","recipe_digest":recipe.digest}),
        )
    }
}

pub(super) fn busy(db: &SagaDb, workflow: Uuid, task: Uuid) -> bool {
    let member = |r: &Value| uuid_of(r, "workflow_id") == Some(workflow);
    let attached = |r: &Value| db.tasks.get(text(r, "task_id")).is_some_and(member);
    db.tasks.values().filter(|t| member(t)).any(|t| {
        !t["cancelled_at"].is_null()
            || matches!(
                text(t, "status"),
                "running" | "cancelled" | "cancel_requested"
            )
            || (uuid_of(t, "id") != Some(task) && t["status"] == "queued")
    }) || db.attempts.values().any(|a| {
        attached(a) && (a["reservation_active"] == true || !a["lease_expires_at"].is_null())
    }) || db
        .actions
        .values()
        .any(|a| member(a) && matches!(text(a, "status"), "pending" | "leased"))
        || db
            .workflow_reviews
            .values()
            .any(|r| member(r) && matches!(text(r, "status"), "pending" | "reviewing"))
        || db
            .reviews
            .values()
            .any(|r| attached(r) && matches!(text(r, "status"), "pending" | "checking"))
        || db.publications.values().any(|p| {
            attached(p) && matches!(text(p, "status"), "pending" | "checking" | "publishing")
        })
}

impl SagaTxFactory {
    pub(super) fn handoff_scan(
        &self,
        profiles: &[String],
        position: Option<(&str, Uuid)>,
    ) -> Vec<Value> {
        let db = lock_db(&self.db);
        let mut rows = Vec::new();
        for task in db.tasks.values() {
            let Some(w) = db.workflows.get(text(task, "workflow_id")) else {
                continue;
            };
            let Some(id) = uuid_of(task, "id") else {
                continue;
            };
            let stamp = text(task, "updated_at");
            if !profiles
                .iter()
                .any(|alias| task["agent_profile"] == alias.as_str())
                || !matches!(text(task, "status"), "quota_blocked" | "queued")
                || !matches!(text(task, "mode"), "plan" | "implement")
                || !task["cancelled_at"].is_null()
                || !task["workflow_review_id"].is_null()
                || db
                    .workflow_tx_owner
                    .as_deref()
                    .is_some_and(|owner| task["owner_id"] != owner)
                || w["owner_id"] != task["owner_id"]
                || w["project_alias"] != task["project_alias"]
                || w["enabled"] != true
                || !matches!(
                    text(w, "phase"),
                    "plan" | "plan_revision" | "implement" | "repair"
                )
                || position.is_some_and(|last| (stamp, id) <= last)
                || db.actions.values().any(|a| {
                    a["workflow_id"] == w["workflow_id"]
                        && text(a, "source_key").starts_with(HANDOFF_PREFIX)
                })
            {
                continue;
            }
            let mut row = task.clone();
            row["model"] = task["pinned_recipe"]["model"].clone();
            rows.push(row);
        }
        rows.sort_by_key(|r| (text(r, "updated_at").to_string(), uuid_of(r, "id")));
        rows.truncate(64);
        rows
    }
}
