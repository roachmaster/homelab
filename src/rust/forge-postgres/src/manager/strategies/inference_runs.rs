//! Validates standalone inference requests and applies run reconciliation policy.

use crate::dao::inference_runs::{InferenceRunStatements, InferenceRunsDao, RunAdmission};
use crate::io_client::TransactionMode;
use forge_work::WorkError;
use serde_json::{json, Value};
use uuid::Uuid;

const OWNER: &str = "mission-control";
const MAX_MESSAGES: usize = 64;
pub const RECONCILE_BATCH: usize = 20;
pub const DEFAULT_MODEL: &str = "gpt-oss-20b";
pub const SECOND_MODEL: &str = "qwen2.5-coder-7b";

fn rejected(code: &str) -> WorkError {
    WorkError::rejected(400, code)
}

// Previous admissions hashed json.dumps(sort_keys=True), including Python float
// spelling, ASCII escapes and spaces. Retries must reach the same durable run.
fn fingerprint(v: &Value) -> String {
    fn encode(v: &Value) -> String {
        match v {
            Value::Object(m) => {
                let mut keys = m.keys().collect::<Vec<_>>();
                keys.sort_unstable();
                let fields = keys
                    .into_iter()
                    .map(|k| format!("{}: {}", encode(&json!(k)), encode(&m[k])))
                    .collect::<Vec<_>>();
                format!("{{{}}}", fields.join(", "))
            }
            Value::Array(a) => format!("[{}]", a.iter().map(encode).collect::<Vec<_>>().join(", ")),
            Value::String(_) => {
                let mut out = String::new();
                for c in v.to_string().chars() {
                    if c as u32 > 126 {
                        for part in c.encode_utf16(&mut [0u16; 2]) {
                            out.push_str(&format!("\\u{part:04x}"));
                        }
                    } else {
                        out.push(c)
                    }
                }
                out
            }
            Value::Number(n) if n.is_f64() => {
                let value = n.as_f64().unwrap();
                let repr = format!("{value:?}");
                if let Some((n, e)) = repr.split_once('e') {
                    if let Ok(exp) = e.parse::<i32>() {
                        return format!("{n}e{exp:+03}");
                    }
                }
                repr
            }
            other => other.to_string(),
        }
    }
    forge_work::canonical::sha256_hex(encode(v).as_bytes())
}

pub(crate) struct InferenceRunsManager {
    dao: InferenceRunsDao,
}

impl InferenceRunsManager {
    pub(crate) fn new(dao: InferenceRunsDao) -> Self {
        Self { dao }
    }

    pub(crate) fn submit(
        &self,
        body: &Value,
        key: Option<&str>,
        default_model: &str,
        allow_partial: bool,
    ) -> Result<Value, WorkError> {
        if !body.as_object().is_some_and(|o| {
            o.keys().all(|s| {
                matches!(
                    s.as_str(),
                    "model"
                        | "messages"
                        | "max_tokens"
                        | "temperature"
                        | "stream"
                        | "conversation_id"
                )
            })
        }) || body.get("stream").is_some_and(|v| v != false)
        {
            return Err(rejected("invalid_chat"));
        }
        let messages = &body["messages"];
        let valid = messages.as_array().is_some_and(|items| {
            (1..=MAX_MESSAGES).contains(&items.len())
                && items.iter().any(|m| m["role"] == "user")
                && items.iter().all(|m| {
                    m.as_object().is_some_and(|o| o.len() == 2)
                        && matches!(m["role"].as_str(), Some("system" | "assistant" | "user"))
                        && m["content"]
                            .as_str()
                            .is_some_and(|s| !s.trim().is_empty() && !s.contains('\0'))
                })
                && items
                    .iter()
                    .filter_map(|m| m["content"].as_str())
                    .map(str::len)
                    .sum::<usize>()
                    <= 65536
        });
        if !valid {
            return Err(rejected("invalid_messages"));
        }
        let invalid = || rejected("invalid_inference_settings");
        let model = body
            .get("model")
            .map_or(Some(default_model), Value::as_str)
            .filter(|m| matches!(*m, DEFAULT_MODEL | SECOND_MODEL))
            .ok_or_else(invalid)?;
        let max = body
            .get("max_tokens")
            .map_or(Some(256), Value::as_i64)
            .filter(|n| (1..=2048).contains(n))
            .ok_or_else(invalid)?;
        let temp = body
            .get("temperature")
            .map_or(Some(0.0), Value::as_f64)
            .filter(|n| (0.0..=2.0).contains(n))
            .ok_or_else(invalid)?;
        if key.is_some_and(|k| {
            k.is_empty()
                || k.len() > 96
                || !k
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
        }) {
            return Err(rejected("invalid_request_id"));
        }
        let request_id = key
            .map(str::to_owned)
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let explicit = !body["conversation_id"].is_null();
        let conv = if explicit {
            body["conversation_id"]
                .as_str()
                .and_then(|s| Uuid::parse_str(s).ok())
                .ok_or_else(|| rejected("invalid_request"))?
        } else {
            Uuid::new_v5(
                &Uuid::NAMESPACE_URL,
                format!("forge-agent:{OWNER}:{request_id}").as_bytes(),
            )
        };
        let digest = fingerprint(
            &json!({"model":model,"messages":messages,"stream":false,"temperature":temp,"max_tokens":max}),
        );
        let settings = json!({"model":model,"temperature":temp,"max_tokens":max,"fingerprint":digest,"allow_partial":allow_partial});
        self.dao
            .transaction(TransactionMode::Default, |mut statements| {
                let run = statements
                    .admit(RunAdmission {
                        conversation: conv,
                        request_id: &request_id,
                        model,
                        fingerprint: &digest,
                        messages,
                        settings: &settings,
                        explicit_conversation: explicit,
                    })?
                    .ok_or_else(|| WorkError::rejected(404, "conversation_not_found"))?;
                if let Some(code) = run["error"].as_str() {
                    let status = match code {
                        "conversation_not_found" | "chat_not_found" => 404,
                        "invalid_request" => 400,
                        "queue_full" => 503,
                        "conversation_limit" => 422,
                        _ => 409,
                    };
                    return Err(WorkError::rejected(status, code));
                }
                Ok(json!({
                    "run_id": run["run_id"],
                    "conversation_id": run["conversation_id"],
                    "status": run["status"],
                }))
            })
    }

    pub(crate) fn lookup(&self, id: &str, after: Option<i64>) -> Result<Value, WorkError> {
        let id = Uuid::parse_str(id).map_err(|_| rejected("invalid_request"))?;
        self.dao
            .transaction(TransactionMode::RepeatableRead, |mut statements| {
                let detail = statements
                    .detail(id, OWNER)?
                    .ok_or_else(|| WorkError::rejected(404, "run_not_found"))?;
                if let Some(after) = after {
                    let events = statements.events(id, after)?;
                    Ok(json!({"run_id":id.to_string(),"status":detail["status"],"events":events}))
                } else {
                    let mut result = detail;
                    if let Some(o) = result.as_object_mut() {
                        for key in ["chat_id", "revision", "finish_reason"] {
                            if o.get(key).is_some_and(Value::is_null) {
                                o.remove(key);
                            }
                        }
                    }
                    Ok(result)
                }
            })
    }

    /// Drain standalone results while their chat and mail counterparts keep separate owners.
    pub(crate) fn reconcile(&self) -> Result<usize, WorkError> {
        let mut processed = 0;
        for _ in 0..RECONCILE_BATCH {
            let found = self
                .dao
                .transaction(TransactionMode::Default, reconcile_one)?;
            if !found {
                break;
            }
            processed += 1;
        }
        Ok(processed)
    }
}

fn reconcile_one(mut statements: InferenceRunStatements<'_, '_, '_>) -> Result<bool, WorkError> {
    let Some(run) = statements.next_candidate(OWNER)? else {
        return Ok(false);
    };
    let outcome = if run.status == "result_ready" {
        statements
            .result(&run)?
            .ok_or_else(|| WorkError::store("Missing GPU outcome"))?
    } else {
        json!({"error": if run.expired()? {"run_deadline_exceeded"} else {"worker_lease_expired"}})
    };
    let error = outcome["error"].as_str();
    let retryable = matches!(
        error,
        Some(
            "worker_lease_expired"
                | "forge_busy"
                | "forge_unavailable"
                | "forge_timeout"
                | "model_not_ready"
        )
    );
    let (kind, data) = if retryable && statements.requeue(run.id)? {
        statements.notify_jobs()?;
        ("retrying", json!({"attempt":run.attempt()?,"error":error}))
    } else {
        let kind = if error.is_some() {
            "failed"
        } else {
            "completed"
        };
        statements.finish(run.id, kind)?;
        if let Some(answer) = outcome["answer"].as_str() {
            statements.append_answer(run.id, run.conversation, answer)?;
        }
        let mut data = if error.is_some() {
            json!({"error":error})
        } else {
            json!({"usage":outcome["usage"]})
        };
        if outcome["finish_reason"] == "length" {
            data["finish_reason"] = json!("length")
        }
        (kind, data)
    };
    statements.append_event(run.id, kind, &data)?;
    statements.notify_events()?;
    if run.status == "result_ready" {
        statements.remove_result(run.id)?;
    }
    Ok(true)
}

#[cfg(test)]
#[path = "tests/inference_runs.rs"]
mod tests;
