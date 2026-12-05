//! The work API wire adapter (work_api.py): the destination,
//! header, decode, dispatch and failure-mapping layer over the S3
//! bridge. The bridge itself (work_service.rs) is typed-payload
//! level; this module owns the wire strings (ide.work.*), the
//! strict body decoding, the WorkService preamble (project grants,
//! recipe resolution, workflow snapshots, the external/native
//! control first-dibs), and the response envelopes.
//!
//! Recorded v1 boundaries (forge-ops-design.yaml h7e):
//! - Submit first probes the exact recorded intent under the normal project
//!   lock before resolving the current catalog. Other decision recipe guards
//!   remain eager until their exact stored control receipts are checked.
//! - Decision receipts carry the common projection
//!   (project/task/base_revision/revision/status) from the
//!   ControlOutcome; Python's per-operation extras (repair's
//!   repair_task_id/review_id, plan_decide's mode is included)
//!   ride only where the outcome carries them.

mod decode_body;
mod responses;
mod routing;
mod serializers;
mod service;

pub use decode_body::{
    decode, WorkAccept, WorkCancel, WorkCommand, WorkPlanDecide, WorkPublicationRetry, WorkRepair,
    WorkResume, WorkReviewDecide, WorkSubmit,
};
pub use responses::{
    defect_metadata_response, delivery_response, event_attribution_response, failed,
    retry_events_response,
};
pub use routing::{
    delivery_version, destination, event_attribution_version, handles, retry_events_version,
    ExtensionVersions, Headers, WorkDestination, MAX_ACCEPTANCE_BYTES, MAX_NOTE_BYTES,
    MAX_PROMPT_BYTES, MAX_REQUEST_BYTES,
};
pub use service::{
    ExternalControlPort, NativeControlPort, NoPolicyIdentity, PolicyIdentityPort, WorkApiService,
    WorkCatalogPort,
};

use responses::envelope;
use routing::*;
use serializers::*;

#[cfg(test)]
mod dispatch_offline;
#[cfg(test)]
mod tests;
