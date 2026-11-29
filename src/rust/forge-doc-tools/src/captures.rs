//! Export reviewed, fixed-name owned QA captures as portal design references.

use crate::mermaid::sha256_hex;
use crate::ports::{DocError, DocFsRequest, DocFsResponse};
use forge_core::io_client::IoClient;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::Path;

pub const MIN_CAPTURE_BYTES: usize = 24;
pub const MAX_CAPTURE_BYTES: usize = 2 * 1024 * 1024;
const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

/// Fixed mapping of `(destination_asset, fixture_capture)` matching `export_captures.py`.
pub const CAPTURE_FILES: [(&str, &str); 10] = [
    ("forge-ide-chat-phone.png", "ide-chat-phone.png"),
    ("forge-ide-chat-desktop.png", "ide-chat-desktop.png"),
    (
        "forge-ide-chat-history-phone.png",
        "ide-chat-history-phone.png",
    ),
    (
        "forge-ide-workbench-phone.png",
        "ide-viewport-iphone13-portrait.png",
    ),
    (
        "forge-ide-workbench-explorer-phone.png",
        "ide-workbench-explorer-phone.png",
    ),
    (
        "forge-ide-workbench-project-options.png",
        "ide-workbench-project-options-phone.png",
    ),
    (
        "forge-ide-workbench-desktop.png",
        "ide-workbench-desktop.png",
    ),
    ("forge-ide-mail-inbox-phone.png", "ide-mail-inbox-phone.png"),
    (
        "forge-ide-mail-thread-phone.png",
        "ide-mail-thread-phone.png",
    ),
    (
        "forge-ide-mail-thread-desktop.png",
        "ide-mail-thread-desktop.png",
    ),
];

/// Provenance record for one exported PNG capture.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureRecord {
    pub asset: String,
    pub fixture_capture: String,
    pub width: u32,
    pub height: u32,
    pub sha256: String,
}

/// Top-level provenance manifest written to `docs/design/forge-ide-wireframes/capture-manifest.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureExportReport {
    pub schema_version: u32,
    pub reviewed_on: String,
    pub scope: String,
    pub source: Map<String, Value>,
    pub captures: Vec<CaptureRecord>,
}

/// Validate a bounded PNG buffer and return `(width, height)` from bytes `16..24`.
pub fn parse_png_dimensions(bytes: &[u8]) -> Result<(u32, u32), DocError> {
    if !bytes.starts_with(PNG_SIGNATURE)
        || !(MIN_CAPTURE_BYTES..=MAX_CAPTURE_BYTES).contains(&bytes.len())
    {
        return Err(DocError::Validation("Capture is not a bounded PNG".into()));
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    Ok((width, height))
}

/// Validate a passed unchanged-source QA run directory and export all 10 fixed captures.
pub fn export_captures<F>(
    fs: &F,
    run_dir: &Path,
    repo_root: &Path,
    reviewed_on: &str,
) -> Result<CaptureExportReport, DocError>
where
    F: IoClient<Request = DocFsRequest, Response = DocFsResponse, Error = DocError>,
{
    let metadata: Value = serde_json::from_slice(&read_bytes(fs, &run_dir.join("run.json"))?)
        .map_err(|e| DocError::Validation(format!("Invalid run.json: {e}")))?;
    let browser: Value =
        serde_json::from_slice(&read_bytes(fs, &run_dir.join("browser/result.json"))?)
            .map_err(|e| DocError::Validation(format!("Invalid browser/result.json: {e}")))?;

    let status_ok = metadata.get("status").and_then(Value::as_str) == Some("passed");
    let consistency_ok =
        metadata.get("source_consistency").and_then(Value::as_str) == Some("unchanged");
    let browser_ok = browser.get("status").and_then(Value::as_str) == Some("passed");
    if !(status_ok && consistency_ok && browser_ok) {
        return Err(DocError::Validation(
            "Only a passed unchanged-source owned fixture run can be exported".into(),
        ));
    }

    let mut records = Vec::with_capacity(CAPTURE_FILES.len());
    for (target, fixture) in CAPTURE_FILES {
        let path = run_dir.join("browser").join(fixture);
        if is_symlink(fs, &path)? {
            return Err(DocError::Validation("Capture must be a regular PNG".into()));
        }
        let data = read_bytes(fs, &path)?;
        let (width, height) = parse_png_dimensions(&data)?;
        records.push(CaptureRecord {
            asset: target.to_string(),
            fixture_capture: fixture.to_string(),
            width,
            height,
            sha256: sha256_hex(&data),
        });
    }

    let destination = repo_root.join("src/rust/forge-ide-web-host/design");
    for record in &records {
        fs.execute(DocFsRequest::CopyFile {
            from: run_dir.join("browser").join(&record.fixture_capture),
            to: destination.join(&record.asset),
        })?;
    }

    let mut source = Map::new();
    if let Some(src_obj) = metadata.get("source").and_then(Value::as_object) {
        for key in ["revision", "dirty", "source_sha256"] {
            if let Some(val) = src_obj.get(key) {
                source.insert(key.to_string(), val.clone());
            }
        }
    }

    let report = CaptureExportReport {
        schema_version: 1,
        reviewed_on: reviewed_on.to_string(),
        scope: "Disposable generated-UI acceptance fixtures; editable controls masked; no operator data.".to_string(),
        source,
        captures: records,
    };

    let manifest_path = repo_root.join("docs/design/forge-ide-wireframes/capture-manifest.json");
    let mut json =
        serde_json::to_string_pretty(&report).map_err(|e| DocError::Validation(e.to_string()))?;
    json.push('\n');
    fs.execute(DocFsRequest::WriteBytes {
        path: manifest_path,
        bytes: json.into_bytes(),
    })?;

    Ok(report)
}

fn read_bytes<F>(fs: &F, path: &Path) -> Result<Vec<u8>, DocError>
where
    F: IoClient<Request = DocFsRequest, Response = DocFsResponse, Error = DocError>,
{
    match fs.execute(DocFsRequest::ReadBytes(path.to_path_buf()))? {
        DocFsResponse::Bytes(b) => Ok(b),
        _ => Err(DocError::Io("unexpected ReadBytes response".into())),
    }
}

fn is_symlink<F>(fs: &F, path: &Path) -> Result<bool, DocError>
where
    F: IoClient<Request = DocFsRequest, Response = DocFsResponse, Error = DocError>,
{
    match fs.execute(DocFsRequest::IsSymlink(path.to_path_buf()))? {
        DocFsResponse::Bool(v) => Ok(v),
        _ => Err(DocError::Io("unexpected IsSymlink response".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_png_dimensions_reads_big_endian_ihdr() {
        let mut png = Vec::from(&PNG_SIGNATURE[..]);
        png.extend_from_slice(&[0, 0, 0, 13, b'I', b'H', b'D', b'R']);
        png.extend_from_slice(&390u32.to_be_bytes());
        png.extend_from_slice(&664u32.to_be_bytes());
        assert_eq!(parse_png_dimensions(&png).unwrap(), (390, 664));
        assert!(parse_png_dimensions(b"not a png").is_err());
    }
}
