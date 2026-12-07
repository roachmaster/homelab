pub const MAX_BUILD_NUMBER: i64 = (1 << 31) - 1;
pub const MAX_QUEUE_ID: i64 = i64::MAX;
pub const MAX_SEQUENCE: i64 = (1 << 53) - 1;
pub const MAX_BRANCH_BYTES: usize = 256;
pub const MAX_STAGE_NAME_BYTES: usize = 128;
pub const MAX_DURATION_MS: i64 = 86_400_000;
pub const MAX_BUILD_URL_BYTES: usize = 512;
pub const MAX_SUMMARY_BYTES: usize = 1024;
pub const MAX_ERROR_BYTES: usize = 1024;

forge_macros::render_template!(
    "runtime/forge-ci-common/resources/event_types.yaml",
    "runtime/forge-ci-common/templates/string_enums.tmpl",
    "runtime/forge-ci-common/resources/string_enums.schema.yaml",
);

/// Python jenkins_events.coerce_event_kind: an event-kind value string
/// maps to the enum; anything else is invalid.
pub fn coerce_event_kind(value: &str) -> Result<JenkinsEventKind, String> {
    JenkinsEventKind::parse(value)
}
