//! Classify a finished writer using the exact Pod status observed by the supervisor.
//! A prepared checkout is retained for independent verification and cannot complete delivery.
use super::{
    coordinator::{repository_path, revision},
    pod_stopped, WriterIntent, WriterMessage,
};
use serde_json::{json, Value};
use uuid::Uuid;

pub(super) fn observation(
    intent: &WriterIntent,
    job: Uuid,
    uid: Uuid,
    pod: &Value,
    read: impl FnOnce(usize) -> Result<String, String>,
) -> Result<Value, String> {
    if super::writer_oom_stopped(pod, &intent.assignment.namespace, job, uid) {
        return Ok(json!({"pod":pod,"outcome":super::WorkspaceJobResult::OomKilled}));
    }
    if !pod_stopped(pod, &intent.assignment.namespace, job, uid) {
        return Err("bound writer stop is uncertain".into());
    }
    let terminated = &pod["status"]["containerStatuses"]
        .as_array()
        .and_then(|s| s.iter().find(|c| c["name"] == "writer"))
        .ok_or("missing terminated writer")?["state"]["terminated"];
    if terminated["exitCode"].as_i64() != Some(0) {
        return Err("writer stopped without a checkout receipt".into());
    }
    let raw = terminated["message"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 4096)
        .ok_or("missing bounded writer receipt")?;
    let mut attachment = None;
    let message: WriterMessage = if let Ok(msg) = serde_json::from_str(raw) {
        msg
    } else {
        let size =
            super::writer_receipt::attachment_length(raw).ok_or("invalid conflict receipt")?;
        let content = read(size)?;
        let super::WorkspaceJobResult::Conflict { conflict } =
            serde_json::from_str(&content).map_err(|_| "invalid conflict attachment")?
        else {
            return Err("attachment is not a conflict".into());
        };
        let msg =
            super::writer_receipt::decode(raw, &super::WorkspaceJobResult::Conflict { conflict })?;
        if serde_json::to_string(&msg).map_err(|_| "invalid conflict encoding")? != content {
            return Err("noncanonical conflict attachment".into());
        }
        attachment = Some(content);
        msg
    };
    let action = intent.action()?;
    let original = intent.repair.as_ref().map_or(intent.lease, |r| r.task_id);
    let valid = match &message {
        WriterMessage::Prepared { checkout: c } => {
            action != "abort"
                && action != "publish"
                && pod["status"]["phase"] == "Succeeded"
                && c.attempt.scope == intent.assignment.scope
                && c.assigned_branch == intent.assignment.branch
                && c.bundle.as_ref().is_none_or(|input| input.validate())
                && c.attempt.lease == original
                && c.attempt.main_revision == intent.main
                && [
                    &c.checkpoint,
                    &c.fetched_feature,
                    &c.candidate,
                    &c.candidate_tree,
                ]
                .iter()
                .all(|s| revision(s))
        }
        WriterMessage::Published {
            ref_name,
            before_oid,
            after_oid,
            tree_sha,
            verification_digest,
        } => {
            action == "publish"
                && pod["status"]["phase"] == "Succeeded"
                && intent.publish.as_ref().is_some_and(|grant| {
                    ref_name == &grant.target_ref
                        && verification_digest == &grant.verification_digest
                })
                && ref_name == &format!("refs/heads/feature/{}", intent.assignment.scope.agent)
                && revision(before_oid)
                && revision(after_oid)
                && revision(tree_sha)
                && verification_digest.len() == 64
                && verification_digest
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        }
        WriterMessage::Conflict { conflict: c } => {
            action != "abort"
                && action != "publish"
                && c.main_revision == intent.main
                && revision(&c.feature_revision)
                && !c.paths.is_empty()
                && c.paths.iter().all(|p| repository_path(p))
        }
        WriterMessage::Retry { reason } => !reason.trim().is_empty() && reason.len() <= 2048,
        WriterMessage::RemoteChanged { observed } => {
            action == "prepare" && revision(observed) && observed != &intent.main
        }
        WriterMessage::Aborted { checkpoint } => {
            action == "abort"
                && pod["status"]["phase"] == "Succeeded"
                && intent.repair.as_ref().is_some_and(|r| {
                    checkpoint == &r.conflict.feature_revision && revision(checkpoint)
                })
        }
    };
    if !valid {
        return Err("terminated writer receipt differs from its assignment".into());
    }
    let mut evidence = json!({"pod":pod,"outcome":message});
    if let Some(bytes) = attachment {
        evidence["attachment"] = json!(bytes);
    }
    Ok(evidence)
}
