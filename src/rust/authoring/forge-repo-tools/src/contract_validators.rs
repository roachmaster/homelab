//! Stage-1 structural validators for `RequirementContract` headers (§4.1) and
//! `comprehension_manifest` artifacts (§4.2).
//!
//! Rejects malformed, placeholder, duplicate-key, or incomplete contracts and
//! manifests with deterministic field-level error reports.

use crate::error::RepoToolError;
use crate::ports::{RepoFsRequest, RepoFsResponse};
use crate::yaml_io::{load_json_strict, load_yaml_strict};
use forge_core::io_client::IoClient;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;

/// Required high-signal fields for a `RequirementContract` header (§4.1).
pub const REQUIREMENT_CONTRACT_FIELDS: &[&str] = &[
    "id",
    "version",
    "statement",
    "touched_compartments",
    "production_entrypoints",
    "invariants",
    "failure_behavior",
    "scenario_obligations",
];

/// Required high-signal fields for a `comprehension_manifest` artifact (§4.2).
pub const COMPREHENSION_MANIFEST_FIELDS: &[&str] = &[
    "requirement_ids",
    "interpreted_behavior",
    "production_entrypoints_wired",
    "invariants_preserved",
    "out_of_scope_confirmed",
    "planned_evidence_by_stage",
];

const MAX_TEXT_BYTES: usize = 8192;
const MAX_ID_BYTES: usize = 128;

/// Document kind validated by this module.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ContractKind {
    RequirementContract,
    ComprehensionManifest,
}

/// Input format hint when validating a raw string document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentFormat {
    Auto,
    Json,
    Yaml,
    MarkdownFrontmatter,
}

/// One structured field-level validation error.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FieldValidationError {
    pub field: String,
    pub code: String,
    pub message: String,
}

/// Machine-readable validation report for a requirement contract or comprehension manifest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ContractValidationReport {
    pub kind: ContractKind,
    pub valid: bool,
    pub errors: Vec<FieldValidationError>,
}

impl ContractValidationReport {
    pub fn is_ok(&self) -> bool {
        self.valid && self.errors.is_empty()
    }
}

/// Parse raw JSON, strict YAML, or Markdown YAML frontmatter into a `serde_json::Value`.
pub fn parse_contract_document(raw: &str, format: DocumentFormat) -> Result<Value, RepoToolError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(RepoToolError::Parse("document is empty".into()));
    }
    match format {
        DocumentFormat::Json => load_json_strict(trimmed),
        DocumentFormat::Yaml => load_yaml_strict(raw),
        DocumentFormat::MarkdownFrontmatter => {
            let fm = extract_markdown_frontmatter(raw).ok_or_else(|| {
                RepoToolError::Parse(
                    "markdown document missing YAML frontmatter delimited by `---`".into(),
                )
            })?;
            load_yaml_strict(&fm)
        }
        DocumentFormat::Auto => {
            if let Some(fm) = extract_markdown_frontmatter(raw) {
                load_yaml_strict(&fm)
            } else if trimmed.starts_with('{') || trimmed.starts_with('[') {
                // `load_yaml_strict` also parses JSON while rejecting duplicate keys.
                load_yaml_strict(raw)
            } else {
                load_yaml_strict(raw)
            }
        }
    }
}

fn format_for_path(path: &Path) -> DocumentFormat {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("md" | "markdown") => DocumentFormat::MarkdownFrontmatter,
        Some("json") => DocumentFormat::Json,
        Some("yaml" | "yml") => DocumentFormat::Yaml,
        _ => DocumentFormat::Auto,
    }
}

fn extract_markdown_frontmatter(raw: &str) -> Option<String> {
    let mut lines = raw.lines();
    if lines.next()?.trim() != "---" {
        return None;
    }
    let mut body = Vec::new();
    for line in lines {
        if line.trim() == "---" {
            return Some(body.join("\n"));
        }
        body.push(line);
    }
    None
}

fn read_utf8<F>(fs: &F, path: &Path) -> Result<String, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    match fs.execute(RepoFsRequest::ReadBytes(path.to_path_buf()))? {
        RepoFsResponse::Bytes(bytes) => String::from_utf8(bytes)
            .map_err(|e| RepoToolError::Parse(format!("UTF-8 error in {}: {e}", path.display()))),
        _ => Err(RepoToolError::Io("unexpected ReadBytes response".into())),
    }
}

/// Validate a parsed `RequirementContract` header value.
pub fn validate_requirement_contract_value(value: &Value) -> ContractValidationReport {
    let mut errors = Vec::new();
    let Some(obj) = value.as_object() else {
        errors.push(FieldValidationError {
            field: "$".into(),
            code: "invalid_type".into(),
            message: "RequirementContract header must be a YAML/JSON object".into(),
        });
        return ContractValidationReport {
            kind: ContractKind::RequirementContract,
            valid: false,
            errors,
        };
    };

    // 1. `id`
    match obj.get("id") {
        None => push_missing(&mut errors, "id"),
        Some(v) => match v.as_str() {
            None => push_type(&mut errors, "id", "non-empty requirement ID string"),
            Some(s) => validate_id_string(&mut errors, "id", s),
        },
    }

    // 2. `version`
    match obj.get("version") {
        None => push_missing(&mut errors, "version"),
        Some(v) => validate_version(&mut errors, "version", v),
    }

    // 3. `statement`
    match obj.get("statement") {
        None => push_missing(&mut errors, "statement"),
        Some(v) => validate_non_empty_text(&mut errors, "statement", v),
    }

    // 4. `touched_compartments`
    validate_string_list(
        &mut errors,
        obj.get("touched_compartments"),
        "touched_compartments",
        false,
        false,
    );

    // 5. `production_entrypoints`
    validate_string_list(
        &mut errors,
        obj.get("production_entrypoints"),
        "production_entrypoints",
        true,
        false,
    );

    // 6. `invariants`
    validate_string_list(
        &mut errors,
        obj.get("invariants"),
        "invariants",
        false,
        false,
    );

    // 7. `failure_behavior`
    match obj.get("failure_behavior") {
        None => push_missing(&mut errors, "failure_behavior"),
        Some(v) => validate_rich_description(&mut errors, "failure_behavior", v),
    }

    // 8. `scenario_obligations`
    validate_scenario_obligations(&mut errors, obj.get("scenario_obligations"));

    ContractValidationReport {
        kind: ContractKind::RequirementContract,
        valid: errors.is_empty(),
        errors,
    }
}

/// Validate a `RequirementContract` header from raw text (JSON, YAML, or Markdown frontmatter).
pub fn validate_requirement_contract_str(
    raw: &str,
    format: DocumentFormat,
) -> Result<ContractValidationReport, RepoToolError> {
    let val = parse_contract_document(raw, format)?;
    Ok(validate_requirement_contract_value(&val))
}

/// Validate a `RequirementContract` header file through the injected filesystem `IoClient`.
pub fn validate_requirement_contract_file<F>(
    fs: &F,
    path: &Path,
) -> Result<ContractValidationReport, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let raw = read_utf8(fs, path)?;
    validate_requirement_contract_str(&raw, format_for_path(path))
}

/// Validate a parsed `comprehension_manifest` artifact value.
pub fn validate_comprehension_manifest_value(value: &Value) -> ContractValidationReport {
    let mut errors = Vec::new();
    let Some(obj) = value.as_object() else {
        errors.push(FieldValidationError {
            field: "$".into(),
            code: "invalid_type".into(),
            message: "comprehension_manifest must be a YAML/JSON object".into(),
        });
        return ContractValidationReport {
            kind: ContractKind::ComprehensionManifest,
            valid: false,
            errors,
        };
    };

    // 1. `requirement_ids`
    validate_string_list(
        &mut errors,
        obj.get("requirement_ids"),
        "requirement_ids",
        false,
        true,
    );

    // 2. `interpreted_behavior`
    match obj.get("interpreted_behavior") {
        None => push_missing(&mut errors, "interpreted_behavior"),
        Some(v) => validate_rich_description(&mut errors, "interpreted_behavior", v),
    }

    // 3. `production_entrypoints_wired`
    validate_string_list(
        &mut errors,
        obj.get("production_entrypoints_wired"),
        "production_entrypoints_wired",
        true,
        false,
    );

    // 4. `invariants_preserved`
    validate_string_list(
        &mut errors,
        obj.get("invariants_preserved"),
        "invariants_preserved",
        false,
        false,
    );

    // 5. `out_of_scope_confirmed`
    validate_string_list(
        &mut errors,
        obj.get("out_of_scope_confirmed"),
        "out_of_scope_confirmed",
        false,
        false,
    );

    // 6. `planned_evidence_by_stage`
    validate_planned_evidence_by_stage(&mut errors, obj.get("planned_evidence_by_stage"));

    ContractValidationReport {
        kind: ContractKind::ComprehensionManifest,
        valid: errors.is_empty(),
        errors,
    }
}

/// Validate a `comprehension_manifest` value and cross-check it against a `RequirementContract`.
pub fn validate_comprehension_against_contract(
    manifest: &Value,
    contract: &Value,
) -> ContractValidationReport {
    let mut report = validate_comprehension_manifest_value(manifest);
    let contract_report = validate_requirement_contract_value(contract);
    if !contract_report.is_ok() {
        for err in contract_report.errors {
            report.errors.push(FieldValidationError {
                field: format!("contract.{}", err.field),
                code: err.code,
                message: err.message,
            });
        }
        report.valid = false;
        return report;
    }

    if let (Some(m_obj), Some(c_obj)) = (manifest.as_object(), contract.as_object()) {
        if let Some(req_id) = c_obj.get("id").and_then(Value::as_str).map(str::trim) {
            let manifest_ids: BTreeSet<&str> = m_obj
                .get("requirement_ids")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .collect()
                })
                .unwrap_or_default();
            if !manifest_ids.contains(req_id) {
                report.errors.push(FieldValidationError {
                    field: "requirement_ids".into(),
                    code: "missing_contract_id".into(),
                    message: format!(
                        "comprehension_manifest requirement_ids does not reference contract id `{req_id}`"
                    ),
                });
            }
        }

        if let Some(expected_eps) = c_obj
            .get("production_entrypoints")
            .and_then(Value::as_array)
        {
            let wired: BTreeSet<&str> = m_obj
                .get("production_entrypoints_wired")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .collect()
                })
                .unwrap_or_default();
            for ep in expected_eps.iter().filter_map(Value::as_str).map(str::trim) {
                if !ep.is_empty() && !wired.contains(ep) {
                    report.errors.push(FieldValidationError {
                        field: "production_entrypoints_wired".into(),
                        code: "missing_contract_entrypoint".into(),
                        message: format!(
                            "comprehension_manifest does not wire contract production entrypoint `{ep}`"
                        ),
                    });
                }
            }
        }
    }

    report.valid = report.errors.is_empty();
    report
}

/// Validate a `comprehension_manifest` from raw JSON or YAML text.
pub fn validate_comprehension_manifest_str(
    raw: &str,
    format: DocumentFormat,
) -> Result<ContractValidationReport, RepoToolError> {
    let val = parse_contract_document(raw, format)?;
    Ok(validate_comprehension_manifest_value(&val))
}

/// Validate a `comprehension_manifest` file (optionally cross-checked against a contract file).
pub fn validate_comprehension_manifest_file<F>(
    fs: &F,
    manifest_path: &Path,
    contract_path: Option<&Path>,
) -> Result<ContractValidationReport, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let raw = read_utf8(fs, manifest_path)?;
    let manifest_val = parse_contract_document(&raw, format_for_path(manifest_path))?;
    match contract_path {
        Some(cp) => {
            let contract_raw = read_utf8(fs, cp)?;
            let contract_val = parse_contract_document(&contract_raw, format_for_path(cp))?;
            Ok(validate_comprehension_against_contract(
                &manifest_val,
                &contract_val,
            ))
        }
        None => Ok(validate_comprehension_manifest_value(&manifest_val)),
    }
}

fn push_missing(errors: &mut Vec<FieldValidationError>, field: &str) {
    errors.push(FieldValidationError {
        field: field.to_string(),
        code: "missing_field".into(),
        message: format!("required field `{field}` is missing"),
    });
}

fn push_type(errors: &mut Vec<FieldValidationError>, field: &str, expected: &str) {
    errors.push(FieldValidationError {
        field: field.to_string(),
        code: "invalid_type".into(),
        message: format!("field `{field}` must be {expected}"),
    });
}

fn is_placeholder(s: &str) -> bool {
    let lower = s.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "todo" | "tbd" | "fixme" | "xxx" | "placeholder" | "none" | "n/a" | "..." | "???"
    ) || lower.starts_with("todo:")
        || lower.starts_with("tbd:")
}

fn is_test_only_entrypoint(s: &str) -> bool {
    let norm = s.trim().replace('\\', "/");
    norm.starts_with("tests/")
        || norm.contains("/tests/")
        || norm.ends_with("_test.rs")
        || norm.ends_with("_tests.rs")
        || norm.ends_with("/tests.rs")
        || norm.contains("#[cfg(test)]")
}

fn validate_id_string(errors: &mut Vec<FieldValidationError>, field: &str, raw: &str) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        errors.push(FieldValidationError {
            field: field.to_string(),
            code: "empty_value".into(),
            message: format!("field `{field}` must be a non-empty requirement ID"),
        });
        return;
    }
    if trimmed != raw || trimmed.len() > MAX_ID_BYTES {
        errors.push(FieldValidationError {
            field: field.to_string(),
            code: "invalid_id".into(),
            message: format!(
                "field `{field}` value `{raw}` must be trimmed and <= {MAX_ID_BYTES} bytes"
            ),
        });
        return;
    }
    let bytes = trimmed.as_bytes();
    let valid_chars = bytes[0].is_ascii_alphabetic()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':' | b'/'));
    if !valid_chars || is_placeholder(trimmed) {
        errors.push(FieldValidationError {
            field: field.to_string(),
            code: "invalid_id".into(),
            message: format!(
                "field `{field}` value `{trimmed}` must start with an ASCII letter and contain only [A-Za-z0-9-_.:/]"
            ),
        });
    }
}

fn validate_version(errors: &mut Vec<FieldValidationError>, field: &str, val: &Value) {
    if let Some(n) = val.as_i64() {
        if n < 1 {
            errors.push(FieldValidationError {
                field: field.to_string(),
                code: "invalid_version".into(),
                message: format!("field `{field}` must be >= 1, got {n}"),
            });
        }
        return;
    }
    if let Some(n) = val.as_u64() {
        if n < 1 {
            errors.push(FieldValidationError {
                field: field.to_string(),
                code: "invalid_version".into(),
                message: format!("field `{field}` must be >= 1, got {n}"),
            });
        }
        return;
    }
    if let Some(s) = val.as_str() {
        let t = s.trim();
        let clean = t.strip_prefix('v').unwrap_or(t);
        let parts: Vec<&str> = clean.split('.').collect();
        let ok = !clean.is_empty()
            && (1..=3).contains(&parts.len())
            && parts
                .iter()
                .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
            && parts
                .iter()
                .any(|p| p.parse::<u64>().ok().is_some_and(|n| n >= 1));
        if !ok {
            errors.push(FieldValidationError {
                field: field.to_string(),
                code: "invalid_version".into(),
                message: format!(
                    "field `{field}` string `{s}` must be a positive integer or semver (e.g. `1` or `1.0.0`)"
                ),
            });
        }
        return;
    }
    push_type(errors, field, "a positive integer (>= 1) or version string");
}

fn validate_non_empty_text(errors: &mut Vec<FieldValidationError>, field: &str, val: &Value) {
    let Some(s) = val.as_str() else {
        push_type(errors, field, "a non-empty string");
        return;
    };
    let trimmed = s.trim();
    if trimmed.is_empty() {
        errors.push(FieldValidationError {
            field: field.to_string(),
            code: "empty_value".into(),
            message: format!("field `{field}` must not be empty or whitespace"),
        });
    } else if is_placeholder(trimmed) {
        errors.push(FieldValidationError {
            field: field.to_string(),
            code: "placeholder_value".into(),
            message: format!("field `{field}` contains placeholder text `{trimmed}`"),
        });
    } else if trimmed.len() > MAX_TEXT_BYTES {
        errors.push(FieldValidationError {
            field: field.to_string(),
            code: "oversized_value".into(),
            message: format!("field `{field}` exceeds {MAX_TEXT_BYTES} bytes"),
        });
    }
}

fn validate_rich_description(errors: &mut Vec<FieldValidationError>, field: &str, val: &Value) {
    match val {
        Value::String(_) => validate_non_empty_text(errors, field, val),
        Value::Array(arr) => {
            if arr.is_empty() {
                errors.push(FieldValidationError {
                    field: field.to_string(),
                    code: "empty_value".into(),
                    message: format!("field `{field}` must contain at least one entry"),
                });
                return;
            }
            for (idx, item) in arr.iter().enumerate() {
                let item_field = format!("{field}[{idx}]");
                validate_non_empty_text(errors, &item_field, item);
            }
        }
        Value::Object(map) => {
            if map.is_empty() {
                errors.push(FieldValidationError {
                    field: field.to_string(),
                    code: "empty_value".into(),
                    message: format!("field `{field}` object must not be empty"),
                });
                return;
            }
            for (k, v) in map {
                let key_field = format!("{field}.{k}");
                if k.trim().is_empty() {
                    errors.push(FieldValidationError {
                        field: key_field,
                        code: "empty_value".into(),
                        message: format!("field `{field}` contains an empty key"),
                    });
                } else {
                    validate_rich_description(errors, &key_field, v);
                }
            }
        }
        _ => push_type(
            errors,
            field,
            "a non-empty string, list of strings, or non-empty object",
        ),
    }
}

fn validate_string_list(
    errors: &mut Vec<FieldValidationError>,
    val: Option<&Value>,
    field: &str,
    forbid_test_only_paths: bool,
    enforce_id_syntax: bool,
) {
    let Some(v) = val else {
        push_missing(errors, field);
        return;
    };
    let Some(arr) = v.as_array() else {
        push_type(errors, field, "a non-empty list of strings");
        return;
    };
    if arr.is_empty() {
        errors.push(FieldValidationError {
            field: field.to_string(),
            code: "empty_value".into(),
            message: format!("field `{field}` must contain at least one item"),
        });
        return;
    }
    let mut seen = BTreeSet::new();
    for (idx, item) in arr.iter().enumerate() {
        let item_field = format!("{field}[{idx}]");
        let Some(s) = item.as_str() else {
            push_type(errors, &item_field, "a non-empty string");
            continue;
        };
        if enforce_id_syntax {
            validate_id_string(errors, &item_field, s);
        } else {
            validate_non_empty_text(errors, &item_field, item);
        }
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            if forbid_test_only_paths && is_test_only_entrypoint(trimmed) {
                errors.push(FieldValidationError {
                    field: item_field.clone(),
                    code: "test_only_entrypoint".into(),
                    message: format!(
                        "field `{item_field}` names test-only path `{trimmed}`; production entrypoints must be non-test paths or symbols"
                    ),
                });
            }
            if !seen.insert(trimmed.to_string()) {
                errors.push(FieldValidationError {
                    field: item_field,
                    code: "duplicate_entry".into(),
                    message: format!("field `{field}` contains duplicate entry `{trimmed}`"),
                });
            }
        }
    }
}

fn validate_scenario_obligations(errors: &mut Vec<FieldValidationError>, val: Option<&Value>) {
    let Some(v) = val else {
        push_missing(errors, "scenario_obligations");
        return;
    };
    let Some(arr) = v.as_array() else {
        push_type(
            errors,
            "scenario_obligations",
            "a non-empty list of scenario strings or obligation objects",
        );
        return;
    };
    if arr.is_empty() {
        errors.push(FieldValidationError {
            field: "scenario_obligations".into(),
            code: "empty_value".into(),
            message: "field `scenario_obligations` must contain at least one obligation".into(),
        });
        return;
    }
    for (idx, item) in arr.iter().enumerate() {
        let item_field = format!("scenario_obligations[{idx}]");
        match item {
            Value::String(_) => validate_non_empty_text(errors, &item_field, item),
            Value::Object(map) => {
                if map.is_empty() {
                    errors.push(FieldValidationError {
                        field: item_field,
                        code: "empty_value".into(),
                        message: "scenario obligation object must not be empty".into(),
                    });
                    continue;
                }
                let has_text = map
                    .get("scenario")
                    .or_else(|| map.get("description"))
                    .or_else(|| map.get("assertion"))
                    .or_else(|| map.get("id"));
                match has_text {
                    Some(v) => validate_non_empty_text(errors, &item_field, v),
                    None => errors.push(FieldValidationError {
                        field: item_field,
                        code: "missing_field".into(),
                        message: "scenario obligation object must include `scenario`, `description`, `assertion`, or `id`".into(),
                    }),
                }
            }
            _ => push_type(
                errors,
                &item_field,
                "a non-empty string or obligation object",
            ),
        }
    }
}

fn normalize_stage_key(key: &str) -> Option<u8> {
    match key.trim().to_ascii_lowercase().as_str() {
        "stage1" | "stage_1" | "stage1_feature" | "stage_1_feature" => Some(1),
        "stage2" | "stage_2" | "stage2_main" | "stage_2_main" => Some(2),
        "stage3" | "stage_3" | "stage3_rc" | "stage_3_rc" => Some(3),
        "stage4" | "stage_4" | "stage4_qa" | "stage_4_qa" => Some(4),
        _ => None,
    }
}

fn validate_planned_evidence_by_stage(errors: &mut Vec<FieldValidationError>, val: Option<&Value>) {
    let Some(v) = val else {
        push_missing(errors, "planned_evidence_by_stage");
        return;
    };
    let Some(map) = v.as_object() else {
        push_type(
            errors,
            "planned_evidence_by_stage",
            "a non-empty object mapping SDLC stages (stage1..stage4) to planned evidence",
        );
        return;
    };
    if map.is_empty() {
        errors.push(FieldValidationError {
            field: "planned_evidence_by_stage".into(),
            code: "empty_value".into(),
            message: "field `planned_evidence_by_stage` must declare at least stage1 evidence"
                .into(),
        });
        return;
    }

    let mut has_stage1 = false;
    for (stage_key, stage_val) in map {
        let field_name = format!("planned_evidence_by_stage.{stage_key}");
        match normalize_stage_key(stage_key) {
            Some(1) => {
                has_stage1 = true;
                validate_rich_description(errors, &field_name, stage_val);
            }
            Some(_) => {
                validate_rich_description(errors, &field_name, stage_val);
            }
            None => {
                errors.push(FieldValidationError {
                    field: field_name,
                    code: "unknown_stage".into(),
                    message: format!(
                        "unrecognized SDLC stage key `{stage_key}` (expected stage1/stage2/stage3/stage4 or stage_1..stage_4)"
                    ),
                });
            }
        }
    }

    if !has_stage1 {
        errors.push(FieldValidationError {
            field: "planned_evidence_by_stage".into(),
            code: "missing_stage1_evidence".into(),
            message: "field `planned_evidence_by_stage` must include Stage-1 evidence (`stage1` / `stage_1` / `stage1_feature`)".into(),
        });
    }
}

#[cfg(test)]
#[path = "contract_validators_test.rs"]
mod tests;
