//! Closed task-section read capability. Registration and creation perform no
//! I/O. The selected host-owned client executes only after request validation;
//! each PostgreSQL execution retains Backend's read-only rollback transaction.
use std::convert::Infallible;
use std::sync::Arc;

use forge_core::bootstrap::{PreparedGroup, RegistrationError};
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use serde_json::Value;
use uuid::Uuid;

use crate::backend::{Backend, Param, QueryOutcome, ToolError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskSection {
    Brief,
    Assignment,
    Metadata,
}
impl TaskSection {
    fn fields(self) -> &'static str {
        match self {
            Self::Brief => "title, status, mode, agent_profile",
            Self::Assignment => "prompt, acceptance_criteria",
            Self::Metadata => {
                "project_alias, base_revision, workflow_id::text, task_kind, revision"
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskRead {
    pub id: Uuid,
    pub section: TaskSection,
}
impl TaskRead {
    pub fn parse(arguments: &Value) -> Result<Self, ToolError> {
        let object = arguments
            .as_object()
            .ok_or_else(|| ToolError("arguments must be an object".into()))?;
        if object
            .keys()
            .any(|key| !matches!(key.as_str(), "id" | "section"))
        {
            return Err(ToolError("get_task accepts id, section and view".into()));
        }
        let id = arguments["id"]
            .as_str()
            .and_then(|s| Uuid::parse_str(s).ok())
            .ok_or_else(|| ToolError("id must be a task UUID".into()))?;
        let section = match arguments
            .get("section")
            .map_or(Some("brief"), Value::as_str)
        {
            Some("brief") => TaskSection::Brief,
            Some("assignment") => TaskSection::Assignment,
            Some("metadata") => TaskSection::Metadata,
            _ => {
                return Err(ToolError(
                    "section must be brief, assignment or metadata".into(),
                ))
            }
        };
        Ok(Self { id, section })
    }
}

pub type TaskReadClient =
    dyn IoClient<Request = TaskRead, Response = QueryOutcome, Error = ToolError> + Send + Sync;

/// One host-scoped ready capability. Its singleton shares the selected client; no global
/// lookup, retry, background work or implicit replacement is performed.
pub struct TaskReader {
    client: Singleton<Arc<TaskReadClient>>,
}
impl TaskReader {
    pub fn dispatch(&self, arguments: &Value) -> Result<QueryOutcome, ToolError> {
        dispatch(
            self.client.acquire().expect("ready singleton").as_ref(),
            arguments,
        )
    }
}

pub struct TaskReaderFactory {
    client: Arc<TaskReadClient>,
}
impl TaskReaderFactory {
    pub fn new(client: Arc<TaskReadClient>) -> Self {
        Self { client }
    }
    pub fn register(self) -> Result<PreparedGroup<Self>, RegistrationError> {
        PreparedGroup::new("mcp-task-read", &["mcp-task-read"], &[], self)
    }
}
impl Factory<TaskReader> for TaskReaderFactory {
    type Error = Infallible;
    fn create(&self) -> Result<TaskReader, Self::Error> {
        Ok(TaskReader {
            client: Singleton::new(self.client.clone()),
        })
    }
}
/// Admit before the selected read. The default borrows the current backend,
/// so replacing McpApp.backend retains the original get_task/query semantics.
pub fn dispatch(client: &TaskReadClient, arguments: &Value) -> Result<QueryOutcome, ToolError> {
    client.execute(TaskRead::parse(arguments)?)
}

impl IoClient for Backend {
    type Request = TaskRead;
    type Response = QueryOutcome;
    type Error = ToolError;
    fn execute(&self, request: TaskRead) -> Result<QueryOutcome, ToolError> {
        let query = format!(
            "SELECT {} FROM forge_agent.coding_tasks WHERE id = $1::text::uuid",
            request.section.fields()
        );
        self.run(
            &query,
            &[Param::Text(Some(request.id.to_string()))],
            1,
            0,
            false,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    const ID: &str = "ef9990ba-a143-4807-9fa3-c8c0302bc601";
    #[test]
    fn admits_only_closed_sections_and_uuid() {
        for (name, section) in [
            ("brief", TaskSection::Brief),
            ("assignment", TaskSection::Assignment),
            ("metadata", TaskSection::Metadata),
        ] {
            assert_eq!(
                TaskRead::parse(&json!({"id":ID,"section":name})).unwrap(),
                TaskRead {
                    id: Uuid::parse_str(ID).unwrap(),
                    section
                }
            );
        }
        assert_eq!(
            TaskRead::parse(&json!({"id":ID})).unwrap().section,
            TaskSection::Brief
        );
        for value in [
            json!(null),
            json!([]),
            json!({}),
            json!({"id":"not-a-uuid"}),
            json!({"id":ID,"section":null}),
            json!({"id":ID,"section":"prompt;DELETE"}),
            json!({"id":ID,"sql":"SELECT 1"}),
        ] {
            assert!(TaskRead::parse(&value).is_err());
        }
    }
    #[test]
    fn section_projection_is_fixed_and_never_contains_assignment_in_brief() {
        assert_eq!(
            TaskSection::Brief.fields(),
            "title, status, mode, agent_profile"
        );
        assert_eq!(
            TaskSection::Assignment.fields(),
            "prompt, acceptance_criteria"
        );
        assert_eq!(
            TaskSection::Metadata.fields(),
            "project_alias, base_revision, workflow_id::text, task_kind, revision"
        );
    }
}
