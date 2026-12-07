//! Bounds, content types, and path rules for Studio preview artifacts.

pub const MAX_ARTIFACT: usize = 16 * 1024 * 1024;
pub const MAX_ENTRIES: usize = 256;
pub const MAX_ARCHIVE: usize = MAX_ARTIFACT + 1024 * 1024;
pub const BUILD_SECONDS: u64 = 20;
pub const LINK_SECONDS: i64 = 900;

pub const CSP: &str =
    "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; \
img-src 'self' data:; media-src 'self'; font-src 'self'; connect-src 'self'; \
worker-src 'self'; base-uri 'none'; frame-ancestors 'none'; object-src 'none'; form-action 'none'";

pub fn content_type(path: &str) -> Option<&'static str> {
    let suffix = suffix_of(path)?;
    Some(match suffix {
        ".html" => "text/html; charset=utf-8",
        ".css" => "text/css; charset=utf-8",
        ".js" | ".mjs" => "text/javascript; charset=utf-8",
        ".wasm" => "application/wasm",
        ".json" => "application/json",
        ".txt" => "text/plain; charset=utf-8",
        ".bin" => "application/octet-stream",
        ".png" => "image/png",
        ".webp" => "image/webp",
        ".jpg" | ".jpeg" => "image/jpeg",
        ".gif" => "image/gif",
        ".ico" => "image/x-icon",
        ".svg" => "image/svg+xml",
        ".ogg" => "audio/ogg",
        ".wav" => "audio/wav",
        ".woff2" => "font/woff2",
        _ => return None,
    })
}

/// pathlib.Path(path).suffix: the final component's last dot suffix,
/// empty when the component starts with its only dot.
pub(super) fn suffix_of(path: &str) -> Option<&str> {
    let component = path.rsplit('/').next()?;
    let dot = component.rfind('.')?;
    if dot == 0 {
        return None;
    }
    Some(&component[dot..])
}

pub fn path_ok(path: &str) -> bool {
    if path.is_empty() || path.len() > 240 {
        return false;
    }
    path.split('/').all(|part| {
        let bytes = part.as_bytes();
        !bytes.is_empty()
            && bytes.len() <= 64
            && (bytes[0].is_ascii_alphanumeric() || bytes[0] == b'_')
            && bytes
                .iter()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
    })
}
