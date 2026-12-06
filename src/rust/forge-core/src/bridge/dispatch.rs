//! Single synchronous header-routed dispatch boundary.

use super::error::DispatchError;
use super::registry::Registry;
use crate::ingress::{AdmissionPolicy, Envelope, Payload, Response, ResponseHeader};

/// One synchronous entry path. Erased handler closures lack `Send`/`Sync`, so
/// this bridge cannot be shared across threads unchanged. This slice makes no
/// concurrent-host or bounded-execution claim. Business errors
/// may follow effects and are preserved, not treated as rollback.
pub struct Bridge<'a, P: Payload, C, R, E, A> {
    registry: Registry<'a, P, C, R, E>,
    admission: A,
}

impl<'a, P: Payload, C, R, E, A: AdmissionPolicy<C>> Bridge<'a, P, C, R, E, A> {
    pub fn new(registry: Registry<'a, P, C, R, E>, admission: A) -> Self {
        Self {
            registry,
            admission,
        }
    }

    /// Handlers receive P and C, not the header. Header-dependent business
    /// metadata needs an explicit future contract, not hidden context mutation.
    pub fn dispatch(
        &self,
        request: Envelope<P>,
        context: &C,
    ) -> Result<Response<R>, DispatchError<E>> {
        // Only header metadata selects the entry. Payload kind is checked later.
        let route = request.header.route();
        let binding = self
            .registry
            .get(route)
            .ok_or_else(|| DispatchError::UnknownRoute(route.clone()))?;
        self.admission
            .admit(&request.header, context)
            .map_err(DispatchError::Admission)?;
        if request.payload.kind() != binding.expected {
            return Err(DispatchError::PayloadMismatch(route.clone()));
        }
        let header = ResponseHeader::from(&request.header);
        let payload =
            (binding.handler)(request.payload, context).map_err(DispatchError::Handler)?;
        Ok(Response { header, payload })
    }
}
