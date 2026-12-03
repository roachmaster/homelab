//! Exercises configured CRUD authorization through real Task, manager, and DAO.

use crate::boot::{register_crud_with, CrudConfig, CrudGrant};
use crate::io_client::ScriptedCrudClient;
use crate::task::{
    CrudAction, CrudError, CrudInput, CrudOperation, CrudOutcome, CrudRequest, CrudRow,
};
use forge_core::{bootstrap::Registry, provider::Factory, task::Task};
use uuid::Uuid;

#[test]
fn owner_and_fields_are_validated_before_the_scripted_database_call() {
    let client = ScriptedCrudClient::default();
    let id = Uuid::from_u128(12);
    let fields = [("label".into(), "verified".into())].into();
    client.reply(Ok(vec![CrudRow {
        id,
        revision: 1,
        fields,
    }]));
    let grants = vec![CrudGrant {
        subject: "static:editor".into(),
        resource: "agent_labels".into(),
        owner: "alice".into(),
        operations: [CrudOperation::Create].into(),
    }];
    let config = CrudConfig::new(
        "agent_store",
        "host=/unavailable dbname=forge_agent user=agent"
            .parse()
            .unwrap(),
        None,
        grants,
    )
    .unwrap();
    let group = register_crud_with(config, client.clone());
    let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
    let task = frozen.into_factories().1.create().unwrap();
    let create = |subject: &str, field: &str| CrudInput {
        subject: subject.into(),
        request: CrudRequest {
            resource: "agent_labels".into(),
            action: CrudAction::Create {
                id,
                fields: [(field.into(), "verified".into())].into(),
            },
        },
    };
    assert_eq!(
        task.run(create("static:other", "label")),
        Err(CrudError::Denied)
    );
    assert_eq!(
        task.run(create("static:editor", "owner_id")),
        Err(CrudError::Invalid)
    );
    assert!(client.requests.lock().unwrap().is_empty());
    assert!(
        matches!(task.run(create("static:editor", "label")), Ok(CrudOutcome::Created(row)) if row.id == id)
    );
    let requests = client.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].owner(), "alice");
    assert!(requests[0]
        .sql()
        .contains("INSERT INTO \"forge_agent\".\"agent_labels\""));
}
