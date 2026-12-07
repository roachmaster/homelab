use crate::work_error::WorkError;

pub const MAX_REQUEST_BYTES: usize = 32 * 1024;
pub const MAX_PROMPT_BYTES: usize = 8192;
pub const MAX_ACCEPTANCE_BYTES: usize = 2048;
pub const MAX_NOTE_BYTES: usize = 2048;
pub(super) const RESULT_MIN_LIMIT_BYTES: i64 = 4;
pub(super) const RESULT_MAX_LIMIT_BYTES: i64 = 16384;
pub(super) const RESULT_DEFAULT_LIMIT_BYTES: i64 = RESULT_MAX_LIMIT_BYTES;

forge_macros::render_template!(
    "contracts/work_api.yaml",
    "runtime/forge-work/templates/work_api_routing.tmpl",
    "contracts/work_api.schema.yaml",
);

pub type Headers = [(String, String)];

fn header_values<'a>(headers: &'a Headers, name: &str) -> Vec<&'a str> {
    headers
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
        .collect()
}

pub(super) fn invalid_request() -> WorkError {
    WorkError::rejected(400, "invalid_request")
}

pub(super) fn unavailable() -> WorkError {
    WorkError::rejected(503, "unavailable")
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExtensionVersions {
    pub delivery: Option<i64>,
    pub retry_events: Option<i64>,
    pub event_attribution: Option<i64>,
    pub defect_metadata: Option<i64>,
}

fn extension_version(headers: &Headers, name: &str) -> Result<Option<i64>, WorkError> {
    let values = header_values(headers, name);
    if values.is_empty() {
        return Ok(None);
    }
    if values == ["1"] {
        return Ok(Some(1));
    }
    Err(invalid_request())
}

pub fn delivery_version(headers: &Headers) -> Result<Option<i64>, WorkError> {
    extension_version(headers, "Forge-Delivery-Version")
}

pub fn retry_events_version(headers: &Headers) -> Result<Option<i64>, WorkError> {
    extension_version(headers, "Forge-Retry-Events-Version")
}

pub fn event_attribution_version(headers: &Headers) -> Result<Option<i64>, WorkError> {
    extension_version(headers, "Forge-Event-Attribution-Version")
}

/// True when any Forge-Destination header carries the ide.work.
/// prefix (work_api.handles).
pub fn handles(headers: &Headers) -> bool {
    header_values(headers, "Forge-Destination")
        .iter()
        .any(|value| value.starts_with("ide.work."))
}

/// work_api.destination: validates the extension versions
/// first (a malformed one rejects before any effect), then the
/// shared dispatch-destination rules over the remaining headers.
pub fn destination(headers: &Headers) -> Result<(WorkDestination, ExtensionVersions), WorkError> {
    let versions = ExtensionVersions {
        delivery: delivery_version(headers)?,
        retry_events: retry_events_version(headers)?,
        event_attribution: event_attribution_version(headers)?,
        defect_metadata: extension_version(headers, "Forge-Defect-Metadata-Version")?,
    };
    let route_headers: Vec<(String, String)> = headers
        .iter()
        .filter(|(key, _)| !EXTENSION_HEADERS.contains(&key.to_ascii_lowercase().as_str()))
        .cloned()
        .collect();
    for (key, _) in &route_headers {
        let lower = key.to_ascii_lowercase();
        if lower.starts_with("forge-") && !ROUTE_HEADERS.contains(&lower.as_str()) {
            return Err(invalid_request());
        }
    }
    if header_values(&route_headers, "Forge-Envelope-Version") != ["1"]
        || header_values(&route_headers, "Forge-Contract-Version") != ["1"]
    {
        return Err(invalid_request());
    }
    let destinations = header_values(&route_headers, "Forge-Destination");
    if destinations.len() != 1 {
        return Err(invalid_request());
    }
    WorkDestination::parse(destinations[0])
        .map(|route| (route, versions))
        .ok_or_else(|| WorkError::rejected(404, "not_found"))
}

// ---------------------------------------------------------------------
// Envelopes and failure mapping
// ---------------------------------------------------------------------
