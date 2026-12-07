//! Kubernetes limits each termination message to 4096 bytes. A large conflict is
//! emitted once on the writer's stdout, with its exact byte count and digest in
//! the bound Pod's termination field. The controller persists the complete paths.
use super::{WorkspaceJobResult, WriterMessage};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Write;

const INLINE_LIMIT: usize = 4096;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ConflictAttachment {
    conflict_bytes: usize,
    sha256: String,
}

pub(super) fn attachment_length(raw: &str) -> Option<usize> {
    let reference: ConflictAttachment = serde_json::from_str(raw).ok()?;
    (reference.sha256.len() == 64
        && reference.sha256.bytes().all(|c| c.is_ascii_hexdigit())
        && (4097..=super::MAX_PROJECTED_BYTES).contains(&reference.conflict_bytes))
    .then_some(reference.conflict_bytes)
}
pub fn write_termination(
    message: &WriterMessage,
    output: &mut impl Write,
    termination: &mut impl Write,
) -> Result<(), &'static str> {
    let body = serde_json::to_vec(message).map_err(|_| "invalid workspace outcome")?;
    if body.len() <= INLINE_LIMIT {
        return termination
            .write_all(&body)
            .map_err(|_| "cannot persist workspace outcome");
    }
    if !matches!(message, WriterMessage::Conflict { .. }) {
        return Err("unexpected oversized workspace outcome");
    }
    output
        .write_all(&body)
        .and_then(|_| output.write_all(b"\n"))
        .and_then(|_| output.flush())
        .map_err(|_| "cannot persist full workspace conflict")?;
    serde_json::to_writer(
        termination,
        &ConflictAttachment {
            conflict_bytes: body.len(),
            sha256: format!("{:x}", Sha256::digest(&body)),
        },
    )
    .map_err(|_| "cannot persist workspace conflict digest")
}

pub(super) fn decode(
    raw: &str,
    reported: &WorkspaceJobResult,
) -> Result<WriterMessage, &'static str> {
    if raw.is_empty() || raw.len() > INLINE_LIMIT {
        return Err("invalid writer termination message size");
    }
    if let Ok(message) = serde_json::from_str(raw) {
        return Ok(message);
    }
    let attachment: ConflictAttachment =
        serde_json::from_str(raw).map_err(|_| "invalid workspace writer termination message")?;
    let WorkspaceJobResult::Conflict { conflict } = reported else {
        return Err("writer attachment requires a conflict");
    };
    let message = WriterMessage::Conflict {
        conflict: conflict.clone(),
    };
    let bytes = serde_json::to_vec(&message).map_err(|_| "invalid conflict attachment")?;
    if bytes.len() <= INLINE_LIMIT
        || bytes.len() != attachment.conflict_bytes
        || format!("{:x}", Sha256::digest(&bytes)) != attachment.sha256
    {
        return Err("conflict paths differ from the stopped writer's digest");
    }
    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::workspace_sync::Conflict;
    #[test]
    fn wide_conflict_keeps_every_path_and_resists_same_length_replacement() {
        let conflict = Conflict {
            main_revision: "a".repeat(40),
            feature_revision: "b".repeat(40),
            paths: (0..200)
                .map(|i| format!("src/components/subsystem/module_{i}.rs"))
                .collect(),
        };
        let writer = WriterMessage::Conflict {
            conflict: conflict.clone(),
        };
        let mut log = vec![];
        let mut terminated = vec![];
        write_termination(&writer, &mut log, &mut terminated).unwrap();
        let observed = std::str::from_utf8(&terminated).unwrap();
        let body: WriterMessage = serde_json::from_slice(&log).unwrap();
        assert_eq!(body, writer);
        assert!(log.len() > 4096 && terminated.len() < 4096);
        assert_eq!(
            decode(
                observed,
                &WorkspaceJobResult::Conflict {
                    conflict: conflict.clone()
                }
            )
            .unwrap(),
            writer
        );
        let mut swapped = conflict;
        swapped.paths.swap(0, 1);
        assert!(decode(
            observed,
            &WorkspaceJobResult::Conflict { conflict: swapped }
        )
        .is_err());
        assert!(decode(
            observed,
            &WorkspaceJobResult::Retry {
                reason: "timeout".into()
            }
        )
        .is_err());
        assert!(write_termination(
            &writer,
            &mut std::io::Cursor::new(&mut [0; 0][..]),
            &mut Vec::new()
        )
        .is_err());
    }
}
