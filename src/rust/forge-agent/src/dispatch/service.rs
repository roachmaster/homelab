use crate::config::Grants;
use forge_core::bridge::{Bridge, DispatchError, RegistryBuilder};
use forge_core::ingress::{AdmissionDenied, AdmissionPolicy, Header, Response, RouteKey};
use forge_core::io_client::IoClient;
use forge_ide::managed_edit::{
    ManagedCommand, ManagedResponse, ManagedWriteRequest, IDE_MANAGED_WRITE,
};
use forge_ide::remote_source::{SourceReply, SourceSelection, IDE_SOURCE};
use forge_ide::source::SourceDocument;
use forge_ide::{
    assembly::ProjectAlias,
    model::ProjectReport,
    remote::{InspectReply, IDE_INSPECT},
};
use forge_remote::{
    now_unix_ms, NodeInfo, NodeInfoSource, NodeReply, ReadNodeInfo, RemoteError, Target, NODE_INFO,
};
use forge_remote_https::gateway::VerifiedContext;
use forge_remote_https::managed_write::ManagedReply;
use std::{cell::Cell, rc::Rc, time::Instant};

pub(crate) use super::command::{AgentCommand, AgentReply, AgentRequest, Kind};

enum AgentResult {
    Node(NodeInfo),
    Report(Box<ProjectReport>),
    Source(SourceDocument),
    Write(ManagedResponse),
}
struct Context {
    subject: String,
    header: Header,
    expires: u64,
    deadline: Instant,
    invoked: Cell<bool>,
}
impl Context {
    fn live(&self) -> Result<(), RemoteError> {
        if Instant::now() >= self.deadline || now_unix_ms()? >= self.expires {
            Err(RemoteError::Deadline {
                may_have_executed: self.invoked.get(),
            })
        } else {
            Ok(())
        }
    }
}
struct Admission(Rc<Grants>);
impl AdmissionPolicy<Context> for Admission {
    fn admit(&self, header: &Header, c: &Context) -> Result<(), AdmissionDenied> {
        c.live().map_err(|_| AdmissionDenied)?;
        if header != &c.header {
            return Err(AdmissionDenied);
        }
        let g = self.0.get(&c.subject).ok_or(AdmissionDenied)?;
        let permitted = match header.route().destination() {
            NODE_INFO => g.node_info,
            IDE_INSPECT | IDE_SOURCE => !g.projects.is_empty(),
            IDE_MANAGED_WRITE => !g.write_projects.is_empty(),
            _ => false,
        };
        if !permitted {
            return Err(AdmissionDenied);
        }
        c.live().map_err(|_| AdmissionDenied)
    }
}
pub(crate) struct Service {
    target: Target,
    bridge: Bridge<'static, AgentCommand, Context, AgentResult, RemoteError, Admission>,
}
#[cfg(test)]
pub(super) struct NoSources;
#[cfg(test)]
impl IoClient for NoSources {
    type Request = SourceSelection;
    type Response = SourceDocument;
    type Error = RemoteError;
    fn execute(&self, _: SourceSelection) -> Result<SourceDocument, RemoteError> {
        Err(RemoteError::Unavailable)
    }
}
impl Service {
    #[cfg(test)]
    pub fn new<N, P>(
        target: Target,
        node: N,
        projects: P,
        grants: Grants,
    ) -> Result<Self, RemoteError>
    where
        N: NodeInfoSource + 'static,
        P: IoClient<Request = ProjectAlias, Response = ProjectReport, Error = RemoteError>
            + 'static,
    {
        Self::new_with_source(target, node, projects, NoSources, grants)
    }

    #[cfg(test)]
    pub fn new_with_source<N, P, S>(
        target: Target,
        node: N,
        projects: P,
        sources: S,
        grants: Grants,
    ) -> Result<Self, RemoteError>
    where
        N: NodeInfoSource + 'static,
        P: IoClient<Request = ProjectAlias, Response = ProjectReport, Error = RemoteError>
            + 'static,
        S: IoClient<Request = SourceSelection, Response = SourceDocument, Error = RemoteError>
            + 'static,
    {
        Self::new_with_write(
            target,
            node,
            projects,
            sources,
            |_| Err(RemoteError::Forbidden),
            grants,
        )
    }

    pub fn new_with_write<N, P, S, W>(
        target: Target,
        node: N,
        projects: P,
        sources: S,
        write: W,
        grants: Grants,
    ) -> Result<Self, RemoteError>
    where
        N: NodeInfoSource + 'static,
        P: IoClient<Request = ProjectAlias, Response = ProjectReport, Error = RemoteError>
            + 'static,
        S: IoClient<Request = SourceSelection, Response = SourceDocument, Error = RemoteError>
            + 'static,
        W: Fn(ManagedWriteRequest) -> Result<ManagedResponse, RemoteError> + 'static,
    {
        let grants = Rc::new(grants);
        let mut routes = RegistryBuilder::new();
        routes
            .register(
                RouteKey::new(NODE_INFO, 1).expect("static route"),
                Kind::Node,
                move |_: AgentCommand, c: &Context| {
                    c.live()?;
                    c.invoked.set(true);
                    let value = node.execute(ReadNodeInfo)?;
                    value.validate()?;
                    c.live()?;
                    Ok(AgentResult::Node(value))
                },
            )
            .map_err(|_| RemoteError::InvalidRequest)?;
        let project_grants = Rc::clone(&grants);
        routes
            .register(
                RouteKey::new(IDE_INSPECT, 1).expect("static route"),
                Kind::Inspect,
                move |command: AgentCommand, c: &Context| {
                    let AgentCommand::Inspect(alias) = command else {
                        return Err(RemoteError::InvalidRequest);
                    };
                    if !project_grants
                        .get(&c.subject)
                        .is_some_and(|g| g.projects.contains(&alias))
                    {
                        return Err(RemoteError::Forbidden);
                    }
                    c.live()?;
                    c.invoked.set(true);
                    let report = projects.execute(alias)?;
                    c.live()?;
                    Ok(AgentResult::Report(Box::new(report)))
                },
            )
            .map_err(|_| RemoteError::InvalidRequest)?;
        let source_grants = Rc::clone(&grants);
        routes
            .register(
                RouteKey::new(IDE_SOURCE, 1).expect("static route"),
                Kind::Source,
                move |command: AgentCommand, c: &Context| {
                    let AgentCommand::Source(selection) = command else {
                        return Err(RemoteError::InvalidRequest);
                    };
                    if !source_grants
                        .get(&c.subject)
                        .is_some_and(|g| g.projects.contains(&selection.project))
                    {
                        return Err(RemoteError::Forbidden);
                    }
                    forge_ide::remote_source::validate_selection(&selection)?;
                    c.live()?;
                    c.invoked.set(true);
                    let document = sources.execute(selection)?;
                    c.live()?;
                    Ok(AgentResult::Source(document))
                },
            )
            .map_err(|_| RemoteError::InvalidRequest)?;
        let write_grants = Rc::clone(&grants);
        routes
            .register(
                RouteKey::new(IDE_MANAGED_WRITE, 1).expect("static route"),
                Kind::Write,
                move |command: AgentCommand, c: &Context| {
                    let AgentCommand::Write(mut command) = command else {
                        return Err(RemoteError::InvalidRequest);
                    };
                    let alias = ProjectAlias::new(command.project.clone())
                        .map_err(|_| RemoteError::InvalidRequest)?;
                    if !write_grants.get(&c.subject).is_some_and(|grant| {
                        grant.projects.contains(&alias) && grant.write_projects.contains(&alias)
                    }) {
                        return Err(RemoteError::Forbidden);
                    }
                    let owner = match &mut command.command {
                        ManagedCommand::Execute { request } => {
                            if request.expires_unix_ms > c.expires {
                                return Err(RemoteError::InvalidRequest);
                            }
                            Some(&mut request.owner)
                        }
                        ManagedCommand::Status { owner, .. } => Some(owner),
                        ManagedCommand::BaseRevision { .. } => None,
                    };
                    if let Some(owner) = owner {
                        if owner.is_empty()
                            || owner.len() > 96
                            || !owner.bytes().all(|byte| {
                                byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')
                            })
                        {
                            return Err(RemoteError::InvalidRequest);
                        }
                        *owner =
                            forge_ide::source::digest(format!("{}\0{owner}", c.subject).as_bytes())
                                .iter()
                                .map(|byte| format!("{byte:02x}"))
                                .collect();
                    }
                    c.live()?;
                    c.invoked.set(true);
                    let response = write(command)?;
                    c.live()?;
                    Ok(AgentResult::Write(response))
                },
            )
            .map_err(|_| RemoteError::InvalidRequest)?;
        Ok(Self {
            target,
            bridge: Bridge::new(routes.freeze(), Admission(grants)),
        })
    }
    pub fn dispatch(
        &self,
        call: AgentRequest,
        peer: &VerifiedContext,
    ) -> Result<AgentReply, RemoteError> {
        self.dispatch_inner(call, peer.subject(), peer.deadline())
    }
    pub(super) fn dispatch_inner(
        &self,
        call: AgentRequest,
        subject: &str,
        deadline: Instant,
    ) -> Result<AgentReply, RemoteError> {
        if call.target != self.target {
            return Err(RemoteError::WrongTarget);
        }
        let c = Context {
            subject: subject.to_owned(),
            header: call.request.header.clone(),
            expires: call.expires,
            deadline,
            invoked: Cell::new(false),
        };
        c.live()?;
        let result = self.bridge.dispatch(call.request, &c);
        c.live()?;
        let response = result.map_err(|e| match e {
            DispatchError::UnknownRoute(_) => RemoteError::UnknownRoute,
            DispatchError::Admission(_) => RemoteError::Forbidden,
            DispatchError::PayloadMismatch(_) => RemoteError::InvalidRequest,
            DispatchError::Handler(e) => e,
        })?;
        match response.payload {
            AgentResult::Node(value) => {
                if value.node != self.target.node() {
                    return Err(RemoteError::InvalidResponse);
                }
                Ok(AgentReply::Node(NodeReply {
                    responder: self.target.clone(),
                    response: Response {
                        header: response.header,
                        payload: value,
                    },
                }))
            }
            AgentResult::Source(value) => Ok(AgentReply::Source(SourceReply {
                responder: self.target.clone(),
                response: Response {
                    header: response.header,
                    payload: value,
                },
            })),
            AgentResult::Write(value) => Ok(AgentReply::Write(ManagedReply {
                responder: self.target.clone(),
                response: Response {
                    header: response.header,
                    payload: value,
                },
            })),
            AgentResult::Report(value) => Ok(AgentReply::Inspect(Box::new(InspectReply {
                responder: self.target.clone(),
                response: Response {
                    header: response.header,
                    payload: *value,
                },
            }))),
        }
    }
}
