use serde_json::{json, Value};
use uuid::Uuid;

use crate::retry_events::{RetryEvents, RetryScope};
use crate::work_error::WorkError;

use super::state::ScriptedTx;

macro_rules! unused {
    ($name:ident, $($t:ty),* => $r:ty) => {
        fn $name(&mut self, $(_: $t),*) -> $r { unimplemented!() }
    };
}

impl RetryEvents for ScriptedTx {
    fn observe_failure(
        &mut self,
        _scope: &RetryScope,
        _category: &str,
        _key: &str,
        _digest: &str,
        _prior_keys: &[String],
        _phase: &str,
        _legacy_sources: &[String],
    ) -> Result<Value, WorkError> {
        Ok(json!({
            "event_id": Uuid::from_u128(0x7001).to_string(),
            "used": 1,
            "limit": 20,
            "status": "open",
        }))
    }

    fn reserve(&mut self, event_id: Uuid, _source_key: &str) -> Result<Value, WorkError> {
        Ok(json!({
            "event_id": event_id.to_string(),
            "used": 2,
            "limit": 20,
            "status": if self.event_reserved_status.is_empty() {
                "open"
            } else {
                &self.event_reserved_status
            },
        }))
    }

    fn resolve_verified(
        &mut self,
        _scope: &RetryScope,
        _category: &str,
        _source: &str,
        _digest: &str,
        _kind: Option<&str>,
    ) -> Result<Value, WorkError> {
        Ok(json!({
            "event_id": self
                .postfix_event
                .as_ref()
                .map(|e| e["event_id"].as_str().unwrap_or_default().to_string())
                .unwrap_or_else(|| Uuid::from_u128(0x8801).to_string()),
            "used": 20,
            "status": "resolved",
        }))
    }

    fn resolve_open_scope(&mut self, _scope: &RetryScope) -> Result<i64, WorkError> {
        Ok(0)
    }
    unused!(adopt_legacy, Uuid, i64, &str, &str => Result<Value, WorkError>);
    fn bind_review(
        &mut self,
        _review_id: Uuid,
        _event_id: Uuid,
        _source_key: &str,
    ) -> Result<(), WorkError> {
        Ok(())
    }
    fn get(&mut self, event_id: Uuid) -> Result<Value, WorkError> {
        Ok(self.event_get.clone().unwrap_or_else(|| {
            json!({
                "event_id": event_id.to_string(),
                "used": 1,
                "limit": 20,
                "status": "open",
            })
        }))
    }
    unused!(project, &RetryScope => Result<Option<Value>, WorkError>);
}
