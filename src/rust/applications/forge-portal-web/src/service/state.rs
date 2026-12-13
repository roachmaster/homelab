//! Single-owner session, accepted-source, and inspection dispatch state.

use super::dispatch::{Command, Context, Rejection, Reply};
use super::edit_write::{VerifiedSource, Writes};
use super::host::shared;
use super::inspection::{checked_source, InspectionPort};
use crate::protocol::{
    ChatFileContext, FailureKind, Outcome, RequestToken, ResultEvent, SourceDocument,
    SourceOutcome, SourceResultEvent, UiEvent, MAX_ENTRIES, PROTOCOL_VERSION,
};
use crate::relays::chat::ChatRelay;
use crate::session::Session;
use crate::{HostConfig, HostError, SessionAuth};
use forge_core::provider::Singleton;
use forge_ide::remote::{ProjectAlias, RemoteInspectInput};
use forge_ide::remote_source::{RemoteSourceInput, SourceSelection};
use forge_remote::{now_unix_ms, RemoteError};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::time::Instant;

pub(super) struct AcceptedSources {
    pub(super) token: RequestToken,
    pub(super) node_key: String,
    pub(super) project: String,
    pub(super) entries: Vec<Option<SourceSelection>>,
}

pub(super) fn source_selections(
    report: &forge_ide::model::ProjectReport,
    project: &str,
) -> Result<Vec<Option<SourceSelection>>, HostError> {
    use forge_ide::model::{Entry, FileContent};
    let alias = ProjectAlias::new(project).map_err(|_| HostError::InvalidReport)?;
    let mut entries = Vec::new();
    let mut pending = vec![(&report.tree, Vec::new())];
    while let Some((node, path)) = pending.pop() {
        if entries.len() >= MAX_ENTRIES {
            return Err(HostError::Limit);
        }
        let selection = match &node.detail {
            Entry::Directory { children } => {
                for child in children.iter().rev() {
                    let mut next = path.clone();
                    next.push(child.name.clone());
                    pending.push((child, next));
                }
                None
            }
            Entry::File {
                content:
                    FileContent::Text { sha256, .. } | FileContent::RustUnavailable { sha256, .. },
                ..
            } => Some(SourceSelection {
                project: alias.clone(),
                path,
                sha256: *sha256,
            }),
            _ => None,
        };
        entries.push(selection);
    }
    Ok(entries)
}

pub(super) struct State {
    pub(super) chat: Option<Singleton<ChatRelay>>,
    pub(super) session: RefCell<Session>,
    pub(super) accepted_sources: RefCell<Option<AcceptedSources>>,
    pub(super) config: HostConfig,
    pub(super) ports: BTreeMap<String, Box<dyn InspectionPort>>,
    pub(super) writes: RefCell<Writes>,
}

impl State {
    pub(super) fn chat_relay(&self) -> Option<&ChatRelay> {
        self.chat.as_ref().map(shared::<ChatRelay>)
    }

    pub(super) fn verify_file_context(
        &self,
        file: &ChatFileContext,
        request_id: &str,
        deadline: Instant,
    ) -> Result<VerifiedSource, FailureKind> {
        let accepted = self.accepted_sources.borrow();
        let accepted = accepted
            .as_ref()
            .filter(|accepted| {
                accepted.token == file.report
                    && accepted.node_key == file.node_key
                    && accepted.project == file.project
                    && file.report.session_epoch == self.session.borrow().epoch()
            })
            .ok_or(FailureKind::Denied)?;
        let selection = accepted
            .entries
            .get(file.entry as usize)
            .and_then(Clone::clone)
            .ok_or(FailureKind::Denied)?;
        let sha256: String = selection
            .sha256
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        if file.sha256 != sha256 {
            return Err(FailureKind::Denied);
        }
        let node = self
            .config
            .nodes
            .iter()
            .find(|node| node.key == file.node_key)
            .ok_or(FailureKind::Denied)?;
        let port = self
            .ports
            .get(&file.node_key)
            .ok_or(FailureKind::Unavailable)?;
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or(FailureKind::Timeout)?;
        let expires_unix_ms = now_unix_ms()
            .map_err(|_| FailureKind::Unavailable)?
            .saturating_add(remaining.as_millis() as u64);
        let path = forge_ide::remote_source::native_path(&selection.path)
            .map_err(|_| FailureKind::Denied)?;
        let reply = checked_source(
            port.as_ref(),
            RemoteSourceInput {
                target: node.target().clone(),
                selection,
                request_id: request_id.to_owned(),
                expires_unix_ms,
            },
        )
        .map_err(|error| match error {
            RemoteError::Deadline { .. } => FailureKind::Timeout,
            _ => FailureKind::Denied,
        })?;
        Ok(VerifiedSource {
            source: reply.response.payload.text,
            path,
            digest: reply.response.payload.sha256,
        })
    }

    pub(super) fn pair(&self, p: Command, c: &Context) -> Result<Reply, Rejection> {
        let Command::Pair { request_id, code } = p else {
            return Err(Rejection::Invalid);
        };
        if request_id != c.request_id {
            return Err(Rejection::Invalid);
        }
        let mut session = self.session.borrow_mut();
        if !session.pair(&code) {
            return Err(Rejection::Denied);
        }
        Ok(Reply {
            protocol_version: 1,
            event: UiEvent::Paired {
                request_id,
                catalog: session.catalog(),
            },
            csrf: Some(session.csrf()),
            cookie: Some(session.cookie_header()),
        })
    }

    pub(super) fn resume(&self, p: Command, c: &Context) -> Result<Reply, Rejection> {
        let Command::Resume { request_id } = p else {
            return Err(Rejection::Invalid);
        };
        if request_id != c.request_id {
            return Err(Rejection::Invalid);
        }
        let mut session = self.session.borrow_mut();
        let cookie = if self.config.session_auth == SessionAuth::TrustedProxy {
            session.resume_proxy().map_err(|_| Rejection::Unavailable)?;
            Some(session.cookie_header())
        } else {
            None
        };
        let mut catalog = session.catalog();
        catalog.recent_write = self.recent_write(session.epoch());
        Ok(Reply {
            protocol_version: 1,
            event: UiEvent::Paired {
                request_id,
                catalog,
            },
            csrf: Some(session.csrf()),
            cookie,
        })
    }

    pub(super) fn inspect(&self, p: Command, c: &Context) -> Result<Reply, Rejection> {
        let Command::Inspect { request: r } = p else {
            return Err(Rejection::Invalid);
        };
        if r.destination != "ide.inspect"
            || r.contract_version != 1
            || r.token.request_id != c.request_id
            || c.target.as_ref() != Some(&(r.target_node.clone(), r.target_incarnation.clone()))
            || c.expiry != Some(r.expires_unix_ms)
        {
            return Err(Rejection::Invalid);
        }
        {
            let session = self.session.borrow();
            if r.token.session_epoch != session.epoch() {
                return Err(Rejection::Denied);
            }
        }
        let node = self
            .config
            .nodes
            .iter()
            .find(|n| n.key == r.node_key)
            .ok_or(Rejection::Denied)?;
        if node.target().node() != r.target_node
            || node.target().incarnation() != r.target_incarnation
            || !node.projects.contains(&r.project)
        {
            return Err(Rejection::Denied);
        }
        let now = now_unix_ms().map_err(|_| Rejection::Unavailable)?;
        if r.expires_unix_ms <= now
            || r.expires_unix_ms
                > now.saturating_add(self.config.limits.request_timeout.as_millis() as u64)
        {
            return Err(Rejection::Invalid);
        }
        let remaining = c
            .deadline
            .checked_duration_since(Instant::now())
            .ok_or(Rejection::Unavailable)?;
        if remaining.as_millis() == 0 {
            return Err(Rejection::Unavailable);
        }
        let upstream_expiry = r
            .expires_unix_ms
            .min(now.saturating_add(remaining.as_millis() as u64));
        let port = self.ports.get(&r.node_key).ok_or(Rejection::Unavailable)?;
        self.accepted_sources.replace(None);
        let result = port.inspect(RemoteInspectInput {
            target: node.target().clone(),
            project: ProjectAlias::new(r.project.clone()).map_err(|_| Rejection::Invalid)?,
            request_id: r.token.request_id.clone(),
            correlation_id: None,
            expires_unix_ms: upstream_expiry,
        });
        let result = if Instant::now() >= c.deadline {
            Err(RemoteError::Deadline {
                may_have_executed: true,
            })
        } else {
            result
        };
        let outcome = match result {
            Ok(reply) => match source_selections(&reply.response.payload, &r.project).and_then(
                |selections| {
                    super::projection::project_report(reply.response.payload)
                        .map(|report| (report, selections))
                },
            ) {
                Ok((report, selections)) => {
                    self.accepted_sources.replace(Some(AcceptedSources {
                        token: r.token.clone(),
                        node_key: r.node_key.clone(),
                        project: r.project.clone(),
                        entries: selections,
                    }));
                    Outcome::Report { report }
                }
                Err(e) => Outcome::Error {
                    category: if matches!(e, HostError::Limit) {
                        FailureKind::Limit
                    } else {
                        FailureKind::InvalidResponse
                    },
                    message: "report exceeds the browser view contract".into(),
                },
            },
            Err(e) => Outcome::Error {
                category: match e {
                    RemoteError::Unauthenticated | RemoteError::Forbidden => FailureKind::Denied,
                    RemoteError::Deadline { .. } => FailureKind::Timeout,
                    RemoteError::Limit => FailureKind::Limit,
                    RemoteError::InvalidRequest
                    | RemoteError::InvalidResponse
                    | RemoteError::WrongTarget
                    | RemoteError::UnknownRoute => FailureKind::InvalidResponse,
                    _ => FailureKind::Unavailable,
                },
                message: e.to_string(),
            },
        };
        Ok(Reply {
            protocol_version: 1,
            event: UiEvent::Result {
                result: ResultEvent {
                    protocol_version: 1,
                    token: r.token,
                    node_key: r.node_key,
                    project: r.project,
                    outcome,
                },
            },
            csrf: None,
            cookie: None,
        })
    }

    pub(super) fn source(&self, p: Command, c: &Context) -> Result<Reply, Rejection> {
        let Command::Source { request: r } = p else {
            return Err(Rejection::Invalid);
        };
        if r.destination != "ide.source"
            || r.contract_version != 1
            || r.token.request_id != c.request_id
            || c.target.as_ref() != Some(&(r.target_node.clone(), r.target_incarnation.clone()))
            || c.expiry != Some(r.expires_unix_ms)
        {
            return Err(Rejection::Invalid);
        }
        let session = self.session.borrow();
        if r.token.session_epoch != session.epoch() || r.report.session_epoch != session.epoch() {
            return Err(Rejection::Denied);
        }
        drop(session);
        let node = self
            .config
            .nodes
            .iter()
            .find(|n| n.key == r.node_key)
            .ok_or(Rejection::Denied)?;
        if node.target().node() != r.target_node
            || node.target().incarnation() != r.target_incarnation
            || !node.projects.contains(&r.project)
        {
            return Err(Rejection::Denied);
        }
        let selection = {
            let accepted = self.accepted_sources.borrow();
            let accepted = accepted.as_ref().ok_or(Rejection::Denied)?;
            if accepted.token != r.report
                || accepted.node_key != r.node_key
                || accepted.project != r.project
            {
                return Err(Rejection::Denied);
            }
            accepted
                .entries
                .get(r.entry as usize)
                .and_then(Clone::clone)
                .ok_or(Rejection::Denied)?
        };
        let now = now_unix_ms().map_err(|_| Rejection::Unavailable)?;
        if r.expires_unix_ms <= now
            || r.expires_unix_ms
                > now.saturating_add(self.config.limits.request_timeout.as_millis() as u64)
        {
            return Err(Rejection::Invalid);
        }
        let remaining = c
            .deadline
            .checked_duration_since(Instant::now())
            .filter(|d| d.as_millis() > 0)
            .ok_or(Rejection::Unavailable)?;
        let port = self.ports.get(&r.node_key).ok_or(Rejection::Unavailable)?;
        let input = RemoteSourceInput {
            target: node.target().clone(),
            selection: selection.clone(),
            request_id: r.token.request_id.clone(),
            expires_unix_ms: r
                .expires_unix_ms
                .min(now.saturating_add(remaining.as_millis() as u64)),
        };
        let result = checked_source(port.as_ref(), input);
        let result = if Instant::now() >= c.deadline {
            Err(RemoteError::Deadline {
                may_have_executed: true,
            })
        } else {
            result
        };
        let outcome=match result {
            Ok(reply)=>SourceOutcome::Source{document:SourceDocument{text:reply.response.payload.text,sha256:reply.response.payload.sha256.iter().map(|b|format!("{b:02x}")).collect()}},
            Err(e)=>SourceOutcome::Error{category:match e {RemoteError::Forbidden|RemoteError::Unauthenticated=>FailureKind::Denied,RemoteError::Deadline{..}=>FailureKind::Timeout,RemoteError::Limit=>FailureKind::Limit,RemoteError::InvalidResponse=>FailureKind::InvalidResponse,_=>FailureKind::Unavailable},message:"Source is unavailable or changed since inspection. Refresh the project and try again.".into()},
        };
        Ok(Reply {
            protocol_version: PROTOCOL_VERSION,
            event: UiEvent::SourceResult {
                result: SourceResultEvent {
                    protocol_version: PROTOCOL_VERSION,
                    token: r.token,
                    report: r.report,
                    node_key: r.node_key,
                    project: r.project,
                    entry: r.entry,
                    outcome,
                },
            },
            csrf: None,
            cookie: None,
        })
    }
}
