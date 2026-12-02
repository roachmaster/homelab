use serde_json::{json, Value};

use crate::canonical::{canonical_json, sha256_hex};
use crate::flow_config::{ExternalWorkflowPolicy, NativePolicyRef, RecipeCatalog, ResolvedRecipe};
use crate::pinned_recipe::{external_policy, PinnedRecipe, VALID_MODES};
use crate::work_error::WorkError;
use crate::workflow::NATIVE_POLICY_DIGESTS;
use crate::workflow_policy::{CatalogProfile, ProjectWorkflowPolicy, WorkflowCatalog};

use super::*;

impl WorkApiConfig {
    pub fn profile(&self, alias: &str) -> Option<&ApiProfile> {
        self.profiles.iter().find(|profile| profile.alias == alias)
    }

    pub fn project_workflow(&self, alias: &str) -> Option<&ProjectWorkflowPolicy> {
        self.project_workflows
            .iter()
            .find(|(name, _)| name == alias)
            .map(|(_, policy)| policy)
    }

    /// Keep the historical default identity subject; explicit alternatives each
    /// have their own generation stream in the existing M44 catalog.
    pub fn policy_identity_subject(&self, project: &str, kind: &str, snapshot: &Value) -> String {
        if kind == "workflow_policy" {
            if let (Some(policy), Some(author)) = (
                self.project_workflow(project),
                snapshot["author_profile"].as_str(),
            ) {
                if author != policy.author_profile
                    && policy
                        .additional_author_profiles
                        .iter()
                        .any(|alias| alias == author)
                {
                    return format!("policy:author:{author}");
                }
            }
        }
        "policy".to_string()
    }

    pub fn external_workflow(&self, alias: &str) -> Option<&ExternalWorkflowPolicy> {
        self.external_workflows
            .iter()
            .find(|(name, _)| name == alias)
            .map(|(_, policy)| policy)
    }

    pub fn project_label(&self, alias: &str) -> String {
        self.project_labels
            .iter()
            .find(|(name, _)| name == alias)
            .map(|(_, label)| label.clone())
            .unwrap_or_else(|| alias.to_string())
    }

    /// work_config.WorkCatalog.resolve: pin the recipe for a
    /// profile + mode. None mirrors Python's KeyError (unknown or
    /// disabled profile, or a mode the external policy forbids).
    pub fn resolve_recipe(&self, profile_alias: &str, mode: &str) -> Option<PinnedRecipe> {
        if !VALID_MODES.contains(&mode) {
            return None;
        }
        let profile = self.profile(profile_alias)?;
        if !profile.execution_enabled {
            return None;
        }
        if let Some((digest, modes)) = external_policy(&profile.resource_profile) {
            if !modes.contains(&mode) {
                return None;
            }
            let payload = json!({
                "version": 2,
                "backend": profile.backend,
                "model": profile.model,
                "resource_profile": profile.resource_profile,
                "mode": mode,
                "generation_token_limit": null,
                "policy_digest": digest,
            });
            let digest = sha256_hex(canonical_json(&payload).as_bytes());
            return Some(PinnedRecipe {
                version: 2,
                backend: profile.backend.clone(),
                model: profile.model.clone(),
                resource_profile: profile.resource_profile.clone(),
                mode: mode.to_string(),
                policy_digest: Some(
                    external_policy(&profile.resource_profile)
                        .expect("external checked")
                        .0,
                ),
                digest,
            });
        }
        if native_policy_digest(&profile.resource_profile, &profile.backend).is_some() {
            let policy_digest = native_policy_digest(&profile.resource_profile, &profile.backend)
                .expect("native checked");
            let payload = json!({
                "version": 2,
                "backend": profile.backend,
                "model": profile.model,
                "resource_profile": profile.resource_profile,
                "mode": mode,
                "generation_token_limit": null,
                "policy_digest": policy_digest,
            });
            let digest = sha256_hex(canonical_json(&payload).as_bytes());
            return Some(PinnedRecipe {
                version: 2,
                backend: profile.backend.clone(),
                model: profile.model.clone(),
                resource_profile: profile.resource_profile.clone(),
                mode: mode.to_string(),
                policy_digest: Some(policy_digest),
                digest,
            });
        }
        let payload = json!({
            "version": 1,
            "backend": profile.backend,
            "model": profile.model,
            "resource_profile": profile.resource_profile,
            "mode": mode,
            "generation_token_limit": null,
        });
        let digest = sha256_hex(canonical_json(&payload).as_bytes());
        Some(PinnedRecipe {
            version: 1,
            backend: profile.backend.clone(),
            model: profile.model.clone(),
            resource_profile: profile.resource_profile.clone(),
            mode: mode.to_string(),
            policy_digest: None,
            digest,
        })
    }

    /// WorkCatalog.resolve_backup: pin an explicitly configured
    /// backup model without changing default selection.
    pub fn resolve_backup_recipe(
        &self,
        profile_alias: &str,
        mode: &str,
        model: &str,
    ) -> Option<PinnedRecipe> {
        let profile = self.profile(profile_alias)?;
        if !profile.backup_models.iter().any(|backup| backup == model) {
            return None;
        }
        let mut shifted = profile.clone();
        shifted.model = model.to_string();
        shifted.backup_models = Vec::new();
        shifted.quota_handoff_profile = None;
        let single = WorkApiConfig {
            profiles: vec![shifted],
            ..self.clone_shallow()
        };
        single.resolve_recipe(profile_alias, mode)
    }

    /// WorkCatalog.resolve_handoff: the target alias and its pinned
    /// recipe for an explicit cross-agent author selection.
    pub fn resolve_handoff_recipe(
        &self,
        profile_alias: &str,
        mode: &str,
    ) -> Option<(String, PinnedRecipe)> {
        if !matches!(mode, "plan" | "implement") {
            return None;
        }
        let source = self.profile(profile_alias)?;
        let target = source.quota_handoff_profile.clone()?;
        let recipe = self.resolve_recipe(&target, mode)?;
        Some((target, recipe))
    }

    fn clone_shallow(&self) -> WorkApiConfig {
        WorkApiConfig {
            owner: self.owner.clone(),
            allowed_projects: self.allowed_projects.clone(),
            allowed_modes: self.allowed_modes.clone(),
            max_pending: self.max_pending,
            profiles: self.profiles.clone(),
            project_labels: self.project_labels.clone(),
            repair_policy: self.repair_policy.clone(),
            project_workflows: self.project_workflows.clone(),
            external_workflows: self.external_workflows.clone(),
            delivery_enabled: self.delivery_enabled,
            delivery_repair_projects: self.delivery_repair_projects.clone(),
            identity_protocol: self.identity_protocol.clone(),
            workflow_policy_compatibility: self.workflow_policy_compatibility.clone(),
            delivery_repair_authors: self.delivery_repair_authors.clone(),
        }
    }

    /// Repair-only derived roles; normal project defaults and frozen workflows remain untouched.
    pub fn delivery_repair_workflow(&self, project: &str) -> Option<ProjectWorkflowPolicy> {
        let mut policy = self.project_workflow(project)?.clone();
        if let Some((_, author)) = self
            .delivery_repair_authors
            .iter()
            .find(|(alias, _)| alias == project)
        {
            policy.author_profile = author.clone();
        }
        Some(policy)
    }

    pub fn delivery_submission_config(
        &self,
        project: &str,
        profile: &str,
        digest: Option<&str>,
    ) -> Result<Self, WorkError> {
        if !self.delivery_enabled || !self.delivery_repair_projects.iter().any(|p| p == project) {
            return Err(WorkError::rejected(403, "denied"));
        }
        let mut selected = self.clone();
        if let Some(policy) = self.delivery_repair_workflow(project) {
            let snapshot = policy.snapshot(self, &self.repair_policy, &native_policy_matches)?;
            if profile == policy.author_profile && digest == snapshot["policy_digest"].as_str() {
                if let Some((_, current)) = selected
                    .project_workflows
                    .iter_mut()
                    .find(|(alias, _)| alias == project)
                {
                    *current = policy;
                }
            }
        }
        Ok(selected)
    }

    /// WorkService._workflow_snapshot + _require_workflow_submission:
    /// the frozen workflow snapshot for a submission, enforcing the
    /// presented policy identity against the current snapshot.
    /// `policy_identity` mirrors WorkStore.policy_identity (the
    /// host supplies it; None results mirror a store without one).
    pub fn workflow_snapshot(
        &self,
        project: &str,
        mode: &str,
        profile: &str,
        digest: Option<&str>,
        policy_id: Option<uuid::Uuid>,
        policy_identity: &dyn Fn(&str, &str, &Value) -> Option<Value>,
    ) -> Result<Option<Value>, WorkError> {
        let presented = digest.is_some() || policy_id.is_some();
        let selected = self
            .profile(profile)
            .ok_or_else(|| WorkError::rejected(403, "denied"))?;
        if selected.is_external() {
            if let Some(policy) = self.external_workflow(project) {
                let snapshot = policy
                    .snapshot(self, &self.native_policy_ref())
                    .map_err(WorkError::store)?;
                require_workflow_submission(
                    mode,
                    profile,
                    &policy.author_profile,
                    digest,
                    snapshot["policy_digest"].as_str().unwrap_or_default(),
                    policy_id,
                    &|| policy_identity(project, "external_workflow_policy", &snapshot),
                )?;
                return Ok(Some(snapshot));
            }
            if presented {
                return Err(rejected_reason(
                    409,
                    "result_mismatch",
                    "policy_not_applicable",
                ));
            }
            return Ok(None);
        }
        let Some(policy) = self.project_workflow(project) else {
            if presented {
                return Err(rejected_reason(
                    409,
                    "result_mismatch",
                    "policy_not_applicable",
                ));
            }
            return Ok(None);
        };
        let policy = policy.for_author(profile).unwrap_or_else(|| policy.clone());
        let snapshot = policy.snapshot(self, &self.repair_policy, &native_policy_matches)?;
        require_workflow_submission(
            mode,
            profile,
            &policy.author_profile,
            digest,
            snapshot["policy_digest"].as_str().unwrap_or_default(),
            policy_id,
            &|| policy_identity(project, "workflow_policy", &snapshot),
        )?;
        Ok(Some(snapshot))
    }

    pub fn native_policy_ref(&self) -> NativePolicyRef {
        NativePolicyRef {
            policy_id: NATIVE_POLICY_ID.to_string(),
            policy_digest: NATIVE_POLICY_DIGESTS[0].to_string(),
        }
    }
}

/// Python's Rejected carries an optional bounded reason the wire
/// layer republishes for submit failures; WorkError has no reason
/// slot, so the API layer encodes it in the code as
/// "code:reason" and failed() splits it back out. Only the two
/// reasoned codes (result_mismatch, denied) use the encoding.
pub fn rejected_reason(status: u16, code: &str, reason: &str) -> WorkError {
    WorkError::rejected(status, format!("{code}:{reason}"))
}

/// work_api._require_workflow_submission.
pub(super) fn require_workflow_submission(
    mode: &str,
    profile: &str,
    author_profile: &str,
    digest: Option<&str>,
    current_digest: &str,
    policy_id: Option<uuid::Uuid>,
    current_identity: &dyn Fn() -> Option<Value>,
) -> Result<(), WorkError> {
    if mode != "plan" {
        return Err(rejected_reason(409, "result_mismatch", "workflow_mode"));
    }
    if profile != author_profile {
        return Err(rejected_reason(409, "result_mismatch", "workflow_profile"));
    }
    if digest.is_none() && policy_id.is_none() {
        return Err(rejected_reason(409, "result_mismatch", "policy_missing"));
    }
    if let Some(digest) = digest {
        if digest != current_digest {
            return Err(rejected_reason(409, "result_mismatch", "policy_stale"));
        }
    }
    if let Some(policy_id) = policy_id {
        let Some(identity) = current_identity() else {
            return Err(rejected_reason(409, "result_mismatch", "policy_missing"));
        };
        if identity["policy_id"].as_str() != Some(policy_id.to_string().as_str()) {
            return Err(rejected_reason(409, "result_mismatch", "policy_stale"));
        }
    }
    Ok(())
}

impl RecipeCatalog for WorkApiConfig {
    fn resolve(&self, profile: &str, mode: &str) -> Result<ResolvedRecipe, String> {
        let recipe = self
            .resolve_recipe(profile, mode)
            .ok_or_else(|| "Unavailable work profile".to_string())?;
        Ok(ResolvedRecipe {
            resource_profile: recipe.resource_profile.clone(),
            policy_digest: recipe.policy_digest.clone().unwrap_or_default(),
            backend: recipe.backend.clone(),
            document: recipe.to_dict(),
            digest: recipe.digest.clone(),
        })
    }
}

impl WorkflowCatalog for WorkApiConfig {
    fn profile(&self, alias: &str) -> Option<CatalogProfile> {
        self.profile(alias).map(|profile| CatalogProfile {
            execution_enabled: profile.execution_enabled,
            backend: profile.backend.clone(),
            model: profile.model.clone(),
            backup_models: profile.backup_models.clone(),
            quota_handoff_profile: profile.quota_handoff_profile.clone(),
        })
    }

    fn resolve(
        &self,
        alias: &str,
        mode: &str,
        _native_policy_matches: &crate::workflow_policy::NativePolicyMatcher<'_>,
    ) -> Option<PinnedRecipe> {
        self.resolve_recipe(alias, mode)
    }

    fn resolve_backup(
        &self,
        alias: &str,
        mode: &str,
        model: &str,
        _native_policy_matches: &crate::workflow_policy::NativePolicyMatcher<'_>,
    ) -> Option<PinnedRecipe> {
        self.resolve_backup_recipe(alias, mode, model)
    }
}
