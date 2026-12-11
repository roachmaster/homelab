//! Scoped admission adapter for the build Job's release bundle announcement.

use super::{
    constant_time_eq, dispatch_destination, load_scoped_token, parse_body, request_id, Request,
    Services, CANONICAL_DISPATCH,
};
use forge_postgres::{PgConfig, PgKernelStore};
use forge_work::kernel::{KernelError, VisibilityBoundary};
use forge_work::release_publication::{self, DESTINATION, MAX_REQUEST_BYTES};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

pub struct ReleasePublisher {
    store: PgKernelStore,
    token: String,
}

impl ReleasePublisher {
    pub fn new(config: PgConfig, token: String) -> Self {
        Self {
            store: PgKernelStore::new(config, VisibilityBoundary::Internal),
            token,
        }
    }
}

pub fn load_release_publish_token(
    env: &HashMap<String, String>,
    reserved: &[Option<&str>],
) -> Result<Option<String>, String> {
    let reserved: Vec<&str> = reserved.iter().flatten().copied().collect();
    load_scoped_token(env, "release-publish.token", &reserved)
}

pub(super) fn dispatch(
    services: &Services,
    request: &Request,
    authorization: &[&str],
) -> (u16, Value) {
    let Some(publisher) = &services.release_publisher else {
        return (403, json!({"error":"denied"}));
    };
    if authorization.len() != 1
        || !constant_time_eq(authorization[0], &format!("Bearer {}", publisher.token))
    {
        return (403, json!({"error":"denied"}));
    }
    if request.method != "POST" || request.path != CANONICAL_DISPATCH {
        return (404, json!({"error":"not_found"}));
    }
    if dispatch_destination(&request.headers).as_deref() != Ok(DESTINATION)
        || !request.body_headers_ok
    {
        return (400, json!({"error":"invalid_request"}));
    }
    let Some(request_id) = request_id(&request.headers) else {
        return (400, json!({"error":"invalid_request"}));
    };
    let Ok(input) = parse_body(&request.body, MAX_REQUEST_BYTES)
        .and_then(|value| serde_json::from_value(value).map_err(|_| ()))
    else {
        return (400, json!({"error":"invalid_request"}));
    };
    let Some(now) = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
    else {
        return (503, json!({"error":"unavailable"}));
    };
    match release_publication::publish(
        &publisher.store,
        publisher.store.owner_id(),
        &request_id,
        input,
        now,
    ) {
        Ok(event_id) => (202, json!({"event_id":event_id,"request_id":request_id})),
        Err(KernelError::Validation(_) | KernelError::PayloadCodec(_)) => {
            (400, json!({"error":"invalid_request"}))
        }
        Err(KernelError::Conflict(_)) => (409, json!({"error":"conflict"})),
        Err(_) => (503, json!({"error":"unavailable"})),
    }
}
