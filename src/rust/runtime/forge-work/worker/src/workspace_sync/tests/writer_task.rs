//! Validate the read-only controller projection before constructing a Git writer.
mod publish_offline;
use super::WorkspaceJobOrder;
use serde_json::json;
use uuid::Uuid;
const JOB: &str = "11200000-0000-4000-8000-000000000001";
const POD: &str = "11200000-0000-4000-8000-000000000002";

#[test]
fn corrupted_foreign_and_unbounded_orders_are_refused_at_admission() {
    let lease = Uuid::new_v4();
    let scope = json!({"owner":"mission-control","project":"homelab","agent":"codex"});
    let assignment = json!({"scope":scope,"namespace":"cicd","claim":"forge-codex-proxy-smoke-workspace","branch":"feature/codex"});
    let order = json!({"generation":1,"job_uid":JOB,"pod_uid":POD,"assignment":assignment,"lease":lease,"kind":"Sync","main":"a".repeat(40)});
    let parse = |bytes: &[u8], role: &str, agent: &str, id: Uuid| {
        WorkspaceJobOrder::read(bytes, role, agent, &id.to_string(), JOB, POD)
    };
    let bytes = serde_json::to_vec(&order).unwrap();
    assert!(
        WorkspaceJobOrder::read(
            &bytes[..],
            "workspace-job",
            "codex",
            &lease.to_string(),
            JOB,
            &Uuid::new_v4().to_string()
        )
        .is_err(),
        "recreated Pod reused the predecessor's grant"
    );
    assert!(
        WorkspaceJobOrder::read(
            &bytes[..],
            "workspace-job",
            "codex",
            &lease.to_string(),
            &Uuid::new_v4().to_string(),
            POD
        )
        .is_err(),
        "recreated Job reused the predecessor's grant"
    );
    assert!(parse(&bytes, "agent-proxy", "codex", lease).is_err());
    assert!(parse(&bytes, "workspace-job", "grok", lease).is_err());
    assert!(parse(&bytes, "workspace-job", "codex", Uuid::new_v4()).is_err());
    assert!(parse(b"{", "workspace-job", "codex", lease).is_err());
    assert!(parse(
        &vec![b' '; super::MAX_PROJECTED_BYTES + 1],
        "workspace-job",
        "codex",
        lease
    )
    .is_err());
    for (path, value) in [
        ("/main", "bad"),
        ("/assignment/scope/project", "other"),
        ("/assignment/scope/owner", "other"),
        ("/assignment/namespace", "default"),
        ("/assignment/claim", "forge-grok-proxy-smoke-workspace"),
    ] {
        let mut bad = order.clone();
        *bad.pointer_mut(path).unwrap() = value.into();
        assert!(parse(
            &serde_json::to_vec(&bad).unwrap(),
            "workspace-job",
            "codex",
            lease
        )
        .is_err());
    }
    // A repair projection may contain the full, confirmed conflict path list.
    let paths: Vec<_> = (0..1500)
        .map(|i| format!("src/modules/feature_{i}.rs"))
        .collect();
    let mut repair = order.clone();
    repair["kind"] = json!("Repair");
    repair["repair"] = json!({"task_id":Uuid::new_v4(),"conflict":{"main_revision":"a".repeat(40),"feature_revision":"b".repeat(40),"paths":paths}});
    let bytes = serde_json::to_vec(&repair).unwrap();
    assert!(bytes.len() > 16384);
    assert!(parse(&bytes, "workspace-job", "codex", lease).is_ok());
}

#[test]
fn a_feature_ref_race_schedules_fresh_verification_without_waiting_for_a_main_merge() {
    use super::classify;
    use crate::worker::workspace_sync::{CheckoutError, WriterMessage};
    let expected = "b".repeat(40);
    let observed = "c".repeat(40);
    let feature = classify(Err(CheckoutError::StaleFeatureLease {
        expected: expected.clone(),
        observed: observed.clone(),
    }))
    .unwrap();
    assert_eq!(feature, WriterMessage::Retry {
        reason: format!("assigned feature ref changed from {expected} to {observed}; fresh verification required"),
    });
    assert_eq!(
        classify(Err(CheckoutError::RemoteChanged {
            observed: observed.clone()
        }))
        .unwrap(),
        WriterMessage::RemoteChanged { observed }
    );
}
