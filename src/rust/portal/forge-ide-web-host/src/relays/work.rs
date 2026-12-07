//! Admitted coding-task transport. Agent execution remains in the native worker.
use super::chat::{ChatRelay, ChatRelayFactory};
use super::presence::{PresenceReader, PresenceReaderFactory};
use crate::{service::Rejection, ChatConfig, HostError};
use forge_core::ingress::Header;
use forge_core::provider::Factory;
use forge_ide_ui::protocol::{valid_work_name, WorkReply, WorkRequest};
pub use forge_ide_ui::protocol::{WorkFailure as Failure, WorkMode};
use forge_ide_ui::protocol::{WorkFailureReason, WorkPlanDecision};
use hyper::body::Bytes;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, net::SocketAddr, path::PathBuf, time::Instant};

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkConfig {
    pub endpoint: SocketAddr,
    pub token_file: PathBuf,
    pub allowed_projects: Vec<String>,
    pub allowed_profiles: Vec<String>,
    pub allowed_modes: Vec<WorkMode>,
    #[serde(default)]
    pub mcp_presence: Option<crate::McpPresenceConfig>,
}
impl WorkConfig {
    pub(crate) fn validate(&self) -> Result<(), HostError> {
        if !self.endpoint.ip().is_loopback()
            || self.endpoint.port() == 0
            || !self.token_file.is_absolute()
            || !valid_names(&self.allowed_projects)
            || !valid_names(&self.allowed_profiles)
            || self.allowed_modes.is_empty()
            || self.allowed_modes.len() > 3
            || self
                .allowed_modes
                .iter()
                .map(|m| m.label())
                .collect::<BTreeSet<_>>()
                .len()
                != self.allowed_modes.len()
        {
            return Err(HostError::Configuration("invalid work transport or grants"));
        }
        if let Some(presence) = &self.mcp_presence {
            presence.validate()?;
        }
        Ok(())
    }
    fn admits(&self, request: &WorkRequest) -> bool {
        request
            .project_alias()
            .is_none_or(|p| self.allowed_projects.iter().any(|v| v == p))
            && match request {
                WorkRequest::WorkSubmit {
                    mode,
                    agent_profile,
                    ..
                } => {
                    self.allowed_modes.contains(mode)
                        && self.allowed_profiles.contains(agent_profile)
                }
                WorkRequest::WorkResume { agent_profile, .. } => {
                    self.allowed_profiles.contains(agent_profile)
                }
                WorkRequest::WorkReviewDecide {
                    decision,
                    agent_profile,
                    ..
                } => {
                    !decision.begins_execution()
                        || self.allowed_modes.contains(&WorkMode::Implement)
                            && self.allowed_profiles.contains(agent_profile)
                }
                WorkRequest::WorkRepair { agent_profile, .. } => {
                    self.allowed_modes.contains(&WorkMode::Implement)
                        && self.allowed_profiles.contains(agent_profile)
                }
                // The scoped Work service rechecks the exact publication,
                // candidate and owner authority. No model starts on this path.
                WorkRequest::WorkPublicationRetry { .. } => true,
                WorkRequest::WorkPlanDecide {
                    decision,
                    agent_profile,
                    ..
                } => {
                    // Cancel does not start execution and remains available
                    // after a profile is removed. The backend owns artifact CAS
                    // and idempotency: do not strand a committed receipt replay
                    // by requiring the task to still have its old Plan mode.
                    *decision == WorkPlanDecision::Cancel
                        || self.allowed_modes.contains(&decision.mode())
                            && self.allowed_profiles.contains(agent_profile)
                }
                _ => true,
            }
    }
}
pub(crate) fn valid_names(values: &[String]) -> bool {
    !values.is_empty()
        && values.len() <= 64
        && values.iter().all(|v| valid_work_name(v, 64))
        && values.iter().collect::<BTreeSet<_>>().len() == values.len()
}
pub(crate) fn transport(endpoint: SocketAddr, token_file: PathBuf) -> ChatRelayFactory {
    ChatRelayFactory(ChatConfig {
        endpoint,
        token_file,
        workspace_persistence: false,
        async_dispatch: false,
        mail_enabled: false,
        mail_archive_enabled: false,
    })
}
#[derive(Clone)]
pub(crate) struct WorkRelayFactory(pub WorkConfig);
impl Factory<WorkRelay> for WorkRelayFactory {
    type Error = HostError;
    fn create(&self) -> Result<WorkRelay, HostError> {
        self.0.validate()?;
        Ok(WorkRelay {
            relay: transport(self.0.endpoint, self.0.token_file.clone()).create()?,
            grants: self.0.clone(),
            presence: self
                .0
                .mcp_presence
                .as_ref()
                .map(PresenceReaderFactory::new)
                .map(|f| f.create())
                .transpose()?,
        })
    }
}
pub(crate) struct WorkRelay {
    relay: ChatRelay,
    grants: WorkConfig,
    presence: Option<Box<dyn PresenceReader>>,
}
pub(crate) fn handles(destination: &str) -> bool {
    destination.starts_with("ide.work.")
}
pub(crate) fn is_destination(destination: &str) -> bool {
    WorkRequest::is_destination(destination)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Envelope<T> {
    pub protocol_version: u16,
    pub event: T,
}

impl WorkRelay {
    fn call(
        &self,
        request: &WorkRequest,
        bytes: Vec<u8>,
        deadline: Instant,
    ) -> Option<(u16, Bytes, Envelope<WorkReply>)> {
        let (status, body) = self
            .relay
            .dispatch_work_metadata(
                request.destination(),
                request.request_id(),
                bytes,
                deadline,
                request.defect_metadata_version(),
            )
            .ok()?;
        let mut reply: Envelope<WorkReply> = serde_json::from_slice(&body).ok()?;
        if let WorkReply::WorkCatalog { mcp_presence, .. } = &mut reply.event {
            *mcp_presence = None;
        }
        (reply.protocol_version == 1 && reply.event.valid_for(request, status.as_u16()))
            .then_some((status.as_u16(), body, reply))
    }
    pub(crate) fn dispatch(
        &self,
        header: &Header,
        body: &[u8],
        deadline: Instant,
    ) -> Result<(u16, Bytes), Rejection> {
        // Structured defect evidence shares the existing single submission envelope.
        if body.len() > 32_768 {
            return failed(header, Failure::InvalidRequest);
        }
        let Ok(request) = serde_json::from_slice::<WorkRequest>(body) else {
            return invalid_submission(header, body);
        };
        if !request.is_valid() {
            return invalid_submission(header, body);
        }
        if request.request_id() != header.request_id()
            || request.destination() != header.route().destination()
        {
            return failed(header, Failure::InvalidRequest);
        }
        if !self.grants.admits(&request) {
            return failed(header, Failure::Denied);
        }
        // Resume and repair start execution: check the saved mode independently of
        // the runner's broader grants before sending the mutation.
        let inspect_source = matches!(
            &request,
            WorkRequest::WorkResume { .. } | WorkRequest::WorkRepair { .. }
        ) || matches!(&request, WorkRequest::WorkReviewDecide { decision, .. } if decision.begins_execution());
        if inspect_source {
            let get = WorkRequest::WorkGet {
                defect_metadata_version: Some(1),
                request_id: request.request_id().into(),
                project_alias: request.project_alias().unwrap_or_default().into(),
                task_id: request.task_id().unwrap_or_default().into(),
            };
            let encoded = serde_json::to_vec(&get).map_err(|_| Rejection::Unavailable)?;
            let Some((status, raw, detail)) = self.call(&get, encoded, deadline) else {
                return failed(header, Failure::Unavailable);
            };
            if let WorkReply::WorkOpened { task, .. } = detail.event {
                if !self.grants.allowed_modes.contains(&task.mode) {
                    return failed(header, Failure::Denied);
                }
                if !matches!(&request, WorkRequest::WorkResume { .. })
                    && task.mode != WorkMode::Implement
                {
                    return failed(header, Failure::Denied);
                }
            } else {
                return Ok((status, raw));
            }
        }
        let mut result = self.call(&request, body.to_vec(), deadline);
        // Only a catalog read may fall back to an older runner that explicitly
        // rejects the optional negotiation. Never retry a write or an outage.
        if matches!(
            &request,
            WorkRequest::WorkCatalog {
                workflow_options_version: Some(1),
                ..
            }
        ) && matches!(
            &result,
            Some((
                400,
                _,
                Envelope {
                    event: WorkReply::WorkFailed {
                        code: Failure::InvalidRequest,
                        ..
                    },
                    ..
                }
            ))
        ) {
            let legacy = WorkRequest::WorkCatalog {
                request_id: request.request_id().into(),
                workflow_options_version: None,
            };
            let bytes = serde_json::to_vec(&legacy).map_err(|_| Rejection::Unavailable)?;
            result = self.call(&legacy, bytes, deadline);
        }
        let Some((status, raw, mut reply)) = result else {
            return failed(header, Failure::Unavailable);
        };
        let is_catalog = matches!(reply.event, WorkReply::WorkCatalog { .. });
        if let WorkReply::WorkCatalog {
            projects,
            profiles,
            agent_branches,
            mcp_presence,
            ..
        } = &mut reply.event
        {
            // Only the configured host reader may supply connection presence.
            *mcp_presence = self.presence.as_ref().map(|reader| reader.read(deadline));
            projects.retain(|p| self.grants.allowed_projects.contains(&p.alias));
            profiles.retain(|p| self.grants.allowed_profiles.contains(&p.alias));
            for profile in profiles.iter_mut() {
                profile
                    .modes
                    .retain(|mode| self.grants.allowed_modes.contains(mode));
            }
            profiles.retain(|p| !p.modes.is_empty());
            for project in projects.iter_mut() {
                if !matches!(
                    &request,
                    WorkRequest::WorkCatalog {
                        workflow_options_version: Some(1),
                        ..
                    }
                ) {
                    project.workflow_options.clear();
                } else {
                    project.workflow_options.retain(|policy| {
                        profiles.iter().any(|profile| {
                            profile.alias == policy.author_profile
                                && profile.transport
                                    != Some(forge_ide_ui::protocol::WorkTransport::ExternalDb)
                                && profile.modes.contains(&WorkMode::Plan)
                                && profile.modes.contains(&WorkMode::Implement)
                        }) && profiles.iter().any(|profile| {
                            profile.alias == policy.reviewer_profile
                                && profile.modes.contains(&WorkMode::Review)
                        })
                    });
                }
            }
            agent_branches.retain(|b| {
                self.grants.allowed_projects.contains(&b.project_alias)
                    && self.grants.allowed_profiles.contains(&b.agent_profile)
            });
        }
        if !reply.event.valid_for(&request, status) {
            return failed(header, Failure::Unavailable);
        }
        if is_catalog {
            Ok((
                status,
                Bytes::from(serde_json::to_vec(&reply).map_err(|_| Rejection::Unavailable)?),
            ))
        } else {
            Ok((status, raw))
        }
    }
}
fn invalid_submission(header: &Header, bytes: &[u8]) -> Result<(u16, Bytes), Rejection> {
    let reason = serde_json::from_slice::<serde_json::Value>(bytes)
        .ok()
        .and_then(|body| {
            (body.get("defect_metadata_version").and_then(|v| v.as_u64()) == Some(1)
                && body.get("kind").and_then(|v| v.as_str()) == Some("work_submit")
                && (body.get("defect").is_some_and(|v| !v.is_null())
                    || body.get("task_kind").is_some_and(|v| v != "feature")))
            .then_some(WorkFailureReason::DefectFields)
        });
    failure_with_reason(header, Failure::InvalidRequest, reason)
}

pub(crate) fn failed(header: &Header, code: Failure) -> Result<(u16, Bytes), Rejection> {
    failure_with_reason(header, code, None)
}
fn failure_with_reason(
    header: &Header,
    code: Failure,
    reason: Option<WorkFailureReason>,
) -> Result<(u16, Bytes), Rejection> {
    let body = Envelope {
        protocol_version: 1,
        event: WorkReply::WorkFailed {
            request_id: header.request_id().to_owned(),
            code,
            reason,
        },
    };
    Ok((
        code.status(),
        Bytes::from(serde_json::to_vec(&body).map_err(|_| Rejection::Unavailable)?),
    ))
}
