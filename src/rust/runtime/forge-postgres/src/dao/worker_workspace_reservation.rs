//! Reservation capability required by the production worker claim transaction.

use super::Claim;
use crate::AdapterError;

pub(crate) trait WorkspaceReservation {
    fn reserve_workspace(&mut self, owner: &str, claim: &Claim) -> Result<(), AdapterError>;
}
