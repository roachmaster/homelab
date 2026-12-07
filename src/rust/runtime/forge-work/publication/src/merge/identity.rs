use serde_json::Value;

use crate::worker::native_identity::iso_epoch_seconds;
use crate::worker::review_candidate::sha1_hex;
use crate::worker::review_ports::ReviewError;

use crate::publication::publication_clients::PublicationError;

pub(super) fn sha(value: &Value) -> Result<String, PublicationError> {
    let text = value.as_str().unwrap_or_default();
    if text.len() == 40
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        Ok(text.to_string())
    } else {
        Err(PublicationError::Code("invalid_merge_identity".to_string()))
    }
}

pub(super) fn review_failure(error: ReviewError) -> PublicationError {
    match error {
        ReviewError::Code(code) => PublicationError::Code(code),
        ReviewError::Conflict(_) => PublicationError::Code("main_merge_conflict".to_string()),
        ReviewError::Busy => PublicationError::Code("workspace_busy".to_string()),
        ReviewError::Other(message) => PublicationError::Code(message),
    }
}

pub(super) fn is_sha_text(text: &str) -> bool {
    text.len() == 40
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(super) fn is_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Git SHA1 for the explicit unsigned UTF-8 commit sent to
/// GitHub. The server response must match before any
/// reference write. Explicit dates and identities make an
/// acknowledgement loss reproducible without changing the
/// tree, parents or commit identity.
pub fn merge_sha(payload: &Value) -> Result<String, PublicationError> {
    let invalid = || PublicationError::Code("invalid_merge_identity".to_string());
    let date = payload["author"]["date"].as_str().ok_or_else(invalid)?;
    let epoch = iso_epoch_seconds(date).ok_or_else(invalid)?;
    let timestamp = epoch as i64;
    let mut headers: Vec<String> = vec![format!(
        "tree {}",
        payload["tree"].as_str().unwrap_or_default()
    )];
    if let Some(parents) = payload["parents"].as_array() {
        for parent in parents {
            headers.push(format!("parent {}", parent.as_str().unwrap_or_default()));
        }
    }
    for kind in ["author", "committer"] {
        let identity = &payload[kind];
        let name = identity["name"].as_str().unwrap_or_default();
        let email = identity["email"].as_str().unwrap_or_default();
        if format!("{name}{email}")
            .chars()
            .any(|ch| matches!(ch, '<' | '>' | '\r' | '\n'))
        {
            return Err(invalid());
        }
        headers.push(format!("{kind} {name} <{email}> {timestamp} +0000"));
    }
    let raw = format!(
        "{}\n\n{}",
        headers.join("\n"),
        payload["message"].as_str().unwrap_or_default()
    );
    let mut framed = format!("commit {}\0", raw.len()).into_bytes();
    framed.extend_from_slice(raw.as_bytes());
    Ok(sha1_hex(&framed))
}
