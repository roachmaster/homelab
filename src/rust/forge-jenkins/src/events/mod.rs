//! Pure domain value types, validation, and canonical
//! digests for Jenkins events (jenkins_events.py, ported
//! forward from S5: the S4 lifecycle tracker consumes these
//! types, and S5's store/emitter will build on them).

mod records;
mod types;
mod validate;

pub use records::{
    ConsumptionReceipt, JenkinsDeliveryRecord, JenkinsEventEmit, JenkinsEventEmitParams,
    JenkinsEventRecord,
};
pub use types::{
    coerce_event_kind, JenkinsBuildResult, JenkinsEventKind, JenkinsStageStatus, MAX_BRANCH_BYTES,
    MAX_BUILD_NUMBER, MAX_BUILD_URL_BYTES, MAX_DURATION_MS, MAX_ERROR_BYTES, MAX_QUEUE_ID,
    MAX_SEQUENCE, MAX_STAGE_NAME_BYTES, MAX_SUMMARY_BYTES, VALID_DELIVERY_STATUSES,
};
pub(crate) use validate::format_iso_epoch;
pub use validate::{
    canonical_json_bytes, parse_utc_timestamp, sanitize_error_message,
    sanitize_error_message_fallback, sha256_canonical, utc_now_iso, validate_actor,
    validate_bounded_text, validate_bounded_text_mode, validate_build_url, validate_commit_sha,
    validate_correlation_id, validate_delivery_id, validate_identifier, validate_int_range,
    validate_job_name, validate_origin, validate_owner, validate_sha256,
};

#[cfg(test)]
mod tests;
