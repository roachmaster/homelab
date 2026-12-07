//! Host-injected admission policy contract.

use super::error::AdmissionDenied;
use super::header::Header;

/// Mandatory host-injected admission policy. `C` must come from the host's trust
/// boundary; passing arbitrary caller claims here does not authenticate them.
/// This synchronous seam supplies no production authentication or clock policy.
pub trait AdmissionPolicy<C> {
    fn admit(&self, header: &Header, context: &C) -> Result<(), AdmissionDenied>;
}

impl<C, F> AdmissionPolicy<C> for F
where
    F: Fn(&Header, &C) -> Result<(), AdmissionDenied>,
{
    fn admit(&self, header: &Header, context: &C) -> Result<(), AdmissionDenied> {
        self(header, context)
    }
}
