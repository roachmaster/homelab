//! Normal protected worker append/publish and owner-scoped result reads over an
//! owned fixture. No native unit/model is launched; the stop proof is fixture input.
use super::*;
use crate::worker::{Claim, ResultManifest, StopProof, WorkerApi};
use forge_work::work_api::{WorkCommand, WorkDestination};

pub(super) fn exercise(service: &Arc<WorkApiService>, worker: &mut WorkerApi, claim: &Claim) {
    let task = Uuid::parse_str(&claim.task_id).unwrap();
    let text = "éα".repeat(4500);
    let sha = forge_work::canonical::sha256_hex(text.as_bytes());
    worker.append_result(claim, 0, &text[..8000]).unwrap();
    worker.append_result(claim, 1, &text[8000..]).unwrap();
    let manifest = ResultManifest {
        sha256: sha.clone(),
        byte_count: text.len() as i64,
        chunk_count: 2,
    };
    worker
        .publish(
            claim,
            "failed",
            Some(&manifest),
            None,
            "Owned result read fixture",
            &StopProof {
                unit_name: claim.unit_name.clone(),
                scope_stopped: true,
                source: "systemd".into(),
                checked_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
            },
            None,
        )
        .unwrap()
        .unwrap();
    let page = |task, attempt, cursor, limit| {
        service
            .dispatch(
                WorkDestination::Result,
                "result-fixture",
                WorkCommand::Result {
                    project_alias: "homelab".into(),
                    task_id: task,
                    attempt_id: attempt,
                    cursor,
                    limit_bytes: limit,
                },
                Some(1),
            )
            .map(|(_, body)| body["event"].clone())
    };
    let first = page(task, claim.attempt_id, None, 4).unwrap();
    assert_eq!(first["content"], "éα");
    assert_eq!(first["result_digest"], sha);
    assert_eq!(first["offset_bytes"], 0);
    assert_eq!(first["total_bytes"], 18000);
    assert_eq!(first["complete"], false);
    let second = page(
        task,
        claim.attempt_id,
        Some(first["next_cursor"].as_str().unwrap().into()),
        4,
    )
    .unwrap();
    assert_eq!(second["offset_bytes"], 4);
    let crossing = page(task, claim.attempt_id, Some(format!("{sha}.7998")), 4).unwrap();
    assert_eq!(crossing["content"], &text[7998..8002]);
    let large = page(task, claim.attempt_id, None, 16384).unwrap();
    assert_eq!(large["content"].as_str().unwrap().len(), 16384);
    let last = page(
        task,
        claim.attempt_id,
        Some(large["next_cursor"].as_str().unwrap().into()),
        16384,
    )
    .unwrap();
    assert_eq!(last["offset_bytes"], 16384);
    assert_eq!(last["total_bytes"], 18000);
    assert_eq!(last["complete"], true);
    assert!(last["next_cursor"].is_null());
    assert!(matches!(
        page(
            task,
            claim.attempt_id,
            Some(format!("{}.0", "0".repeat(64))),
            4
        ),
        Err(WorkError::Rejected { status: 409, .. })
    ));
    for cursor in [
        format!("{sha}.1"),
        format!("{sha}.18000"),
        format!("{sha}.00"),
        format!("{sha}.100000000"),
    ] {
        assert!(matches!(
            page(task, claim.attempt_id, Some(cursor), 4),
            Err(WorkError::Rejected { status: 400, .. })
        ));
    }
    for limit in [3, 16385] {
        assert!(matches!(
            page(task, claim.attempt_id, None, limit),
            Err(WorkError::Rejected { status: 400, .. })
        ));
    }
    assert!(matches!(
        page(Uuid::new_v4(), claim.attempt_id, None, 4),
        Err(WorkError::NotFound { .. })
    ));
    assert!(matches!(
        page(task, Uuid::new_v4(), None, 4),
        Err(WorkError::NotFound { .. })
    ));
    let opened = service
        .dispatch(
            WorkDestination::Get,
            "result-fixture",
            WorkCommand::Get {
                project_alias: "homelab".into(),
                task_id: task,
            },
            Some(1),
        )
        .unwrap()
        .1;
    assert_eq!(opened["event"]["task"]["result"]["sha256"], sha);
    assert_eq!(opened["event"]["task"]["result"]["chunk_count"], 2);
    assert!(opened["event"]["task"]
        .get("reconciliation_receipt_id")
        .is_some());
}
