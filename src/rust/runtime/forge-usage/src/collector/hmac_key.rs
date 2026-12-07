//! Root-configured control secret acquisition.

use std::fs::OpenOptions;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

/// Acquire only this root-configured control secret; never provider
/// credentials (_read_hmac_key in usage_collector.py).
pub fn read_hmac_key(path: &Path, euid: u32) -> Result<Vec<u8>, String> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(crate::muse_process::o_nofollow() | crate::muse_process::o_nonblock())
        .open(path)
        .map_err(|_| "Unable to read usage HMAC key".to_string())?;
    let metadata = file
        .metadata()
        .map_err(|_| "Unable to read usage HMAC key".to_string())?;
    if !metadata.is_file()
        || metadata.size() < 1
        || metadata.size() > 65
        || metadata.mode() & 0o077 != 0
        || (metadata.uid() != 0 && metadata.uid() != euid)
    {
        return Err("Usage HMAC key must be private to its worker".to_string());
    }
    let mut value = Vec::new();
    file.read_to_end(&mut value)
        .map_err(|_| "Unable to read usage HMAC key".to_string())?;
    let value = &value[..value.len().min(66)];
    if value.len() == 32 {
        return Ok(value.to_vec());
    }
    let text = std::str::from_utf8(value).unwrap_or_default();
    let hex = text.strip_suffix('\n').unwrap_or(text);
    if hex.len() == 64
        && hex.bytes().all(|byte| {
            byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte) || (b'A'..=b'F').contains(&byte)
        })
    {
        let mut decoded = Vec::with_capacity(32);
        for pair in hex.as_bytes().chunks(2) {
            let pair = std::str::from_utf8(pair).unwrap_or_default();
            decoded.push(u8::from_str_radix(pair, 16).unwrap_or(0));
        }
        return Ok(decoded);
    }
    Err("Usage HMAC key must contain32bytes or64hex digits".to_string())
}
