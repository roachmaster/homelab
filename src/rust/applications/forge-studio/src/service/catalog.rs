//! Approved project catalog for Studio builds.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{json, Value};

use crate::artifact;
use super::admission::{
    alias_ok, checked_keys, invalid, is_int, not_found, revision_ok, Rejected,
};

pub const PROFILE: &str = "static-web";

#[derive(Clone)]
pub struct Project {
    pub node: String,
    pub project: String,
    pub revision: String,
    pub repository: PathBuf,
    pub directory: String,
}

impl Project {
    pub fn view(&self) -> Value {
        json!({
            "node": self.node,
            "project": self.project,
            "revision": self.revision,
            "profiles": [PROFILE],
        })
    }

    pub fn source_recipe(&self) -> String {
        // sha256 of json.dumps([1, PROFILE, str(repository), directory])
        // with Python's default separators.
        let encoded = format!(
            "[1, {}, {}, {}]",
            serde_json::to_string(PROFILE).unwrap_or_default(),
            serde_json::to_string(&self.repository.to_string_lossy()).unwrap_or_default(),
            serde_json::to_string(&self.directory).unwrap_or_default(),
        );
        artifact::sha256_hex(encoded.as_bytes())
    }
}

#[derive(Clone)]
pub struct Catalog {
    pub projects: BTreeMap<(String, String), Project>,
    pub max_builds: i32,
}

impl Catalog {
    pub fn load(config: &Value) -> Result<Catalog, String> {
        let projects = config
            .get("projects")
            .and_then(Value::as_array)
            .filter(|list| (1..=32).contains(&list.len()))
            .ok_or_else(|| "invalid Studio catalog".to_string())?;
        let max_builds = config
            .get("max_builds_per_project")
            .cloned()
            .unwrap_or(json!(256));
        if !is_int(&max_builds) {
            return Err("invalid Studio catalog".to_string());
        }
        let max_builds = max_builds.as_i64().unwrap_or(0);
        if !(1..=4096).contains(&max_builds) {
            return Err("invalid Studio catalog".to_string());
        }
        let mut approved = BTreeMap::new();
        for value in projects {
            checked_keys(
                value,
                &["node", "project", "revision", "repository", "directory"],
                &[],
            )
            .map_err(|_| "invalid Studio project".to_string())?;
            let get = |name: &str| value.get(name).and_then(Value::as_str).unwrap_or("");
            let (node, project, revision) = (get("node"), get("project"), get("revision"));
            let (repository, directory) = (get("repository"), get("directory"));
            let repository_path = PathBuf::from(repository);
            if !alias_ok(node)
                || !alias_ok(project)
                || !revision_ok(revision)
                || !repository_path.is_absolute()
                || !artifact::path_ok(directory)
                || approved.contains_key(&(node.to_string(), project.to_string()))
            {
                return Err("invalid Studio project".to_string());
            }
            approved.insert(
                (node.to_string(), project.to_string()),
                Project {
                    node: node.to_string(),
                    project: project.to_string(),
                    revision: revision.to_string(),
                    repository: repository_path,
                    directory: directory.to_string(),
                },
            );
        }
        Ok(Catalog {
            projects: approved,
            max_builds: max_builds as i32,
        })
    }

    pub fn get(&self, value: Option<&Value>) -> Result<((String, String), Project), Rejected> {
        let value = value.ok_or_else(invalid)?;
        checked_keys(value, &["node", "project"], &[])?;
        let node = value.get("node").and_then(Value::as_str).unwrap_or("");
        let project = value.get("project").and_then(Value::as_str).unwrap_or("");
        if !alias_ok(node) || !alias_ok(project) {
            return Err(invalid());
        }
        let key = (node.to_string(), project.to_string());
        self.projects
            .get(&key)
            .cloned()
            .map(|project| (key, project))
            .ok_or_else(not_found)
    }
}
