//! Pure transport declaration data consumed by the generated browser worker.
use super::component;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// Pure declaration data consumed by the generated transport adapter. Never JS.
#[derive(Clone, Debug, Serialize)]
pub struct HeaderBinding {
    pub name: String,
    pub literal: Option<String>,
    pub field: Option<String>,
}
impl HeaderBinding {
    pub fn literal(name: &str, value: &str) -> Self {
        Self {
            name: name.into(),
            literal: Some(value.into()),
            field: None,
        }
    }
    pub fn field(name: &str, path: &str) -> Self {
        Self {
            name: name.into(),
            literal: None,
            field: Some(path.into()),
        }
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct RequestBinding {
    pub kind: String,
    pub request_id: String,
    pub headers: Vec<HeaderBinding>,
    pub csrf: bool,
    pub deadline: Option<String>,
    pub timeout_ms: Option<u32>,
    pub accept_events: Vec<String>,
    pub error_events: Vec<String>,
    pub policy: RequestPolicy,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Conditions the worker applies before dispatching a browser request.
#[derive(Clone, Debug, Default, Serialize)]
pub struct RequestPolicy {
    pub delay_ms: Option<u32>,
    pub wait_for_slot_ms: Option<u32>,
    pub expire_session_on_denial: bool,
    pub expire_session_on_unauthenticated: bool,
    /// Exact prepared intent under the Rust-owned local navigation snapshot.
    pub local_checkpoint_path: Option<String>,
    /// Accept a direct typed event reply without an outer `{protocol_version, event}` wrapper.
    #[serde(skip_serializing_if = "is_false")]
    pub bare_reply: bool,
}

/// Turn a typed effect into a delayed model event. A new effect of the same
/// kind supersedes the previous timer.
#[derive(Clone, Debug, Serialize)]
pub struct TimerBinding {
    pub effect_kind: String,
    pub event_kind: String,
    pub argument_field: String,
    pub delay_ms: u32,
}
/// Opt-in workspace checkpointing configuration for the generated worker.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WorkspaceCheckpoint {
    /// Same-origin endpoint accepting workspace restore/save requests.
    pub endpoint: String,
}

impl WorkspaceCheckpoint {
    pub fn new(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint: endpoint.into(),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Transport {
    pub initial_event: String,
    /// Opt-in workspace checkpointing endpoint. When `None`, the worker performs
    /// no workspace checkpoint requests.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_checkpoint: Option<WorkspaceCheckpoint>,
    /// Preserve dormant snapshot fields without requesting optional hydration.
    pub preserve_workspace_chat: bool,
    /// Bounded URL fragments mapped to existing typed application events.
    /// Applied once, after admitted session and workspace restoration.
    pub entry_actions: BTreeMap<String, String>,
    pub bindings: Vec<RequestBinding>,
    pub timers: Vec<TimerBinding>,
}
impl Transport {
    /// Construct a minimal transport without workspace checkpointing, timers, or entry actions.
    pub fn minimal(initial_event: impl Into<String>, bindings: Vec<RequestBinding>) -> Self {
        Self {
            initial_event: initial_event.into(),
            workspace_checkpoint: None,
            preserve_workspace_chat: false,
            entry_actions: BTreeMap::new(),
            bindings,
            timers: Vec::new(),
        }
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        fn path(s: &str) -> bool {
            s.len() <= 128 && s.split('.').count() <= 6 && s.split('.').all(component::key)
        }
        if let Some(checkpoint) = &self.workspace_checkpoint {
            if !component::is_valid_route(&checkpoint.endpoint) {
                return Err("invalid workspace checkpoint endpoint");
            }
        }
        if !component::key(&self.initial_event)
            || self.bindings.is_empty()
            || self.bindings.len() > 48
            || self.timers.len() > 8
            || self.entry_actions.len() > 16
            || self
                .entry_actions
                .iter()
                .any(|(fragment, event)| !component::key(fragment) || !component::key(event))
        {
            return Err("invalid transport declarations");
        }
        let mut kinds = BTreeSet::new();
        for b in &self.bindings {
            if !component::key(&b.kind)
                || b.kind == "abort"
                || !kinds.insert(&b.kind)
                || !path(&b.request_id)
                || b.headers.len() > 12
                || b.accept_events.is_empty()
                || b.accept_events.len() > 8
                || b.error_events.len() > 8
                || b.accept_events
                    .iter()
                    .chain(&b.error_events)
                    .any(|v| !component::key(v))
                || b.timeout_ms.is_some_and(|ms| !(100..=30_000).contains(&ms))
                || b.deadline.as_ref().is_some_and(|v| !path(v))
            {
                return Err("invalid request binding");
            }
            if [b.policy.delay_ms, b.policy.wait_for_slot_ms]
                .into_iter()
                .flatten()
                .any(|ms| !(1..=30_000).contains(&ms))
                || ((b.policy.expire_session_on_denial
                    || b.policy.expire_session_on_unauthenticated
                    || b.policy.local_checkpoint_path.is_some())
                    && !b.csrf)
                || b.policy
                    .local_checkpoint_path
                    .as_deref()
                    .is_some_and(|p| !path(p))
            {
                return Err("invalid request policy");
            }
            let mut headers = BTreeSet::new();
            for h in &b.headers {
                if !h.name.starts_with("Forge-")
                    || !component::key(&h.name)
                    || h.name.eq_ignore_ascii_case("Forge-CSRF")
                    || !headers.insert(h.name.to_ascii_lowercase())
                {
                    return Err("invalid header binding");
                }
                match (&h.literal, &h.field) {
                    (Some(s), None)
                        if !s.is_empty()
                            && s.len() <= 128
                            && s.bytes().all(|b| b.is_ascii_graphic()) => {}
                    (None, Some(s)) if path(s) => {}
                    _ => return Err("invalid header value declaration"),
                }
            }
        }
        for timer in &self.timers {
            if !component::key(&timer.effect_kind)
                || timer.effect_kind == "abort"
                || !kinds.insert(&timer.effect_kind)
                || !component::key(&timer.event_kind)
                || !component::key(&timer.argument_field)
                || timer.argument_field == "kind"
                || !(1..=30_000).contains(&timer.delay_ms)
            {
                return Err("invalid timer binding");
            }
        }
        Ok(())
    }
}
