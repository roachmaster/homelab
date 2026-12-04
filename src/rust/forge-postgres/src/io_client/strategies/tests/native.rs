//! Native credential acquisition fails before the socket is opened.

use super::super::NativeCrudClient;
use crate::io_client::{CrudConnection, CrudQuery};
use crate::task::CrudError;
use forge_core::io_client::IoClient;
use std::sync::Arc;

#[test]
fn missing_credential_fails_before_connect() {
    let query = CrudQuery {
        connection: Arc::new(CrudConnection {
            config: "host=/unavailable dbname=forge_agent user=agent"
                .parse()
                .unwrap(),
            password_file: Some("/dev/null/forge-credential".into()),
        }),
        owner: "alice".into(),
        sql: "SELECT 1".into(),
        params: Vec::new(),
        fields: Vec::new(),
        read_only: true,
    };
    assert_eq!(NativeCrudClient.execute(query), Err(CrudError::Unavailable));
}
