//! Pure input validators for release names, namespaces, chart paths, image digests, and CLI args.

use crate::error::K8sError;
use std::path::{Component, Path, PathBuf};

/// Accept stable K3s release tags for the upstream installer.
pub(crate) fn validate_k3s_version(value: &str) -> Result<(), K8sError> {
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let valid = value
        .strip_prefix('v')
        .and_then(|tag| tag.split_once("+k3s"))
        .is_some_and(|(release, build)| {
            release.split('.').count() == 3 && release.split('.').all(digits) && digits(build)
        });
    if !valid {
        return Err(K8sError::Validation(
            "k3s version must be a stable release tag such as v1.37.2+k3s1".into(),
        ));
    }
    Ok(())
}

/// Validate an RFC-1123 DNS label (used for Kubernetes namespaces, Helm releases, and node names).
pub fn validate_dns_label(field: &str, value: &str) -> Result<(), K8sError> {
    if value.is_empty() || value.len() > 63 {
        return Err(K8sError::Validation(format!(
            "{field} must be between 1 and 63 characters (got {})",
            value.len()
        )));
    }
    if value.starts_with('-') || value.ends_with('-') {
        return Err(K8sError::Validation(format!(
            "{field} `{value}` must start and end with an ASCII lowercase letter or digit"
        )));
    }
    if !value
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(K8sError::Validation(format!(
            "{field} `{value}` must contain only [a-z0-9-]"
        )));
    }
    Ok(())
}

/// Validate a non-flag plain token (resource kind, selector, condition, apt package, service name).
pub fn validate_safe_token(field: &str, value: &str) -> Result<(), K8sError> {
    if value.is_empty() || value.len() > 256 {
        return Err(K8sError::Validation(format!(
            "{field} must be between 1 and 256 bytes"
        )));
    }
    if value.starts_with('-') {
        return Err(K8sError::Validation(format!(
            "{field} `{value}` must not begin with `-`"
        )));
    }
    if value
        .chars()
        .any(|c| c.is_control() || c == '\0' || c.is_whitespace())
    {
        return Err(K8sError::Validation(format!(
            "{field} `{value}` contains forbidden whitespace or control characters"
        )));
    }
    Ok(())
}

/// Validate a label selector such as `app.kubernetes.io/instance=forge-hello`.
pub fn validate_label_selector(selector: &str) -> Result<(), K8sError> {
    if selector.is_empty() || selector.len() > 256 {
        return Err(K8sError::Validation(
            "label selector must be 1..=256 characters".into(),
        ));
    }
    if selector.starts_with('-') {
        return Err(K8sError::Validation(
            "label selector must not begin with `-`".into(),
        ));
    }
    if selector.bytes().any(|b| {
        !(b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'/' | b'=' | b','))
    }) {
        return Err(K8sError::Validation(format!(
            "label selector `{selector}` contains invalid characters"
        )));
    }
    Ok(())
}

/// Validate an API host or IP address without URL schemes, whitespace, or path separators.
pub fn validate_api_host(host: &str) -> Result<(), K8sError> {
    if host.is_empty() || host.len() > 253 {
        return Err(K8sError::Validation(
            "api_host must be between 1 and 253 characters".into(),
        ));
    }
    if host.starts_with('-')
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':'))
    {
        return Err(K8sError::Validation(format!(
            "api_host `{host}` must be a hostname or IP literal without scheme or whitespace"
        )));
    }
    Ok(())
}

/// Validate a relative or configured filesystem path without NUL or parent (`..`) traversal.
pub fn validate_no_parent_traversal(field: &str, path: &Path) -> Result<(), K8sError> {
    let text = path.to_string_lossy();
    if text.is_empty() {
        return Err(K8sError::Validation(format!("{field} must not be empty")));
    }
    if text.contains('\0') || text.starts_with('-') {
        return Err(K8sError::Validation(format!(
            "{field} `{text}` contains invalid characters"
        )));
    }
    if path.components().any(|c| c == Component::ParentDir) {
        return Err(K8sError::Validation(format!(
            "{field} `{text}` must not contain `..` path traversal"
        )));
    }
    Ok(())
}

/// Resolve and verify that a chart path stays contained under `chart_root`.
pub fn validate_chart_path(chart_root: &Path, chart: &Path) -> Result<PathBuf, K8sError> {
    validate_no_parent_traversal("chart_root", chart_root)?;
    validate_no_parent_traversal("chart", chart)?;
    if chart.is_absolute() {
        if !chart.starts_with(chart_root) {
            return Err(K8sError::Validation(format!(
                "chart path `{}` escapes configured chart_root `{}`",
                chart.display(),
                chart_root.display()
            )));
        }
        return Ok(chart.to_path_buf());
    }
    Ok(chart_root.join(chart))
}

/// Validate a Helm `--set` / `--set-string` key=value pair.
pub fn validate_set_pair(key: &str, value: &str) -> Result<(), K8sError> {
    if key.is_empty() || key.len() > 128 {
        return Err(K8sError::Validation(
            "helm --set key must be 1..=128 characters".into(),
        ));
    }
    if key.starts_with('-')
        || key.contains('=')
        || key
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\0')
    {
        return Err(K8sError::Validation(format!(
            "helm --set key `{key}` contains forbidden characters"
        )));
    }
    if value.contains('\0') || value.contains('\n') || value.contains('\r') {
        return Err(K8sError::Validation(format!(
            "helm --set value for `{key}` contains control newlines or NUL"
        )));
    }
    Ok(())
}

/// Enforce immutable `@sha256:<64 hex>` digest pinning and forbid `:latest` tags.
pub fn validate_pinned_image_digest(image_ref: &str) -> Result<(), K8sError> {
    if image_ref.contains(":latest") {
        return Err(K8sError::ContractViolation(vec![format!(
            "image `{image_ref}` uses mutable `:latest` tag instead of an immutable @sha256 digest"
        )]));
    }
    let Some((_, digest)) = image_ref.split_once("@sha256:") else {
        return Err(K8sError::ContractViolation(vec![format!(
            "image `{image_ref}` must be pinned by `@sha256:<64 hex chars>`"
        )]));
    };
    if digest.len() != 64
        || !digest
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(K8sError::ContractViolation(vec![format!(
            "image `{image_ref}` has malformed sha256 digest"
        )]));
    }
    Ok(())
}

/// Validate an HTTPS URL used for GPG key or installer retrieval.
pub fn validate_https_url(field: &str, url: &str) -> Result<(), K8sError> {
    if !url.starts_with("https://") || url.len() <= 8 {
        return Err(K8sError::Validation(format!(
            "{field} `{url}` must be an https:// URL"
        )));
    }
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(K8sError::Validation(format!(
            "{field} `{url}` contains forbidden whitespace or control characters"
        )));
    }
    Ok(())
}
