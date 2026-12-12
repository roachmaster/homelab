//! Scoped front-door admission adapter for `POST /forge/v1/dispatch` with
//! `Forge-Destination: defect.dlq.claim` or `defect.dlq.settle`
//! (`Forge-Contract-Version: 1`, authorized principal `forge_coding_worker`).
//!
//! Dispatches strictly through the frozen `forge_work::branch_guardian::dlq::dlq_bridge`
//! without any runner-side ledger logic.

use super::credentials::{constant_time_eq, load_scoped_token};
use super::{dispatch_destination, header_values, parse_body, Headers};
use forge_core::io_client::IoClient;
use forge_postgres::{PgConfig, PgDefectDlqStore};
use forge_work::branch_guardian::dlq::{
    self, decode_request, dispatch_dlq, dlq_bridge, encode_response, DlqContext, DlqDestination,
    DlqError, DlqRequest, DlqResponse, CODING_WORKER_PRINCIPAL, MAX_DLQ_REQUEST_BYTES,
};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;

pub type SharedDlqStore =
    Arc<dyn IoClient<Request = DlqRequest, Response = DlqResponse, Error = DlqError> + Send + Sync>;

pub struct DefectDlqIngress {
    store: SharedDlqStore,
    token: String,
}

impl DefectDlqIngress {
    pub fn with_store(store: SharedDlqStore, token: String) -> Self {
        let _ = dlq_bridge().expect("static defect.dlq.*@1 route registration");
        Self { store, token }
    }

    pub fn for_postgres(config: PgConfig, token: String) -> Self {
        Self::with_store(Arc::new(PgDefectDlqStore::new(config)), token)
    }

    pub(super) fn matches_bearer(&self, authorization: &[&str]) -> bool {
        authorization.len() == 1
            && constant_time_eq(authorization[0], &format!("Bearer {}", self.token))
    }
}

/// Load the scoped `coding-worker.token` bearer credential for `defect.dlq.*@1`,
/// rejecting collisions with every reserved runner token.
pub fn load_coding_worker_token(
    env: &HashMap<String, String>,
    reserved: &[Option<&str>],
) -> Result<String, String> {
    const ROUTES: &str = "defect.dlq.claim@1 and defect.dlq.settle@1";
    let reserved: Vec<&str> = reserved.iter().flatten().copied().collect();
    load_scoped_token(env, "coding-worker.token", &reserved)
        .map_err(|error| format!("{ROUTES}: coding-worker.token: {error}"))?
        .ok_or_else(|| format!("{ROUTES}: missing required credential coding-worker.token"))
}

/// Dispatch `defect.dlq.claim@1` and `defect.dlq.settle@1` strictly through the
/// shared frozen `dlq_bridge()`.
pub(super) fn dispatch_registered(
    ingress: &DefectDlqIngress,
    headers: &Headers,
    raw_body: &[u8],
    body_headers_ok: bool,
    correlation: &str,
) -> (u16, Value) {
    let authorization = header_values(headers, "Authorization");
    if !ingress.matches_bearer(&authorization) {
        return dlq::failed(
            Some(correlation),
            &DlqError::Denied("unrecognized coding worker credential".into()),
        );
    }
    let Ok(dest_str) = dispatch_destination(headers) else {
        return dlq::failed(
            Some(correlation),
            &DlqError::Invalid("invalid Forge dispatch headers".into()),
        );
    };
    let Some(destination) = DlqDestination::parse(&dest_str) else {
        return dlq::failed(
            Some(correlation),
            &DlqError::Invalid("unsupported defect.dlq destination".into()),
        );
    };
    if !body_headers_ok {
        return dlq::failed(
            Some(correlation),
            &DlqError::Invalid("invalid Content-Type or Content-Length".into()),
        );
    }
    let Ok(body_json) = parse_body(raw_body, MAX_DLQ_REQUEST_BYTES) else {
        return dlq::failed(
            Some(correlation),
            &DlqError::Invalid("invalid or oversized JSON body".into()),
        );
    };
    let request = match decode_request(destination, &body_json) {
        Ok(req) => req,
        Err(err) => return dlq::failed(Some(correlation), &err),
    };
    let Ok(bridge) = dlq_bridge() else {
        return dlq::failed(
            Some(correlation),
            &DlqError::Contract("failed to construct defect dlq bridge".into()),
        );
    };
    let store_ref: &dlq::DlqStorePort<'_> = ingress.store.as_ref();
    let context = DlqContext {
        principal: CODING_WORKER_PRINCIPAL,
        store: store_ref,
    };
    match dispatch_dlq(&bridge, destination, correlation, request, &context) {
        Ok(response) => encode_response(correlation, &response),
        Err(err) => dlq::failed(Some(correlation), &err),
    }
}
