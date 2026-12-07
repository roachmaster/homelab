//! Subject-scoped task cancellation and plan decisions through the internal runner.
use crate::db::auth::Principal;
use crate::db::task_submit::{identifier, valid_endpoint, RunnerSubmitClient};
use crate::db::{SubmitClient, SubmitRequest};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{path::PathBuf, sync::Arc};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Operation {
    Cancel,
    Decide,
}

impl Operation {
    fn tool(self) -> &'static str {
        match self {
            Self::Cancel => "forge.work_cancel",
            Self::Decide => "forge.decide",
        }
    }
    fn destination(self) -> &'static str {
        match self {
            Self::Cancel => "ide.work.cancel",
            Self::Decide => "ide.work.plan.decide",
        }
    }
    fn schema(self) -> Value {
        let mut properties = json!({"project_alias":{"type":"string"},"task_id":{"type":"string","format":"uuid"},
            "expected_revision":{"type":"integer","minimum":1},"idempotency_key":{"type":"string","maxLength":128}});
        if self == Self::Decide {
            for (name, ty) in [
                ("agent_profile", "string"),
                ("plan_attempt_id", "string"),
                ("plan_sha256", "string"),
                ("approve", "boolean"),
            ] {
                properties[name] = json!({"type":ty});
            }
        }
        let required: Vec<_> = properties.as_object().unwrap().keys().cloned().collect();
        if self == Self::Decide {
            properties["note"] = json!({"type":"string","maxLength":2048,"description":"Required when requesting a revised plan."});
        }
        properties["view"] = crate::db::app::view_property();
        json!({"name":self.tool(),"inputSchema":{"type":"object","additionalProperties":false,"properties":properties,"required":required}})
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    subject: String,
    project_alias: String,
    operation: Operation,
    #[serde(default)]
    agent_profile: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    dispatch_url: String,
    credential_file: PathBuf,
    grants: Vec<Grant>,
}

impl Config {
    pub fn load(value: &Value) -> Result<Self, &'static str> {
        let config: Self = serde_json::from_value(value.clone())
            .map_err(|_| "invalid task_control configuration")?;
        if !valid_endpoint(&config.dispatch_url, &config.credential_file, false)
            || config.grants.is_empty()
            || config.grants.iter().any(|g| {
                !crate::db::postgres_admin::valid_grant_subject(&g.subject)
                    || !identifier(&g.project_alias)
                    || match g.operation {
                        Operation::Decide => !g.agent_profile.as_deref().is_some_and(identifier),
                        Operation::Cancel => g.agent_profile.is_some(),
                    }
            })
        {
            return Err("task_control requires a private canonical endpoint and explicit subject, project and operation grants");
        }
        Ok(config)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cancel {
    project_alias: String,
    task_id: Uuid,
    expected_revision: u64,
    idempotency_key: String,
}

#[derive(Deserialize)]
struct Receipt {
    protocol_version: u32,
    event: ControlEvent,
}
#[derive(Deserialize)]
struct ControlEvent {
    kind: String,
    request_id: String,
    task_id: Uuid,
    project_alias: String,
    base_revision: i64,
    revision: i64,
    status: String,
}

pub(crate) struct Controls {
    config: Config,
    pub(crate) client: Arc<SubmitClient>,
}
const DENIED: &str = "task control is not granted";
const UNCERTAIN: &str = "runner control receipt unavailable. Retry with the same idempotency key";
impl Controls {
    pub(crate) fn new(config: Config) -> Self {
        Self {
            client: Arc::new(RunnerSubmitClient::new(
                &config.dispatch_url,
                &config.credential_file,
            )),
            config,
        }
    }
    fn grants<'a>(
        &'a self,
        principal: &'a Principal,
        operation: Operation,
    ) -> impl Iterator<Item = &'a Grant> {
        self.config.grants.iter().filter(move |g| {
            principal.has_scope("read")
                && principal.subject.as_deref() == Some(&g.subject)
                && g.operation == operation
        })
    }
    pub(crate) fn tools(&self, principal: &Principal) -> Vec<Value> {
        [Operation::Cancel, Operation::Decide]
            .into_iter()
            .filter(|op| self.grants(principal, *op).next().is_some())
            .map(Operation::schema)
            .collect()
    }

    pub(crate) fn execute(
        &self,
        tool: &str,
        principal: &Principal,
        args: &Value,
    ) -> Result<Value, String> {
        let op = match tool {
            "forge.work_cancel" => Operation::Cancel,
            "forge.decide" => Operation::Decide,
            _ => return Err(DENIED.into()),
        };
        if self.grants(principal, op).next().is_none() {
            return Err(DENIED.into());
        }
        let id = Uuid::new_v4().to_string();
        let (mut body, key, profile) = match op {
            Operation::Cancel => {
                let cancel: Cancel = serde_json::from_value(args.clone())
                    .map_err(|_| "invalid cancellation fields")?;
                (
                    json!({"kind":"work_cancel","request_id":id,"project_alias":cancel.project_alias,"task_id":cancel.task_id,
                    "expected_revision":cancel.expected_revision}),
                    cancel.idempotency_key,
                    None,
                )
            }
            Operation::Decide => {
                let mut decide: crate::Decide = serde_json::from_value(args.clone())
                    .map_err(|_| "invalid plan decision fields")?;
                decide.validate_note()?;
                decide.task_id = Uuid::parse_str(&decide.task_id)
                    .map_err(|_| "invalid decision identity")?
                    .to_string();
                decide.plan_attempt_id = Uuid::parse_str(&decide.plan_attempt_id)
                    .map_err(|_| "invalid decision identity")?
                    .to_string();
                if decide.plan_sha256.len() != 64
                    || !decide
                        .plan_sha256
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                {
                    return Err("invalid decision identity".into());
                }
                (
                    decide.dispatch_body(&id),
                    decide.idempotency_key,
                    Some(decide.agent_profile),
                )
            }
        };
        if !self
            .grants(principal, op)
            .any(|g| body["project_alias"] == g.project_alias && g.agent_profile == profile)
        {
            return Err(DENIED.into());
        }
        let base = body["expected_revision"]
            .as_i64()
            .filter(|n| *n > 0 && *n < i64::MAX)
            .ok_or("invalid expected revision")?;
        if key.trim().is_empty() || key.len() > 128 {
            return Err("invalid idempotency key".into());
        }
        body["idempotency_key"] = json!(crate::db::util::sha256_hex(
            json!(["forge-mcp-control-v1", principal.subject, op.tool(), key])
                .to_string()
                .as_bytes()
        ));
        let reply = self
            .client
            .execute(SubmitRequest {
                destination: op.destination(),
                request_id: id.clone(),
                body: serde_json::to_vec(&body).unwrap(),
            })
            .map_err(|_| UNCERTAIN)?;
        let (status, kind) = match op {
            Operation::Cancel => (200, "work_cancel_recorded"),
            Operation::Decide => (202, "work_plan_decided"),
        };
        if reply.status != status {
            return Err(match reply.status {
                401 | 403 => DENIED,
                409 => "task control conflicts with the current revision or idempotency key",
                400 => "runner rejected task control",
                _ => UNCERTAIN,
            }
            .into());
        }
        if reply.body.len() > 32 * 1024 {
            return Err(UNCERTAIN.into());
        }
        let receipt: Receipt = serde_json::from_slice(&reply.body).map_err(|_| UNCERTAIN)?;
        let event = receipt.event;
        let settled = match op {
            Operation::Cancel => matches!(event.status.as_str(), "cancel_requested" | "cancelled"),
            Operation::Decide => event.status == "queued",
        };
        if receipt.protocol_version != 1
            || event.kind != kind
            || event.request_id != id
            || body["task_id"] != event.task_id.to_string()
            || body["project_alias"] != event.project_alias
            || event.base_revision != base
            || event.revision != base + 1
            || !settled
        {
            return Err(UNCERTAIN.into());
        }
        Ok(
            json!({"task_id":event.task_id,"status":event.status,"revision":event.revision,"event":kind}),
        )
    }
}

#[cfg(test)]
#[path = "task_control_test.rs"]
mod tests;
