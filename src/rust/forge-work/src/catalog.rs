use serde_json::Value;

/// AgentProfile represents a configuration for an agent profile.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentProfile {
    pub name: String,
    pub backend: String,
    pub model: String,
    pub transport: String,
    pub modes: Vec<String>,
}

/// Recipe represents a configuration for a recipe.
#[derive(Debug, Clone, PartialEq)]
pub struct Recipe {
    pub id: String,
    pub digest: String,
}

/// WorkflowPolicy represents a configuration for a workflow policy.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkflowPolicy {
    pub digest: String,
    pub document: Value,
}

/// ProjectCatalog represents the catalog for a project.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectCatalog {
    pub alias: String,
    pub profiles: Vec<AgentProfile>,
    pub recipes: Vec<Recipe>,
    pub workflow: Option<WorkflowPolicy>,
}

/// WorkCatalog represents the frozen projects/profiles/recipes/workflow-policy reference data.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkCatalog {
    projects: Vec<ProjectCatalog>,
}

impl WorkCatalog {
    /// new creates a new WorkCatalog with the given projects.
    pub fn new(projects: Vec<ProjectCatalog>) -> WorkCatalog {
        WorkCatalog { projects }
    }

    /// project returns the project catalog with the given alias, or None if not found.
    pub fn project(&self, alias: &str) -> Option<&ProjectCatalog> {
        self.projects.iter().find(|p| p.alias == alias)
    }

    /// profile returns the agent profile with the given name in the project with the given alias, or None if not found.
    pub fn profile(&self, alias: &str, name: &str) -> Option<&AgentProfile> {
        self.projects.iter().find_map(|p| {
            if p.alias == alias {
                p.profiles.iter().find(|a| a.name == name)
            } else {
                None
            }
        })
    }

    /// recipe returns the recipe with the given id in the project with the given alias, or None if not found.
    pub fn recipe(&self, alias: &str, id: &str) -> Option<&Recipe> {
        self.projects.iter().find_map(|p| {
            if p.alias == alias {
                p.recipes.iter().find(|r| r.id == id)
            } else {
                None
            }
        })
    }

    /// workflow_digest returns the digest of the workflow policy in the project with the given alias, or None if not found.
    pub fn workflow_digest(&self, alias: &str) -> Option<&str> {
        self.projects.iter().find_map(|p| {
            if p.alias == alias {
                p.workflow.as_ref().map(|w| w.digest.as_str())
            } else {
                None
            }
        })
    }

    /// projects returns a slice of all project catalogs in the catalog.
    pub fn projects(&self) -> &[ProjectCatalog] {
        &self.projects
    }
}

#[cfg(test)]
#[path = "catalog_test.rs"]
mod tests;
