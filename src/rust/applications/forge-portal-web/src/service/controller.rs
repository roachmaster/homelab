//! Typed Portal dispatch. The HTTP adapter supplies the verified caller context.

use super::dispatch::{
    admit, AppBridge, BridgeBuilder, Command, Context, Kind, Rejection, Reply,
    SESSION_OPEN_DESTINATION, SESSION_RESUME_DESTINATION,
};
use super::edit_write::Writes;
use super::inspection::InspectionPort;
use super::state::State;
use crate::{relays::chat::ChatRelay, session::Session, HostConfig, HostError};
use forge_core::{ingress::Header, provider::Singleton};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

pub(super) struct Controller {
    pub(super) state: Rc<State>,
    bridge: AppBridge,
}

impl Controller {
    pub(super) fn new(
        config: HostConfig,
        ports: BTreeMap<String, Box<dyn InspectionPort>>,
        chat: Option<Singleton<ChatRelay>>,
    ) -> Result<Self, HostError> {
        let session = Session::new(&config)?;
        let state = Rc::new(State {
            chat,
            session: RefCell::new(session),
            accepted_sources: RefCell::new(None),
            writes: RefCell::new(Writes::default()),
            config,
            ports,
        });
        let mut builder = BridgeBuilder::new();
        for (name, kind) in [
            (SESSION_OPEN_DESTINATION, Kind::Pair),
            (SESSION_RESUME_DESTINATION, Kind::Resume),
            ("ide.inspect", Kind::Inspect),
            ("ide.source", Kind::Source),
            ("ide.edit_write", Kind::EditWrite),
        ] {
            let state = Rc::clone(&state);
            builder.register_route(name, kind, move |payload, context| match name {
                SESSION_OPEN_DESTINATION => state.pair(payload, context),
                SESSION_RESUME_DESTINATION => state.resume(payload, context),
                "ide.source" => state.source(payload, context),
                "ide.edit_write" => state.edit_write(payload, context),
                _ => state.inspect(payload, context),
            })?;
        }
        Ok(Self {
            state,
            bridge: builder.build(admit),
        })
    }

    pub(super) fn dispatch(
        &self,
        header: Header,
        payload: Command,
        context: &Context,
    ) -> Result<Reply, Rejection> {
        self.bridge.dispatch(header, payload, context)
    }
}
