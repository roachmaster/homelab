//! Synchronous single-owner IDE web host runtime and dispatch entry points.

use super::dispatch::{admit, AppBridge, Command, Context, Kind, Rejection, Reply};
use super::edit_write::Writes;
use super::inspection::InspectionPort;
use super::state::State;
use crate::assets::Assets;
use crate::relays::chat::ChatRelay;
use crate::relays::studio::StudioRelay;
use crate::relays::usage::UsageRelay;
use crate::relays::work::WorkRelay;
use crate::session::workspace::{WorkspaceReply, WorkspaceRequest};
use crate::{http, session::Session, HostConfig, HostError, SessionAuth};
use forge_core::bridge::{Bridge, RegistryBuilder};
use forge_core::ingress::{AdmissionDenied, Envelope, Header, RouteKey};
use forge_core::provider::{InstanceProvider, Singleton};
use forge_ide_ui::protocol::UsageFailure;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::net::{SocketAddr, TcpListener};
use std::rc::Rc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

/// Synchronous, single-owner host. Construct/use/drop outside any async runtime.
/// Session credentials are memory-only and invalidated by shutdown/restart.
pub struct Host {
    pub(crate) listener: TcpListener,
    assets: Singleton<Assets>,
    pub(crate) config: HostConfig,
    pub(crate) authority: String,
    pub(crate) origin: String,
    state: Rc<State>,
    studio: Option<Singleton<StudioRelay>>,
    work: Option<Singleton<WorkRelay>>,
    usage: Option<Singleton<UsageRelay>>,
    bridge: AppBridge,
}

impl Host {
    pub(super) fn assemble(
        config: HostConfig,
        ports: BTreeMap<String, Box<dyn InspectionPort>>,
        assets: Singleton<Assets>,
        chat: Option<Singleton<ChatRelay>>,
        studio: Option<Singleton<StudioRelay>>,
        work: Option<Singleton<WorkRelay>>,
        usage: Option<Singleton<UsageRelay>>,
    ) -> Result<Self, HostError> {
        let session = Session::new(&config)?;
        let state = Rc::new(State {
            chat,
            session: RefCell::new(session),
            accepted_sources: RefCell::new(None),
            writes: RefCell::new(Writes::default()),
            config: config.clone(),
            ports,
        });
        let mut registry = RegistryBuilder::new();
        for (name, kind) in [
            ("ui.session.open", Kind::Pair),
            ("ui.session.resume", Kind::Resume),
            ("ide.inspect", Kind::Inspect),
            ("ide.source", Kind::Source),
            ("ide.edit_write", Kind::EditWrite),
        ] {
            let s = Rc::clone(&state);
            registry
                .register(
                    RouteKey::new(name, 1).map_err(|_| HostError::Assembly)?,
                    kind,
                    move |p, c| match name {
                        "ui.session.open" => s.pair(p, c),
                        "ui.session.resume" => s.resume(p, c),
                        "ide.source" => s.source(p, c),
                        "ide.edit_write" => s.edit_write(p, c),
                        _ => s.inspect(p, c),
                    },
                )
                .map_err(|_| HostError::Assembly)?;
        }
        let bridge = Bridge::new(
            registry.freeze(),
            admit as fn(&Header, &Context) -> Result<(), AdmissionDenied>,
        );
        let listener = TcpListener::bind(config.bind)?;
        listener.set_nonblocking(true)?;
        let (authority, origin) = match &config.public_origin {
            Some(origin) => (
                crate::boot::config::https_authority(origin)?.to_owned(),
                origin.clone(),
            ),
            None => {
                let authority = listener.local_addr()?.to_string();
                let origin = format!("http://{authority}");
                (authority, origin)
            }
        };
        Ok(Self {
            listener,
            assets,
            config,
            authority,
            origin,
            state,
            studio,
            work,
            usage,
            bridge,
        })
    }

    pub fn local_addr(&self) -> Result<SocketAddr, HostError> {
        Ok(self.listener.local_addr()?)
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// Sensitive one-use pairing secret, intentionally delivered once by the CLI
    /// to its operator. Never put it in URLs, assets, diagnostics or reports.
    pub fn pairing_code(&self) -> Option<String> {
        self.state
            .session
            .borrow()
            .pairing_code()
            .map(str::to_owned)
    }

    /// Serve all connections until shutdown. Static readers share immutable assets
    /// while the application owner serializes authenticated session transitions.
    pub fn serve(&self, stop: &AtomicBool) -> Result<(), HostError> {
        http::serve(self, stop)
    }

    pub fn serve_next(&self, stop: &AtomicBool) -> Result<http::ServeOutcome, HostError> {
        http::serve_next(self, stop)
    }

    pub(crate) fn workspace_authorized(&self, cookie: Option<&str>, csrf: Option<&str>) -> bool {
        let session = self.state.session.borrow();
        session.authenticated(cookie) && session.csrf_matches(csrf)
    }

    pub(crate) fn workspace(
        &self,
        request: WorkspaceRequest,
        deadline: Instant,
    ) -> Result<WorkspaceReply, Rejection> {
        if let Some(relay) = self
            .state
            .chat_relay()
            .filter(|relay| relay.workspace_persistence)
        {
            return relay.workspace(request, deadline);
        }
        self.state
            .session
            .borrow_mut()
            .workspaces_mut()
            .handle(request)
    }

    pub(crate) fn context(
        &self,
        cookie: Option<&str>,
        csrf: Option<&str>,
        request_id: String,
        target: Option<(String, String)>,
        expiry: Option<u64>,
        deadline: Instant,
    ) -> Context {
        let s = self.state.session.borrow();
        Context {
            authenticated: s.authenticated(cookie),
            trusted_proxy: self.config.session_auth == SessionAuth::TrustedProxy,
            csrf_valid: s.csrf_matches(csrf),
            request_id,
            target,
            expiry,
            deadline,
        }
    }

    pub(crate) fn dispatch(
        &self,
        header: Header,
        payload: Command,
        context: &Context,
    ) -> Result<Reply, Rejection> {
        self.bridge
            .dispatch(Envelope::new(header, payload), context)
            .map(|r| r.payload)
            .map_err(|e| match e {
                forge_core::bridge::DispatchError::Admission(_) => Rejection::Denied,
                forge_core::bridge::DispatchError::Handler(e) => e,
                _ => Rejection::Invalid,
            })
    }

    pub(crate) fn studio_dispatch(
        &self,
        header: &Header,
        body: &[u8],
        context: &Context,
    ) -> Result<(u16, hyper::body::Bytes), Rejection> {
        if !context.authenticated || !context.csrf_valid {
            return Err(Rejection::Denied);
        }
        self.studio
            .as_ref()
            .map(shared::<StudioRelay>)
            .ok_or(Rejection::Unavailable)?
            .dispatch(header, body, &self.config.nodes, context.deadline)
    }

    pub(crate) fn work_dispatch(
        &self,
        header: &Header,
        body: &[u8],
        context: &Context,
    ) -> Result<(u16, hyper::body::Bytes), Rejection> {
        admit(header, context).map_err(|_| Rejection::Denied)?;
        if !crate::relays::work::is_destination(header.route().destination()) {
            return crate::relays::work::failed(header, crate::relays::work::Failure::NotFound);
        }
        let Some(relay) = self.work.as_ref() else {
            return crate::relays::work::failed(header, crate::relays::work::Failure::Unavailable);
        };
        shared(relay).dispatch(header, body, context.deadline)
    }

    pub(crate) fn usage_dispatch(
        &self,
        header: &Header,
        body: &[u8],
        context: &Context,
    ) -> Result<(u16, hyper::body::Bytes), Rejection> {
        admit(header, context).map_err(|_| Rejection::Denied)?;
        if !crate::relays::usage::is_destination(header.route().destination()) {
            return crate::relays::usage::failed(header, UsageFailure::NotFound);
        }
        let Some(relay) = self.usage.as_ref() else {
            return crate::relays::usage::failed(header, UsageFailure::Unavailable);
        };
        shared(relay).dispatch(header, body, context.deadline)
    }

    pub(crate) fn assets(&self) -> &Assets {
        shared(&self.assets)
    }
}

pub(super) fn shared<T>(provider: &Singleton<T>) -> &T {
    provider.acquire().unwrap_or_else(|never| match never {})
}
