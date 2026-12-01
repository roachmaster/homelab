//! Pure parsers for `helm status -o json` and multi-document YAML manifests.

use crate::error::K8sError;
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use serde_yaml_ng::Value as YamlValue;

/// Structured release state extracted from `helm status --output json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelmReleaseStatus {
    pub name: String,
    pub namespace: String,
    pub revision: i64,
    pub status: String,
    pub chart: Option<String>,
    pub chart_version: Option<String>,
    pub app_version: Option<String>,
}

/// Parse `helm status <release> --output json` output.
pub fn parse_helm_status_json(raw: &str) -> Result<HelmReleaseStatus, K8sError> {
    let val: JsonValue =
        serde_json::from_str(raw).map_err(|e| K8sError::Parse(format!("helm status JSON: {e}")))?;
    let name = val["name"]
        .as_str()
        .ok_or_else(|| K8sError::Parse("helm status missing `name`".into()))?
        .to_string();
    let namespace = val["namespace"]
        .as_str()
        .ok_or_else(|| K8sError::Parse("helm status missing `namespace`".into()))?
        .to_string();
    let revision = val["version"].as_i64().unwrap_or(0);
    let status = val["info"]["status"]
        .as_str()
        .unwrap_or("unknown")
        .to_string();
    let chart = val["chart"]["metadata"]["name"].as_str().map(String::from);
    let chart_version = val["chart"]["metadata"]["version"]
        .as_str()
        .map(String::from);
    let app_version = val["chart"]["metadata"]["appVersion"]
        .as_str()
        .map(String::from);
    Ok(HelmReleaseStatus {
        name,
        namespace,
        revision,
        status,
        chart,
        chart_version,
        app_version,
    })
}

/// Parse multi-document `helm template` YAML output into individual Kubernetes resource documents.
pub fn parse_rendered_documents(yaml: &str) -> Result<Vec<YamlValue>, K8sError> {
    use serde::Deserialize as _;
    let mut docs = Vec::new();
    for doc in serde_yaml_ng::Deserializer::from_str(yaml) {
        let value = YamlValue::deserialize(doc)
            .map_err(|e| K8sError::Parse(format!("rendered manifest YAML: {e}")))?;
        if !value.is_null() {
            docs.push(value);
        }
    }
    if docs.is_empty() {
        return Err(K8sError::Parse(
            "rendered Helm output contained no Kubernetes documents".into(),
        ));
    }
    Ok(docs)
}
