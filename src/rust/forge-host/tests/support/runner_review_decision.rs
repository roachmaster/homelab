//! Standalone reviews enter through the normal runner registrar and dispatch.
//! Background maintenance has no database in this fixture. The control channel
//! is live; the request thread uses transactional, parameter-checking SQL storage.
use super::fixture::work_config;
use forge_postgres::{
    boot::DatabaseSessionFactory,
    io_client::{
        control_fixture::{ControlDatabase, REPAIR_CHILD, REVIEW, TASK},
        SessionClient, SessionProvider,
    },
    runner_composition::create_work_service_with,
    AdapterError, PgConfig,
};
use forge_work::{
    work_api::{decode, WorkApiService, WorkDestination},
    WorkError,
};
use serde_json::{json, Value};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::{self, JoinHandle, ThreadId},
};

struct Database {
    caller: ThreadId,
    db: ControlDatabase,
}
impl SessionProvider for Database {
    fn acquire(&self) -> Result<Box<dyn SessionClient>, AdapterError> {
        if thread::current().id() != self.caller {
            return Err(AdapterError::Unavailable(
                "background maintenance unavailable".into(),
            ));
        }
        self.db.acquire()
    }
}

struct Host {
    db: ControlDatabase,
    service: Arc<WorkApiService>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}
impl Drop for Host {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.thread.take().unwrap().join().unwrap();
    }
}
impl Host {
    fn new(schedulable: bool) -> Self {
        Self::start(ControlDatabase::for_review(schedulable), work_config())
    }
    fn start(db: ControlDatabase, cfg: forge_work::work_config::WorkApiConfig) -> Self {
        let transport = Database {
            caller: thread::current().id(),
            db: db.clone(),
        };
        let host = create_work_service_with(
            &cfg,
            DatabaseSessionFactory::with_transport(PgConfig::new(&cfg.owner), Arc::new(transport)),
        )
        .unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let thread = host
            .workflow_thread
            .spawn(host.service.clone(), stop.clone());
        Self {
            db,
            service: host.service,
            stop,
            thread: Some(thread),
        }
    }
    fn decide(&self, body: &Value) -> Result<(u16, Value), WorkError> {
        let destination = WorkDestination::ReviewDecide;
        let request = decode(destination, "review-fixture", body)?;
        self.service
            .dispatch(destination, "review-fixture", request, None)
    }
}
fn repair() -> Value {
    json!({"kind":"work_review_decide","request_id":"review-fixture","project_alias":"homelab","task_id":TASK,"expected_revision":7,
    "idempotency_key":"stable-review","review_id":REVIEW,"decision":"repair","agent_profile":"grok-primary","note":"Resolve the failing source assertions",
    "findings":[{"finding_id":"updated","category":"source","summary":"Updated finding"},{"finding_id":"additional","category":"source","summary":"New evidence"}]})
}
#[test]
fn review_repair_pins_an_implement_recipe_and_replays_one_child_after_a_lost_response() {
    let host = Host::new(true);
    let request = repair();
    let (code, response) = host.decide(&request).unwrap();
    assert_eq!(code, 202);
    let receipt = &response["event"];
    assert_eq!(receipt["task_id"], TASK.to_string());
    assert_eq!(receipt["repair_task_id"], REPAIR_CHILD.to_string());
    assert_eq!(receipt["review_id"], REVIEW.to_string());
    assert_eq!(receipt["revision"], 8);
    let snapshot = host.db.projection();
    let review = snapshot.review.unwrap();
    let expected = work_config()
        .resolve_recipe("grok-primary", "implement")
        .unwrap();
    let pin = review.pin.unwrap();
    assert_eq!(
        pin,
        (
            "grok-primary".to_owned(),
            expected.to_dict(),
            expected.digest
        )
    );
    let ids: Vec<_> = review
        .findings
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["finding_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["retained", "updated", "additional"]);
    assert_eq!(review.findings[1]["summary"], "Updated finding");
    assert_eq!(
        review.feedback.unwrap(),
        json!({"note":request["note"],"findings":review.findings})
    );
    assert_eq!(review.child, Some(REPAIR_CHILD));
    assert_eq!(review.status, "repair");
    assert_eq!(
        snapshot.decision_event.unwrap()["repair_task_id"],
        REPAIR_CHILD.to_string()
    );
    let db = host.db.clone();
    drop(host);
    let mut cfg = work_config();
    cfg.allowed_modes.retain(|m| m != "implement");
    let host = Host::start(db, cfg);
    let mut fresh = request.clone();
    fresh["idempotency_key"] = json!("fresh-review");
    fresh["expected_revision"] = json!(8);
    assert!(matches!(
        host.decide(&fresh),
        Err(WorkError::Rejected { status: 403, .. })
    ));
    let (code, replay) = host.decide(&request).unwrap();
    assert_eq!(code, 202);
    for key in [
        "task_id",
        "repair_task_id",
        "revision",
        "review_id",
        "status",
    ] {
        assert_eq!(replay["event"][key], receipt[key]);
    }
    let mut different = request.clone();
    different["note"] = json!("different intent");
    assert!(matches!(
        host.decide(&different),
        Err(WorkError::Rejected { status: 409, .. })
    ));
    let replayed = host.db.projection();
    assert_eq!((replayed.events, replayed.revision), (1, 8));
    assert_eq!(replayed.notifications, ["forge_coding_jobs"]);
}

#[test]
fn review_repair_rolls_back_feedback_and_pins_if_scheduling_refuses() {
    let host = Host::new(false);
    let mut unauthorized = repair();
    unauthorized["agent_profile"] = json!("ungranted-profile");
    assert!(matches!(
        host.decide(&unauthorized),
        Err(WorkError::Rejected { status: 403, .. })
    ));
    assert!(
        matches!(host.decide(&repair()),Err(WorkError::Store{ref message}) if message.contains("schedule_repair returned no id"))
    );
    let saved = host.db.projection();
    assert_eq!((saved.events, saved.revision), (0, 7));
    assert!(saved.notifications.is_empty() && saved.rollbacks > 0);
    let state = saved.review.unwrap();
    assert_eq!(state.status, "handoff");
    assert!(state.pin.is_none() && state.child.is_none() && state.feedback.is_none());
    assert_eq!(state.findings[1]["finding_id"], "closed");
}

#[test]
fn approval_requires_all_open_findings_and_commits_the_attested_candidate_only_when_queued() {
    let mut body = repair();
    body["decision"] = json!("approve");
    body.as_object_mut().unwrap().remove("findings");
    let host = Host::new(true);
    for ids in [json!(["updated"]), json!(["retained", "updated", "closed"])] {
        body["verified_finding_ids"] = ids;
        assert!(matches!(
            host.decide(&body),
            Err(WorkError::Rejected { status: 409, .. })
        ));
        let saved = host.db.projection();
        assert!(saved.review.unwrap().attestation.is_none());
        assert!(saved.notifications.is_empty());
        assert_eq!((saved.revision, saved.events), (7, 0));
    }
    body["verified_finding_ids"] = json!(["retained", "updated"]);
    let blocked = Host::new(false);
    assert!(matches!(
        blocked.decide(&body),
        Err(WorkError::Rejected { status: 409, .. })
    ));
    let saved = blocked.db.projection();
    assert!(saved.review.unwrap().attestation.is_none());
    assert_eq!((saved.revision, saved.events), (7, 0));
    let (code, receipt) = host.decide(&body).unwrap();
    assert_eq!(code, 202);
    assert_eq!(receipt["event"]["review_id"], REVIEW.to_string());
    let (code, replay) = host.decide(&body).unwrap();
    assert_eq!(code, 202);
    assert_eq!(replay["event"]["revision"], receipt["event"]["revision"]);
    let saved = host.db.projection();
    assert_eq!((saved.revision, saved.events), (8, 1));
    assert_eq!(saved.notifications, ["forge_coding_jobs"]);
    let review = saved.review.unwrap();
    assert_eq!(review.status, "approved");
    assert!(review.child.is_none());
    assert_eq!(
        review.attestation,
        Some(
            json!({"closed_by":"owner","owner":"mcp-fixture","candidate_commit":"c".repeat(40),"gate_manifest_sha256":"d".repeat(64),"verified_finding_ids":body["verified_finding_ids"],"note":body["note"]})
        )
    );
}
