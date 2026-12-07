//! Serve one named file from a stored preview zip.

use super::limits::{content_type, path_ok};
use super::zip::zip_read;

pub fn asset(content: &[u8], path: &str) -> Option<(String, Vec<u8>)> {
    if !path_ok(path) {
        return None;
    }
    let kind = content_type(path)?;
    let data = zip_read(content, path)?;
    Some((kind.to_string(), data))
}
