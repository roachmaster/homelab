//! Header-selected bindings for guardian ledger effects.

use super::{GuardianError, GuardianStorePort, StoreRequest, StoreResponse};
use forge_core::bridge::{Bridge, DuplicateRoute, RegistryBuilder};
use forge_core::ingress::{AdmissionDenied, AdmissionPolicy, Header, Payload, RouteKey};

pub const GUARDIAN_PRINCIPAL: &str = "forge_branch_guardian";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TurnDestination {
    Claim,
    Settle,
}

impl TurnDestination {
    pub fn route(self) -> RouteKey {
        let destination = match self {
            Self::Claim => "guardian.turn.claim",
            Self::Settle => "guardian.turn.settle",
        };
        RouteKey::new(destination, 1).expect("static guardian destination")
    }
}

impl Payload for StoreRequest {
    type Kind = TurnDestination;

    fn kind(&self) -> Self::Kind {
        match self {
            Self::Claim { .. } => TurnDestination::Claim,
            Self::Settle { .. } => TurnDestination::Settle,
        }
    }
}

/// The composition root supplies the authenticated principal and selected store.
pub struct TurnContext<'a> {
    pub(super) principal: &'a str,
    pub(super) store: &'a GuardianStorePort<'a>,
}

pub struct TurnAdmission;

impl AdmissionPolicy<TurnContext<'_>> for TurnAdmission {
    fn admit(&self, _: &Header, context: &TurnContext<'_>) -> Result<(), AdmissionDenied> {
        if context.principal == GUARDIAN_PRINCIPAL {
            Ok(())
        } else {
            Err(AdmissionDenied)
        }
    }
}

pub type TurnBridge<'a> =
    Bridge<'a, StoreRequest, TurnContext<'a>, StoreResponse, GuardianError, TurnAdmission>;

pub fn turn_bridge<'a>() -> Result<TurnBridge<'a>, DuplicateRoute> {
    let mut registry = RegistryBuilder::new();
    for destination in [TurnDestination::Claim, TurnDestination::Settle] {
        registry.register(
            destination.route(),
            destination,
            |request, context: &TurnContext<'_>| context.store.execute(request),
        )?;
    }
    Ok(Bridge::new(registry.freeze(), TurnAdmission))
}
