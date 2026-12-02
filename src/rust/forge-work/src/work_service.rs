use crate::work_error::WorkError;
use crate::work_payload::WorkPayload;
use crate::work_response::{WorkContext, WorkResponse};
use forge_core::bridge::{Bridge, RegistryBuilder};
use forge_core::ingress::{AdmissionDenied, AdmissionPolicy, Header};

/// The service's admission policy: a single readiness check. The seam
/// sees the header and the host-built context, never the payload, so
/// payload invariants live in the handlers and ports - this policy
/// checks only that the host currently has admission open.
pub struct WorkAdmissionPolicy;

impl AdmissionPolicy<WorkContext<'_>> for WorkAdmissionPolicy {
    /// Admits when the context's admission_open flag is set; denies
    /// otherwise.
    fn admit(&self, _header: &Header, context: &WorkContext<'_>) -> Result<(), AdmissionDenied> {
        if context.admission_open {
            Ok(())
        } else {
            Err(AdmissionDenied)
        }
    }
}

/// The assembled work bridge.
pub type WorkBridge<'a> =
    Bridge<'a, WorkPayload, WorkContext<'a>, WorkResponse, WorkError, WorkAdmissionPolicy>;

/// Builds the work bridge: registers the fifteen routes (five reads,
/// four admission, six decision) and freezes the registry behind the
/// admission policy.
pub fn work_bridge() -> Result<WorkBridge<'static>, WorkError> {
    let mut builder = RegistryBuilder::new();
    crate::routes_read::register_reads(&mut builder)?;
    crate::routes_admission::register_admission(&mut builder)?;
    crate::routes_decision::register_decision(&mut builder)?;
    Ok(Bridge::new(builder.freeze(), WorkAdmissionPolicy))
}

#[cfg(test)]
#[path = "work_service_test.rs"]
mod tests;
