//! Public CRUD factory proof over the typed Forge BDD harness.

use forge_core::{bootstrap::Registry, io_client::IoClient, provider::Factory, task::Task};
use forge_postgres::boot::{register_crud_with, CrudConfig, CrudGrant, CrudParameter, CrudQuery};
use forge_postgres::task::{
    CrudAction, CrudError, CrudInput, CrudOperation, CrudOutcome, CrudRequest, CrudRow, CrudTask,
};
use forge_scene::bdd::{ensure, verify, Steps};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

const ID: Uuid = Uuid::from_u128(12);

#[derive(Default)]
struct World {
    client: Client,
    task: Option<CrudTask>,
    result: Option<Result<CrudOutcome, CrudError>>,
}

#[derive(Clone, Default)]
struct Client(Arc<Mutex<Vec<CrudQuery>>>);

impl IoClient for Client {
    type Request = CrudQuery;
    type Response = Vec<CrudRow>;
    type Error = CrudError;

    fn execute(&self, query: CrudQuery) -> Result<Vec<CrudRow>, CrudError> {
        self.0.lock().unwrap().push(query);
        Ok(vec![CrudRow {
            id: ID,
            revision: 2,
            fields: [("label".into(), "fixture".into())].into(),
        }])
    }
}

fn delete(world: &mut World, subject: &str) -> Result<(), String> {
    world.result = Some(world.task.as_ref().ok_or("task not built")?.run(CrudInput {
        subject: subject.into(),
        request: CrudRequest {
            resource: "agent_labels".into(),
            action: CrudAction::Delete { id: ID },
        },
    }));
    Ok(())
}

#[test]
fn forge_postgres_crud_feature() {
    let steps = Steps::new()
        .given(
            "the CRUD factory can use a scripted PostgreSQL client for an authorized owner",
            |world: &mut World, _| {
                let connection = "host=/unused dbname=forge_agent user=fixture"
                    .parse()
                    .unwrap();
                let config = CrudConfig::new(
                    "agent_store",
                    connection,
                    None,
                    vec![CrudGrant {
                        subject: "static:aaaaaaaaaaaa".into(),
                        owner: "alice".into(),
                        resource: "agent_labels".into(),
                        operations: [CrudOperation::Delete].into(),
                    }],
                )
                .expect("fixture configuration");
                let frozen = Registry::new()
                    .register(register_crud_with(config, world.client.clone()))
                    .map_err(|error| error.to_string())?
                    .freeze()
                    .map_err(|error| error.to_string())?;
                world.task = Some(frozen.into_factories().1.create().unwrap());
                Ok(())
            },
        )
        .when(
            "the owner requests deletion of a known label",
            |world, _| delete(world, "static:aaaaaaaaaaaa"),
        )
        .when(
            "another identity requests deletion of the same label",
            |world, _| delete(world, "static:bbbbbbbbbbbb"),
        )
        .then(
            "a scoped tombstone write is recorded and the deleted row identity is returned",
            |world, _| {
                ensure(
                    world.result == Some(Ok(CrudOutcome::Deleted(Some(ID)))),
                    "missing deletion outcome",
                )?;
                let calls = world.client.0.lock().unwrap();
                ensure(
                    calls.len() == 1
                        && calls[0]
                            .sql()
                            .contains("\"deleted_at\" = CURRENT_TIMESTAMP")
                        && calls[0].params()
                            == [CrudParameter::Text("alice".into()), CrudParameter::Id(ID)],
                    "incorrect prepared owner-scoped tombstone write",
                )
            },
        )
        .then(
            "the operation is denied and the database client receives zero requests",
            |world, _| {
                ensure(
                    world.result == Some(Err(CrudError::Denied)),
                    "expected denied outcome",
                )?;
                ensure(
                    world.client.0.lock().unwrap().is_empty(),
                    "request reached database client",
                )
            },
        );
    let feature = include_str!("../../features/forge_postgres_crud.feature");
    let report = verify(feature, &steps).unwrap_or_else(|errors| panic!("{errors}"));
    assert_eq!(report.scenarios, 2);
}
