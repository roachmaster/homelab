//! The trusted controller observes the writer's termination message on its exact Pod.
//! A checkout prepares a candidate. Publication is recorded separately by the verifier.
use super::{
    coordinator::revision, pod_stopped, Assignment, CheckoutReceipt, Conflict, WorkspaceJobResult,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum WriterMessage {
    Prepared {
        checkout: CheckoutReceipt,
    },
    Published {
        ref_name: String,
        before_oid: String,
        after_oid: String,
        tree_sha: String,
        verification_digest: String,
    },
    RemoteChanged {
        observed: String,
    },
    Aborted {
        checkpoint: String,
    },
    Conflict {
        conflict: Conflict,
    },
    Retry {
        reason: String,
    },
}

impl WriterMessage {
    /// Parse only the bound writer's current, completed container. Logs and a
    /// sibling container's message cannot qualify for this operation.
    pub fn from_pod(
        pod: &Value,
        namespace: &str,
        job: Uuid,
        uid: Uuid,
        reported: &WorkspaceJobResult,
    ) -> Result<Self, &'static str> {
        if !pod_stopped(pod, namespace, job, uid) {
            return Err("workspace Job stop proof unconfirmed");
        }
        let container = pod["status"]["containerStatuses"]
            .as_array()
            .and_then(|list| list.iter().find(|s| s["name"] == "writer"))
            .ok_or("missing workspace writer status")?;
        let terminated = &container["state"]["terminated"];
        if terminated["exitCode"].as_i64() != Some(0) {
            // An unterminated or OOM-killed writer cannot attest what Git did.
            return Err("workspace writer did not finish the operation");
        }
        let raw = terminated["message"]
            .as_str()
            .filter(|text| !text.is_empty() && text.len() <= 4096)
            .ok_or("missing or oversized writer termination message")?;
        super::writer_receipt::decode(raw, reported)
    }

    /// Cross-check the controller's separately recorded disposition against the
    /// writer's actual bytes. A writer can never report that it published itself.
    pub fn agrees_with(
        &self,
        outcome: &WorkspaceJobResult,
        assignment: &Assignment,
        checkpoint_lease: Uuid,
        main: &str,
    ) -> bool {
        match (self, outcome) {
            (
                Self::Prepared { checkout },
                WorkspaceJobResult::Published {
                    main_revision,
                    feature_revision,
                },
            ) => {
                checkout.attempt.scope == assignment.scope
                    && checkout.assigned_branch == assignment.branch
                    && checkout
                        .bundle
                        .as_ref()
                        .is_none_or(|input| input.validate())
                    && checkout.attempt.lease == checkpoint_lease
                    && checkout.attempt.main_revision == main
                    && main_revision == main
                    && feature_revision == &checkout.candidate
                    && [
                        &checkout.checkpoint,
                        &checkout.fetched_feature,
                        &checkout.candidate,
                        &checkout.candidate_tree,
                    ]
                    .iter()
                    .all(|oid| revision(oid))
            }
            (
                Self::Published {
                    ref_name,
                    before_oid,
                    after_oid,
                    tree_sha,
                    verification_digest,
                },
                WorkspaceJobResult::Published {
                    main_revision,
                    feature_revision,
                },
            ) => {
                ref_name == &format!("refs/heads/{}", assignment.branch)
                    && main_revision == main
                    && feature_revision == after_oid
                    && revision(before_oid)
                    && revision(after_oid)
                    && revision(tree_sha)
                    && verification_digest.len() == 64
                    && verification_digest
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            }
            (Self::Conflict { conflict }, WorkspaceJobResult::Conflict { conflict: reported }) => {
                conflict == reported && conflict.main_revision == main
            }
            (
                Self::RemoteChanged { observed },
                WorkspaceJobResult::RemoteChanged { observed: reported },
            ) => revision(observed) && observed == reported && observed != main,
            (Self::Retry { reason }, WorkspaceJobResult::Retry { reason: reported }) => {
                reason == reported
            }
            (
                Self::Aborted { checkpoint },
                WorkspaceJobResult::Aborted {
                    checkpoint: reported,
                },
            ) => checkpoint == reported,
            _ => false,
        }
    }
}
