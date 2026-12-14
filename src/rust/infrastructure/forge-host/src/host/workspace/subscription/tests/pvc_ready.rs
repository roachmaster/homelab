use super::super::pvc_ready;
use forge_work::branch_guardian::dlq::Uuid;
use forge_work::event_delivery::{
    DeliveryEvent, DeliveryKind, WorkspacePvcReady, DELIVERY_SCHEMA_VERSION,
};
use forge_work::worker::workspace_sync::{Assignment, SyncScope};

#[test]
fn pvc_ready_requires_the_configured_assignment_and_subject() {
    for agent in ["agy", "codex", "grok", "muse"] {
        let scope = SyncScope {
            owner: "mission-control".into(),
            project: "homelab".into(),
            agent: agent.into(),
        };
        let assignment = Assignment {
            scope,
            namespace: "cicd".into(),
            claim: format!("forge-{agent}-proxy-smoke-workspace"),
            branch: format!("feature/{agent}"),
        };
        let ready = WorkspacePvcReady {
            owner: assignment.scope.owner.clone(),
            project: assignment.scope.project.clone(),
            agent: agent.into(),
            namespace: assignment.namespace.clone(),
            claim: assignment.claim.clone(),
            branch: assignment.branch.clone(),
            lease: Uuid::new_v4(),
            head_sha: "1".repeat(40),
        };
        let event = |ready| DeliveryEvent {
            schema_version: DELIVERY_SCHEMA_VERSION,
            event_id: Uuid::new_v4(),
            kind: DeliveryKind::WorkspacePvcReady(ready),
        };
        let valid = event(ready.clone());
        let subject = valid.subject();
        let payload = valid.to_payload().unwrap();
        assert_eq!(pvc_ready(&assignment, &subject, &payload).unwrap(), ready);
        assert!(pvc_ready(&assignment, "forge.workspaces.wake", &payload).is_err());

        let mut other = ready;
        other.namespace = "unrelated".into();
        let other = event(other).to_payload().unwrap();
        assert!(pvc_ready(&assignment, &subject, &other).is_err());
    }
}
