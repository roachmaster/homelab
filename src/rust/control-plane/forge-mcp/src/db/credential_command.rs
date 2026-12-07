//! Transport-neutral credential capability and its shared Bridge bindings.

use std::path::PathBuf;

use forge_core::bridge::{Bridge, RegistryBuilder};
use forge_core::ingress::{AdmissionDenied, AdmissionPolicy, Header, Payload, RouteKey};
use serde_json::Value;

use crate::db::credential_store::{CredentialStore, PendingHandoff, StoreError};
use crate::db::util::token_hex;

forge_macros::render_template!(
    "contracts/mcp_credentials.yaml",
    "control-plane/forge-mcp/src/db/templates/dispatch_routes.tmpl",
    "contracts/mcp_dispatch_routes.schema.yaml",
);

pub enum Handoff {
    File(PathBuf),
    Directory(PathBuf),
    Stdout,
}

pub enum Delivery {
    File(PathBuf),
    Stdout(String),
}

impl Handoff {
    fn prepare(
        self,
        store: &CredentialStore,
        id: &str,
        token: &str,
    ) -> Result<(Option<PendingHandoff>, Delivery), StoreError> {
        let path = match self {
            Self::File(path) => path,
            Self::Directory(directory) => {
                directory.join(format!("credential-{id}-{}.token", token_hex(16)))
            }
            Self::Stdout => return Ok((None, Delivery::Stdout(token.to_owned()))),
        };
        let pending = store.handoff(&path, token)?;
        Ok((pending, Delivery::File(path)))
    }
}

pub enum Request {
    Create {
        name: String,
        ttl_days: i64,
        scopes: Vec<String>,
        handoff: Handoff,
    },
    List,
    Rotate {
        id: String,
        ttl_days: i64,
        overlap_hours: i64,
        handoff: Handoff,
    },
    FinishRotation {
        id: String,
        rotation_id: String,
    },
    Revoke {
        id: String,
    },
}

impl Payload for Request {
    type Kind = Kind;

    fn kind(&self) -> Kind {
        match self {
            Self::Create { .. } => Kind::Create,
            Self::List => Kind::List,
            Self::Rotate { .. } => Kind::Rotate,
            Self::FinishRotation { .. } => Kind::FinishRotation,
            Self::Revoke { .. } => Kind::Revoke,
        }
    }
}

pub enum Response {
    Issued { metadata: Value, delivery: Delivery },
    Listed(Vec<Value>),
    Finished { retired_previous: bool },
    Revoked { metadata: Value, changed: bool },
}

pub struct Context {
    store: CredentialStore,
    authorized: bool,
}

impl Context {
    pub fn local_cli(store: CredentialStore) -> Self {
        let authorized = nix::unistd::geteuid().is_root()
            || std::env::var("HOMELAB_MCP_TOKENS_ALLOW_NONROOT").as_deref() == Ok("1");
        Self { store, authorized }
    }

    pub(crate) fn socket(store: CredentialStore) -> Self {
        Self {
            store,
            authorized: false,
        }
    }

    pub(crate) fn set_peer_uid(&mut self, uid: Option<u32>) {
        self.authorized = uid == Some(0);
    }
}

pub struct CredentialAdmission;

impl AdmissionPolicy<Context> for CredentialAdmission {
    fn admit(&self, _: &Header, context: &Context) -> Result<(), AdmissionDenied> {
        if context.authorized {
            Ok(())
        } else {
            Err(AdmissionDenied)
        }
    }
}

pub type CredentialBridge =
    Bridge<'static, Request, Context, Response, StoreError, CredentialAdmission>;

pub fn bridge() -> CredentialBridge {
    let mut routes = RegistryBuilder::new();
    routes
        .register(
            Kind::Create.route(),
            Kind::Create,
            |request, ctx: &Context| {
                let Request::Create {
                    name,
                    ttl_days,
                    scopes,
                    handoff,
                } = request
                else {
                    unreachable!()
                };
                let (metadata, delivery) =
                    ctx.store.create(name, ttl_days, scopes, |id, token| {
                        handoff.prepare(&ctx.store, id, token)
                    })?;
                Ok(Response::Issued { metadata, delivery })
            },
        )
        .expect("one create route");
    routes
        .register(Kind::List.route(), Kind::List, |_, ctx| {
            ctx.store.list().map(Response::Listed)
        })
        .expect("one list route");
    routes
        .register(Kind::Rotate.route(), Kind::Rotate, |request, ctx| {
            let Request::Rotate {
                id,
                ttl_days,
                overlap_hours,
                handoff,
            } = request
            else {
                unreachable!()
            };
            let (metadata, delivery) = ctx.store.rotate(&id, ttl_days, overlap_hours, |token| {
                handoff.prepare(&ctx.store, &id, token)
            })?;
            Ok(Response::Issued { metadata, delivery })
        })
        .expect("one rotate route");
    routes
        .register(
            Kind::FinishRotation.route(),
            Kind::FinishRotation,
            |request, ctx| {
                let Request::FinishRotation { id, rotation_id } = request else {
                    unreachable!()
                };
                let retired_previous = ctx.store.finish(&id, &rotation_id)?;
                Ok(Response::Finished { retired_previous })
            },
        )
        .expect("one finish-rotation route");
    routes
        .register(Kind::Revoke.route(), Kind::Revoke, |request, ctx| {
            let Request::Revoke { id } = request else {
                unreachable!()
            };
            let (metadata, changed) = ctx.store.revoke(&id)?;
            Ok(Response::Revoked { metadata, changed })
        })
        .expect("one revoke route");
    Bridge::new(routes.freeze(), CredentialAdmission)
}
