//! Authenticated MCP ingress to the native runner's work submission route.

use std::path::PathBuf;
use std::time::Duration;

use forge_mcp::{McRequest, WorkSubmit, WORK_SUBMIT_DESTINATION, WORK_SUBMIT_TOOL};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::auth::Principal;

const MAX_DISPATCH_BYTES: usize = 32 * 1024;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    dispatch_url: String,
    credential_file: PathBuf,
    grants: Vec<Grant>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    subject: String,
    project_alias: String,
    agent_profile: String,
}

fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

impl Config {
    pub(crate) fn load(value: &Value) -> Result<Self, &'static str> {
        let config: Self = serde_json::from_value(value.clone())
            .map_err(|_| "invalid task_submit configuration")?;
        let uri = config
            .dispatch_url
            .parse::<ureq::http::Uri>()
            .map_err(|_| "invalid task_submit dispatch URL")?;
        let host = uri.host().ok_or("missing task_submit dispatch host")?;
        let loopback = matches!(host, "127.0.0.1" | "[::1]");
        if !(uri.scheme_str() == Some("https") || uri.scheme_str() == Some("http") && loopback)
            || uri.path() != "/v1/dispatch"
            || uri.query().is_some()
            || uri.authority().is_some_and(|a| a.as_str().contains('@'))
            || config.dispatch_url.contains('#')
            || !config.credential_file.is_absolute()
            || config.grants.is_empty()
        {
            return Err("task_submit requires a private runner dispatch URL, absolute credential file and grants");
        }
        for grant in &config.grants {
            let static_id = grant
                .subject
                .strip_prefix("static:")
                .is_some_and(crate::auth::is_token_id);
            if !static_id || !identifier(&grant.project_alias) || !identifier(&grant.agent_profile)
            {
                return Err("invalid task_submit grant");
            }
        }
        Ok(config)
    }
}

pub(crate) fn tool_json() -> Value {
    let mut schema = WorkSubmit::input_schema();
    schema["properties"]["view"] = crate::app::view_property();
    json!({
        "name": WORK_SUBMIT_TOOL,
        "title": "Queue a Forge planning task",
        "description": "Submit a planning task to Mission Control. Keep the same idempotency key if retrying the same submission. Returns the task ID and its initial queued event.",
        "inputSchema": schema,
        "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
    })
}

#[derive(Deserialize)]
struct Receipt {
    protocol_version: u16,
    event: SubmittedEvent,
}

#[derive(Deserialize)]
struct SubmittedEvent {
    task_id: String,
    kind: String,
    request_id: String,
    project_alias: String,
    revision: u64,
    status: String,
    recipe_digest: String,
}

pub(crate) struct Submitter {
    config: Config,
    client: ureq::Agent,
}

impl Submitter {
    pub(crate) fn new(config: Config) -> Self {
        let client = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(10)))
            .build()
            .into();
        Self { config, client }
    }

    pub(crate) fn discoverable(&self, principal: &Principal) -> bool {
        principal.has_scope("read")
            && self
                .config
                .grants
                .iter()
                .any(|grant| principal.subject.as_ref() == Some(&grant.subject))
    }

    pub(crate) fn submit(&self, principal: &Principal, args: &Value) -> Result<Value, String> {
        if !self.discoverable(principal) {
            return Err("task submission is not granted".into());
        }
        let McRequest::WorkSubmit(mut work) = forge_mcp::parse_tool_call(WORK_SUBMIT_TOOL, args)
            .map_err(|_| "expected the declared work submission fields")?
        else {
            unreachable!()
        };
        let subject = principal
            .subject
            .as_deref()
            .ok_or("task submission is not granted")?;
        if !self.config.grants.iter().any(|grant| {
            grant.subject == subject
                && grant.project_alias == work.project_alias
                && grant.agent_profile == work.agent_profile
        }) {
            return Err("task submission is not granted on this project and agent profile".into());
        }
        if work.idempotency_key.trim().is_empty() || work.idempotency_key.len() > 128 {
            return Err("idempotency_key must contain 1–128 bytes".into());
        }

        // A caller's key is stable across token rotation, with a separate
        // namespace for each authenticated subject.
        let material = json!(["mcp-work-submit-v1", subject, work.idempotency_key]).to_string();
        work.idempotency_key = crate::util::sha256_hex(material.as_bytes());
        let request_id = uuid::Uuid::new_v4().to_string();
        let body = work.dispatch_body(&request_id).to_string();
        if body.len() > MAX_DISPATCH_BYTES {
            return Err("work submission exceeds the runner request size".into());
        }
        let credential = crate::credential_file::read(&self.config.credential_file)
            .map_err(|_| "task submission credential is unavailable")?;
        let token = std::str::from_utf8(&credential)
            .ok()
            .map(str::trim)
            .filter(|token| {
                (32..=128).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_hexdigit())
            })
            .ok_or("task submission credential is unavailable")?;

        const UNCERTAIN: &str = "runner receipt unavailable. Retry with the same idempotency key";
        let mut response = self
            .client
            .post(&self.config.dispatch_url)
            .header("Authorization", format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .header("Forge-Envelope-Version", "1")
            .header("Forge-Contract-Version", "1")
            .header("Forge-Request-Id", &request_id)
            .header("Forge-Destination", WORK_SUBMIT_DESTINATION)
            .send(body.as_bytes())
            .map_err(|_| UNCERTAIN)?;
        match response.status().as_u16() {
            202 => {}
            400 => return Err("runner rejected the submission fields".into()),
            401 | 403 => return Err("runner denied this task submission".into()),
            409 => {
                return Err(
                    "submission conflicts with this key, base revision or workflow policy".into(),
                )
            }
            _ => return Err(UNCERTAIN.into()),
        }
        let bytes = response
            .body_mut()
            .with_config()
            .limit(MAX_DISPATCH_BYTES as u64)
            .read_to_vec()
            .map_err(|_| UNCERTAIN)?;
        let receipt: Receipt = serde_json::from_slice(&bytes).map_err(|_| UNCERTAIN)?;
        let event = receipt.event;
        if receipt.protocol_version != 1
            || event.kind != "work_submitted"
            || event.request_id != request_id
            || event.project_alias != work.project_alias
            || event.revision != 1
            || event.status != "queued"
            || uuid::Uuid::parse_str(&event.task_id).is_err()
            || event.recipe_digest.len() != 64
            || !event
                .recipe_digest
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(UNCERTAIN.into());
        }
        let task_id = event.task_id;
        eprintln!("task_submit subject={subject} request_id={request_id} task_id={task_id}");
        Ok(json!({"task_id": task_id, "status": "queued", "event": "queued", "sequence": 1}))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn submission_receipt_rejects_missing_digest_and_duplicate_fields() {
        let event = json!({
            "task_id":"00000000-0000-0000-0000-000000000001",
            "kind":"work_submitted","request_id":"r1","project_alias":"homelab",
            "revision":1,"status":"queued"
        });
        let body = json!({"protocol_version":1,"event":event}).to_string();
        assert!(serde_json::from_str::<Receipt>(&body).is_err());
        let mut event = event;
        event["recipe_digest"] = json!("a".repeat(64));
        let duplicate =
            format!("{{\"protocol_version\":1,\"protocol_version\":1,\"event\":{event}}}");
        assert!(serde_json::from_str::<Receipt>(&duplicate).is_err());
    }

    const GRANTED_SUBJECT: &str = "static:0123456789ab";
    const ROLE_SCOPE: &str = "task submission is not granted";
    const PROJECT_PROFILE: &str =
        "task submission is not granted on this project and agent profile";
    const BLANK_KEY: &str = "idempotency_key must contain 1–128 bytes";
    const OVERSIZED: &str = "work submission exceeds the runner request size";
    const MISSING_CREDENTIAL: &str = "task submission credential is unavailable";
    const TRANSPORT: &str = "runner receipt unavailable. Retry with the same idempotency key";

    fn load_config() -> Config {
        Config::load(&json!({
            "dispatch_url": "http://127.0.0.1:9/v1/dispatch",
            "credential_file": "/no/such/forge-mcp-db-task-submit-credential",
            "grants": [{
                "subject": GRANTED_SUBJECT,
                "project_alias": "homelab",
                "agent_profile": "planner"
            }]
        }))
        .expect("dummy task_submit config")
    }

    fn caller(read: bool, subject: Option<&str>) -> Principal {
        Principal {
            token_id: "0123456789ab".into(),
            name: "dummy".into(),
            scopes: if read {
                BTreeSet::from(["read".to_string()])
            } else {
                BTreeSet::new()
            },
            subject: subject.map(str::to_string),
        }
    }

    fn work(project: &str, profile: &str, key: &str, prompt: &str) -> Value {
        json!({
            "project_alias": project,
            "base_revision": "0123456789abcdef0123456789abcdef01234567",
            "agent_profile": profile,
            "prompt": prompt,
            "acceptance_criteria": "dummy acceptance",
            "idempotency_key": key,
            "workflow_policy_digest": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
        })
    }

    fn assert_pre_transport(principal: &Principal, args: &Value, class: &str) {
        let error = Submitter::new(load_config())
            .submit(principal, args)
            .expect_err("rejection before transport");
        assert_eq!(error, class);
        assert_ne!(error, TRANSPORT);
        assert!(!error.to_ascii_lowercase().contains("postgres"));
    }

    #[test]
    fn submit_rejects_role_or_scope_before_transport() {
        let args = work("homelab", "planner", "dummy-key", "plan the change");
        assert_pre_transport(&caller(false, Some(GRANTED_SUBJECT)), &args, ROLE_SCOPE);
        assert_pre_transport(
            &caller(true, Some("static:ffffffffffff")),
            &args,
            ROLE_SCOPE,
        );
        assert_pre_transport(&caller(true, None), &args, ROLE_SCOPE);
    }

    #[test]
    fn submit_rejects_project_or_profile_before_transport() {
        let principal = caller(true, Some(GRANTED_SUBJECT));
        assert_pre_transport(
            &principal,
            &work("other", "planner", "dummy-key", "plan the change"),
            PROJECT_PROFILE,
        );
        assert_pre_transport(
            &principal,
            &work("homelab", "other", "dummy-key", "plan the change"),
            PROJECT_PROFILE,
        );
    }

    #[test]
    fn submit_rejects_blank_key_before_transport() {
        assert_pre_transport(
            &caller(true, Some(GRANTED_SUBJECT)),
            &work("homelab", "planner", "   ", "plan the change"),
            BLANK_KEY,
        );
    }

    #[test]
    fn submit_rejects_oversized_payload_before_transport() {
        assert_pre_transport(
            &caller(true, Some(GRANTED_SUBJECT)),
            &work(
                "homelab",
                "planner",
                "dummy-key",
                &"p".repeat(MAX_DISPATCH_BYTES),
            ),
            OVERSIZED,
        );
    }

    #[test]
    fn submit_rejects_missing_credential_before_transport() {
        assert_pre_transport(
            &caller(true, Some(GRANTED_SUBJECT)),
            &work("homelab", "planner", "dummy-key", "plan the change"),
            MISSING_CREDENTIAL,
        );
    }
}
