use crate::ports::DocError;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

const MAX_REPORT_BYTES: usize = 1024 * 1024;

#[derive(Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ResourceReport {
    pub schema_version: u32,
    pub captured_at_utc: String,
    pub namespaces: Vec<Namespace>,
}

#[derive(Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Namespace {
    pub name: String,
    pub deployments: Vec<Deployment>,
    #[serde(default)]
    pub statefulsets: Vec<Deployment>,
    pub pods: Vec<Pod>,
    #[serde(default)]
    pub claims: Vec<Claim>,
    #[serde(default)]
    pub cronjobs: Vec<String>,
}

#[derive(Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Deployment {
    pub name: String,
    pub desired: u32,
    pub ready: u32,
}

#[derive(Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Claim {
    pub name: String,
    pub phase: ClaimPhase,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub(super) enum ClaimPhase {
    Bound,
    Pending,
    Lost,
    Unknown,
}

#[derive(Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Pod {
    pub name: String,
    pub phase: Phase,
    pub ready: bool,
    pub controller_kind: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub(super) enum Phase {
    Running,
    Succeeded,
    Failed,
    Pending,
    Unknown,
}

impl ResourceReport {
    pub fn parse(bytes: &[u8]) -> Result<Self, DocError> {
        if bytes.len() > MAX_REPORT_BYTES {
            return Err(DocError::Validation("K3s report exceeds 1 MiB".into()));
        }
        let mut report: Self = serde_json::from_slice(bytes).map_err(|error| {
            DocError::Validation(format!(
                "Invalid K3s report at line {}, column {}",
                error.line(),
                error.column()
            ))
        })?;
        if report.schema_version != 1
            || !timestamp_shape(&report.captured_at_utc)
            || report.namespaces.is_empty()
        {
            return Err(DocError::Validation("Invalid K3s report metadata".into()));
        }

        validate_names(report.namespaces.iter().map(|ns| ns.name.as_str()))?;
        for ns in &mut report.namespaces {
            validate_names(ns.deployments.iter().map(|item| item.name.as_str()))?;
            validate_names(ns.pods.iter().map(|item| item.name.as_str()))?;
            validate_names(ns.statefulsets.iter().map(|item| item.name.as_str()))?;
            validate_names(ns.claims.iter().map(|item| item.name.as_str()))?;
            validate_names(ns.cronjobs.iter().map(String::as_str))?;
            ns.deployments
                .sort_by(|left, right| left.name.cmp(&right.name));
            ns.pods.sort_by(|left, right| left.name.cmp(&right.name));
        }
        report
            .namespaces
            .sort_by(|left, right| left.name.cmp(&right.name));
        Ok(report)
    }
}

fn validate_names<'a>(names: impl Iterator<Item = &'a str>) -> Result<(), DocError> {
    let mut seen = HashSet::new();
    for name in names {
        if name.is_empty()
            || name.len() > 253
            || !name.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'.')
            })
            || !seen.insert(name)
        {
            return Err(DocError::Validation(
                "Invalid or duplicate K3s resource name".into(),
            ));
        }
    }
    Ok(())
}

fn timestamp_shape(value: &str) -> bool {
    value.len() == 20
        && value
            .bytes()
            .zip(b"0000-00-00T00:00:00Z")
            .all(|(actual, expected)| {
                if *expected == b'0' {
                    actual.is_ascii_digit()
                } else {
                    actual == *expected
                }
            })
}
