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
