//! Database client requests carry a selected connection and bounded parameters.

use crate::dao::CrudDao;
use crate::io_client::{CrudConnection, CrudParameter, ScriptedCrudClient};
use crate::manager::{configured_resource, CrudPlan};
use crate::task::CrudError;
use std::sync::Arc;

#[test]
fn driver_failures_propagate_without_automatic_replay() {
    let client = ScriptedCrudClient::default();
    client.reply(Err(CrudError::Unavailable));
    let dao = CrudDao::new(
        Arc::new(client.clone()),
        Arc::new(CrudConnection {
            config: "host=/unavailable dbname=forge_agent user=agent"
                .parse()
                .unwrap(),
            password_file: None,
        }),
    );
    let policy = configured_resource("agent_labels", "agent_store").unwrap();
    assert_eq!(
        dao.execute(
            &policy,
            "alice",
            CrudPlan::Page {
                after: None,
                limit: 5
            }
        ),
        Err(CrudError::Unavailable)
    );
    let requests = client.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].read_only());
    assert_eq!(
        requests[0].params(),
        [
            CrudParameter::Text("alice".into()),
            CrudParameter::Number(5)
        ]
    );
}
