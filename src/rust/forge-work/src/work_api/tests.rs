use super::*;
use crate::catalog::WorkCatalog;
use crate::decision_requests::{
    ExternalOverrideRequest, ExternalRecoveryRequest, HandoffAuthority, HandoffRequest,
    PlanDecideRequest, PublicationRetryRequest, RepairRequest, ReviewDecideRequest,
};
use crate::port_admission::WorkAdmissionPort;
use crate::port_decision::WorkDecisionPort;
use crate::port_read::WorkReadPort;
use crate::work_config::{parse_work_config, rejected_reason, WorkApiConfig};
use crate::work_error::WorkError;
use crate::work_requests::{AcceptRequest, CancelRequest, ResumeRequest, SubmitRequest};
use crate::work_types::{
    ControlOutcome, EventPage, PolicyIdentity, ResultChunk, TaskPage, TaskSummary,
};
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

mod submit_replay;

#[test]
fn catalog_author_options_requires_explicit_version_one_before_port_dispatch() {
    let mut body = json!({"kind":"work_catalog","request_id":"fixture"});
    assert!(matches!(
        decode(WorkDestination::Catalog, "fixture", &body).unwrap(),
        WorkCommand::Catalog
    ));
    body["workflow_options_version"] = json!(1);
    assert!(matches!(
        decode(WorkDestination::Catalog, "fixture", &body).unwrap(),
        WorkCommand::CatalogWithWorkflowOptions
    ));
    for version in [
        json!(null),
        json!(true),
        json!(0),
        json!(2),
        json!("1"),
        json!(1.5),
        json!([]),
        json!({}),
    ] {
        body["workflow_options_version"] = version;
        assert!(matches!(
            decode(WorkDestination::Catalog, "fixture", &body),
            Err(WorkError::Rejected { status: 400, .. })
        ));
    }
    body["workflow_options_version"] = json!(1);
    body["unknown"] = json!(true);
    assert!(decode(WorkDestination::Catalog, "fixture", &body).is_err());
}

fn summary() -> TaskSummary {
    TaskSummary {
        task_id: Uuid::from_u128(7),
        correlation_id: Uuid::from_u128(8),
        project_alias: "homelab".to_string(),
        base_revision: "a".repeat(40),
        mode: "plan".to_string(),
        agent_profile: "codex-author".to_string(),
        recipe_digest: "b".repeat(64),
        status: "queued".to_string(),
        revision: 1,
        created_at: "2026-11-27T00:00:00Z".to_string(),
        title: None,
        task_kind: "feature".to_string(),
        defect: None,
        filed_defects: Vec::new(),
        workflow_required: None,
        workflow_phase: None,
        updated_at: None,
        workflow_enabled: None,
        delivery: None,
        retry_event: None,
    }
}

#[test]
fn list_activity_fields_do_not_leak_into_detail_summary() {
    let mut item = summary();
    item.updated_at = Some("2026-11-28T00:00:00Z".into());
    item.workflow_enabled = Some(false);
    item.delivery = Some(json!({"state":"queued"}));
    item.retry_event = Some(json!({"remaining":2}));
    let listed = list_summary_dict(&item);
    assert!(listed["workflow_phase"].is_null());
    assert!(listed.get("workflow_phase").is_some());
    assert!(summary_dict(&item).get("workflow_phase").is_none());
    assert_eq!(
        listed["updated_at"],
        item.updated_at.as_ref().unwrap().as_str()
    );
    assert_eq!(listed["workflow_enabled"], false);
    assert_eq!(listed["delivery"], item.delivery.as_ref().unwrap().clone());
    assert_eq!(
        listed["retry_event"],
        item.retry_event.as_ref().unwrap().clone()
    );
    for key in ["updated_at", "workflow_enabled", "delivery", "retry_event"] {
        assert!(summary_dict(&item).get(key).is_none());
        assert!(list_summary_dict(&summary()).get(key).is_none());
    }
}

#[test]
fn durable_receipt_projection_preserves_original_values_and_private_audit() {
    let mut outcome = ControlOutcome {
        receipt_id: Uuid::new_v4(),
        task: summary(),
        replayed: true,
        recorded_receipt: None,
    };
    outcome.task.status = "completed".into();
    outcome.task.revision = 8;
    let receipt = json!({"project_alias":"homelab","task_id":outcome.task.task_id.to_string(),"base_revision":1,"revision":2,"status":"queued","recipe_digest":"b".repeat(64),"review_id":Uuid::new_v4().to_string(),"actor":{"kind":"operator","id":"private"},"source_proof":{"private":"retained"}});
    outcome.recorded_receipt = Some(receipt.clone());
    let projected = receipt_dict(&outcome, 1, true).unwrap();
    assert_eq!(projected["revision"], 2);
    assert_eq!(projected["status"], "queued");
    for private in ["actor", "source_proof", "review_id"] {
        assert!(projected.get(private).is_none());
    }
    let reviewed = receipt_with_extras(&outcome, 1, &["review_id"]).unwrap();
    assert_eq!(reviewed["review_id"], receipt["review_id"]);
    for key in [
        "task_id",
        "project_alias",
        "base_revision",
        "revision",
        "status",
        "recipe_digest",
    ] {
        let mut altered = receipt.clone();
        altered[key] = json!("invalid-bound-field");
        outcome.recorded_receipt = Some(altered);
        assert!(receipt_dict(&outcome, 1, true).is_err(), "{key}");
    }
}

#[test]
fn recorded_decision_keeps_original_mode_http_status_and_required_identity() {
    let task = summary();
    let id = Uuid::new_v4();
    let mut outcome = ControlOutcome {
        receipt_id: Uuid::new_v4(),
        task: task.clone(),
        replayed: true,
        recorded_receipt: Some(
            json!({"project_alias":task.project_alias,"task_id":task.task_id.to_string(),"base_revision":1,"revision":2,"status":"queued","mode":"implement","review_id":id.to_string()}),
        ),
    };
    outcome.task.status = "cancelled".into();
    outcome.task.mode = "plan".into();
    let plan = WorkPlanDecide {
        project_alias: "homelab".into(),
        task_id: task.task_id,
        expected_revision: 1,
        plan_attempt_id: Uuid::new_v4(),
        plan_sha256: "a".repeat(64),
        decision: "resume".into(),
        agent_profile: "grok-primary".into(),
        idempotency_key: "recorded".into(),
        note: String::new(),
        auto_repair: false,
    };
    let (status, response) = respond_plan("fixture", &plan, &outcome).unwrap();
    assert_eq!(status, 202);
    assert_eq!(response["event"]["mode"], "implement");
    assert_eq!(response["event"]["status"], "queued");
    outcome.recorded_receipt.as_mut().unwrap()["mode"] = json!("unknown-mode");
    assert!(respond_plan("fixture", &plan, &outcome).is_err());
    let review = WorkReviewDecide {
        project_alias: "homelab".into(),
        task_id: task.task_id,
        expected_revision: 1,
        idempotency_key: "recorded".into(),
        note: String::new(),
        review_id: id,
        decision: "approve".into(),
        agent_profile: "grok-primary".into(),
        findings: json!([]),
        verified_finding_ids: Vec::new(),
    };
    assert_eq!(
        respond_review("fixture", &review, &outcome).unwrap().1["event"]["review_id"],
        id.to_string()
    );
    outcome
        .recorded_receipt
        .as_mut()
        .unwrap()
        .as_object_mut()
        .unwrap()
        .remove("review_id");
    assert!(respond_review("fixture", &review, &outcome).is_err());
}

struct StubPorts;

impl WorkReadPort for StubPorts {
    fn get(
        &self,
        _project_alias: &str,
        _task_id: Uuid,
    ) -> Result<crate::work_types::TaskView, WorkError> {
        Ok(crate::work_types::TaskView {
            summary: summary(),
            projection: json!({"delivery": {"state": "queued"}, "progress": 3}),
        })
    }
    fn list_tasks(
        &self,
        _project_alias: &str,
        _status_filter: Option<&str>,
        _limit: i64,
        _cursor_task_id: Option<Uuid>,
        _delivery_visible: bool,
        _task_kind_filter: Option<&str>,
    ) -> Result<TaskPage, WorkError> {
        Ok(TaskPage {
            items: vec![summary()],
            next_cursor: None,
            scope_counts: None,
        })
    }
    fn events(
        &self,
        _project_alias: &str,
        _task_id: Uuid,
        _after_sequence: i64,
        _limit: i64,
    ) -> Result<EventPage, WorkError> {
        Err(WorkError::store("stub"))
    }
    fn result(
        &self,
        _project_alias: &str,
        _task_id: Uuid,
        _attempt_id: Uuid,
        _cursor: Option<&str>,
        _limit_bytes: i64,
    ) -> Result<ResultChunk, WorkError> {
        Err(WorkError::store("stub"))
    }
    fn cicd_stage_log(
        &self,
        _project_alias: &str,
        _task_id: Uuid,
        _correlation_id: Uuid,
        _action_id: Uuid,
        _stage_id: &str,
        _view: &str,
        _cursor_token: Option<&str>,
        _delivery_enabled: bool,
    ) -> Result<crate::work_types::StageLogView, WorkError> {
        Err(WorkError::store("stub"))
    }
}

impl WorkAdmissionPort for StubPorts {
    fn submit(&self, _request: &SubmitRequest) -> Result<ControlOutcome, WorkError> {
        Ok(ControlOutcome {
            receipt_id: Uuid::from_u128(9),
            task: summary(),
            replayed: false,
            recorded_receipt: None,
        })
    }
    fn cancel(&self, _request: &CancelRequest) -> Result<ControlOutcome, WorkError> {
        Err(WorkError::store("stub"))
    }
    fn accept(&self, _request: &AcceptRequest) -> Result<ControlOutcome, WorkError> {
        Err(WorkError::store("stub"))
    }
    fn resume(&self, _request: &ResumeRequest) -> Result<ControlOutcome, WorkError> {
        Err(WorkError::store("stub"))
    }
    fn policy_identity(
        &self,
        _project_alias: &str,
        _kind: &str,
        _snapshot: &Value,
    ) -> Result<PolicyIdentity, WorkError> {
        Err(WorkError::store("stub"))
    }
    fn policy_drifted(&self, _workflow_id: Uuid, _snapshot: &Value) -> Result<bool, WorkError> {
        Err(WorkError::store("stub"))
    }
}

impl WorkDecisionPort for StubPorts {
    fn plan_decide(&self, _request: &PlanDecideRequest) -> Result<ControlOutcome, WorkError> {
        Err(WorkError::store("stub"))
    }
    fn review_decide(&self, _request: &ReviewDecideRequest) -> Result<ControlOutcome, WorkError> {
        Err(WorkError::store("stub"))
    }
    fn handoff_author(
        &self,
        _request: &HandoffRequest,
        _authority: &HandoffAuthority,
    ) -> Result<ControlOutcome, WorkError> {
        Err(WorkError::store("stub"))
    }
    fn repair(&self, _request: &RepairRequest) -> Result<ControlOutcome, WorkError> {
        Err(WorkError::store("stub"))
    }
    fn publication_retry(
        &self,
        _request: &PublicationRetryRequest,
    ) -> Result<ControlOutcome, WorkError> {
        Err(WorkError::store("stub"))
    }
    fn approve_external_plan_override(
        &self,
        _request: &ExternalOverrideRequest,
    ) -> Result<ControlOutcome, WorkError> {
        Err(WorkError::store("stub"))
    }
    fn recover_external_review_infrastructure(
        &self,
        _request: &ExternalRecoveryRequest,
    ) -> Result<ControlOutcome, WorkError> {
        Err(WorkError::store("stub"))
    }
}

struct StubCatalog;

impl WorkCatalogPort for StubCatalog {
    fn catalog(&self, _config: &WorkApiConfig) -> Result<Value, WorkError> {
        Ok(json!({"projects": [], "profiles": []}))
    }
}

fn service() -> WorkApiService {
    let config = parse_work_config(&json!({
        "owner": "forge-owner",
        "allowed_projects": ["homelab"],
        "allowed_modes": ["plan", "review", "implement"],
        "profiles": {
            "codex-author": {
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": "forge-coding-v10",
            },
        },
    }))
    .expect("config");
    let stub = Arc::new(StubPorts);
    WorkApiService::new(
        config,
        stub.clone(),
        stub.clone(),
        stub,
        Arc::new(StubCatalog),
        WorkCatalog::new(vec![]),
        None,
        None,
        Arc::new(NoPolicyIdentity),
    )
    .expect("service")
}

fn headers(destination: &str) -> Vec<(String, String)> {
    vec![
        ("Forge-Envelope-Version".to_string(), "1".to_string()),
        ("Forge-Contract-Version".to_string(), "1".to_string()),
        ("Forge-Destination".to_string(), destination.to_string()),
        ("Forge-Request-Id".to_string(), "req-1".to_string()),
    ]
}

#[test]
fn destination_parses_and_validates_extensions() {
    let (route, versions) = destination(&headers("ide.work.submit")).expect("route");
    assert_eq!(route, WorkDestination::Submit);
    assert_eq!(versions, ExtensionVersions::default());
    assert!(handles(&headers("ide.work.get")));
    assert!(!handles(&headers("ide.jenkins.emit")));

    let mut bad = headers("ide.work.submit");
    bad.push(("Forge-Delivery-Version".to_string(), "2".to_string()));
    assert!(destination(&bad).is_err());
    let mut good = headers("ide.work.submit");
    good.push(("Forge-Delivery-Version".to_string(), "1".to_string()));
    let (_, versions) = destination(&good).expect("route");
    assert_eq!(versions.delivery, Some(1));

    let name = "Forge-Defect-Metadata-Version".to_string();
    good.push((name.clone(), "1".to_string()));
    assert_eq!(destination(&good).unwrap().1.defect_metadata, Some(1));
    good.push((name.clone(), "1".to_string()));
    assert!(destination(&good).is_err());
    let mut unknown = headers("ide.work.get");
    unknown.push((name, "2".to_string()));
    assert!(destination(&unknown).is_err());

    let mut extra = headers("ide.work.submit");
    extra.push(("Forge-Other".to_string(), "1".to_string()));
    assert!(destination(&extra).is_err());
    assert!(matches!(
        destination(&headers("ide.work.bogus")),
        Err(WorkError::Rejected { status: 404, .. })
    ));
}

#[test]
fn raw_list_accepts_explicit_null_filters_from_older_clients() {
    let list = decode_body(
        "work_list",
        json!({"status_filter":null,"task_kind_filter":null}),
    );
    assert!(matches!(
        decode(WorkDestination::List, "req-1", &list),
        Ok(WorkCommand::List {
            status_filter: None,
            task_kind_filter: None,
            ..
        })
    ));
}

fn submit_body() -> Value {
    json!({
        "kind": "work_submit",
        "request_id": "req-1",
        "project_alias": "homelab",
        "base_revision": "a".repeat(40),
        "mode": "plan",
        "agent_profile": "codex-author",
        "prompt": "do it",
        "acceptance_criteria": "done",
        "idempotency_key": "key-1",
    })
}

#[test]
fn decode_submit_is_strict() {
    let command = decode(WorkDestination::Submit, "req-1", &submit_body()).expect("decode");
    assert!(matches!(command, WorkCommand::Submit(_)));
    let mut extra = submit_body();
    extra
        .as_object_mut()
        .unwrap()
        .insert("surprise".to_string(), json!(1));
    assert!(decode(WorkDestination::Submit, "req-1", &extra).is_err());
    let mut short = submit_body();
    short
        .as_object_mut()
        .unwrap()
        .insert("base_revision".to_string(), json!("abc"));
    assert!(decode(WorkDestination::Submit, "req-1", &short).is_err());
    assert!(decode(WorkDestination::Submit, "req-2", &submit_body()).is_err());
    let mut bad_bool = submit_body();
    bad_bool
        .as_object_mut()
        .unwrap()
        .insert("auto_repair".to_string(), json!(1));
    assert!(decode(WorkDestination::Submit, "req-1", &bad_bool).is_err());
}

#[test]
fn decode_review_decide_requires_note() {
    let body = json!({
        "kind": "work_review_decide",
        "request_id": "req-1",
        "project_alias": "homelab",
        "task_id": "00000000-0000-0000-0000-000000000007",
        "expected_revision": 3,
        "idempotency_key": "key-1",
        "review_id": "00000000-0000-0000-0000-000000000009",
        "decision": "approve",
        "agent_profile": "codex-author",
    });
    assert!(decode(WorkDestination::ReviewDecide, "req-1", &body).is_err());
    let mut with_note = body.clone();
    with_note
        .as_object_mut()
        .unwrap()
        .insert("note".to_string(), json!(""));
    let command = decode(WorkDestination::ReviewDecide, "req-1", &with_note).expect("decode");
    match command {
        WorkCommand::ReviewDecide(command) => {
            assert_eq!(command.findings, json!([]));
            assert!(command.verified_finding_ids.is_empty());
        }
        _ => panic!("wrong command"),
    }
}

#[test]
fn failed_maps_codes_and_reasons() {
    let (status, body) = failed(
        Some("req-1"),
        &rejected_reason(409, "result_mismatch", "policy_stale"),
    );
    assert_eq!(status, 409);
    assert_eq!(body["event"]["kind"], "work_failed");
    assert_eq!(body["event"]["code"], "result_mismatch");
    assert_eq!(body["event"]["reason"], "policy_stale");

    let (status, body) = failed(
        Some("req-1"),
        &rejected_reason(403, "denied", "mode_not_granted"),
    );
    assert_eq!(status, 403);
    assert_eq!(body["event"]["code"], "denied");
    assert_eq!(body["event"]["reason"], "mode_not_granted");

    let (status, body) = failed(Some("req-1"), &WorkError::rejected(403, "denied"));
    assert_eq!(status, 403);
    assert!(body["event"].get("reason").is_none());

    let (status, body) = failed(Some("req-1"), &WorkError::not_found("task"));
    assert_eq!(status, 404);
    assert_eq!(body["event"]["code"], "not_found");

    let (status, body) = failed(None, &WorkError::rejected(400, "invalid_request"));
    assert_eq!(status, 400);
    assert_eq!(body, json!({"error": "invalid_request"}));
}

#[test]
fn existing_and_new_portals_negotiate_defects_on_success_and_failure() {
    let opened = json!({"event":{"kind":"work_opened","task":{"title":"T","task_kind":"defect","defect":{},"filed_defects":[]}}});
    assert_eq!(
        defect_metadata_response((200, opened.clone()), Some(1)).1,
        opened
    );
    assert_eq!(
        defect_metadata_response((200, opened), None).1["event"]["task"],
        json!({"title":"T"})
    );
    let listed =
        json!({"event":{"kind":"work_listed","tasks":[{"title":"T","task_kind":"feature"}]}});
    assert_eq!(
        defect_metadata_response((200, listed), None).1["event"]["tasks"],
        json!([{"title":"T"}])
    );
    for (reason, present) in [("defect.task_kind_filter", false), ("workflow.stale", true)] {
        let failed = json!({"event":{"kind":"work_failed","reason":reason}});
        assert_eq!(
            defect_metadata_response((400, failed.clone()), Some(1)).1,
            failed
        );
        assert_eq!(
            defect_metadata_response((400, failed), None).1["event"]
                .get("reason")
                .is_some(),
            present
        );
    }
}
#[test]
fn wrappers_strip_unnegotiated_projections() {
    let listed = (
        200,
        envelope(
            "work_listed",
            "req-1",
            json!({"tasks": [{"task_id": "t", "delivery": {"x": 1}}]}),
        ),
    );
    let (_, stripped) = delivery_response(listed.clone(), None);
    assert!(stripped["event"]["tasks"][0].get("delivery").is_none());
    let (_, kept) = delivery_response(listed, Some(1));
    assert!(kept["event"]["tasks"][0].get("delivery").is_some());

    let events = (
        200,
        envelope(
            "work_events",
            "req-1",
            json!({"events": [{"sequence": 1, "attribution": {"a": 1}, "payload": {"retry_event": {"r": 1}}}]}),
        ),
    );
    let (_, stripped) = retry_events_response(events.clone(), None);
    assert!(stripped["event"]["events"][0]["payload"]
        .get("retry_event")
        .is_none());
    let (_, stripped) = event_attribution_response(events, None);
    assert!(stripped["event"]["events"][0].get("attribution").is_none());
}

#[test]
fn submit_dispatches_and_projects_the_receipt() {
    let service = service();
    let command = decode(WorkDestination::Submit, "req-1", &submit_body()).expect("decode");
    let (status, body) = service
        .dispatch(WorkDestination::Submit, "req-1", command, None)
        .expect("dispatch");
    assert_eq!(status, 202);
    assert_eq!(body["event"]["kind"], "work_submitted");
    assert_eq!(body["event"]["status"], "queued");
    assert_eq!(body["event"]["recipe_digest"], "b".repeat(64));
    assert!(body["event"].get("actor").is_none());
}

#[test]
fn submit_grants_fail_before_the_store() {
    let service = service();
    let mut body = submit_body();
    body.as_object_mut()
        .unwrap()
        .insert("project_alias".to_string(), json!("other"));
    // "other" is a valid identifier but not an allowed project.
    let command = decode(WorkDestination::Submit, "req-1", &body).expect("decode");
    let error = service
        .dispatch(WorkDestination::Submit, "req-1", command, None)
        .expect_err("grant");
    let (status, failure) = failed(Some("req-1"), &error);
    assert_eq!(status, 403);
    assert_eq!(failure["event"]["code"], "denied");
    assert!(failure["event"].get("reason").is_none());
}

#[test]
fn get_merges_the_projection() {
    let service = service();
    let body = json!({
        "kind": "work_get",
        "request_id": "req-1",
        "project_alias": "homelab",
        "task_id": "00000000-0000-0000-0000-000000000007",
    });
    let command = decode(WorkDestination::Get, "req-1", &body).expect("decode");
    let (status, body) = service
        .dispatch(WorkDestination::Get, "req-1", command, None)
        .expect("dispatch");
    assert_eq!(status, 200);
    assert_eq!(body["event"]["kind"], "work_opened");
    assert_eq!(body["event"]["task"]["progress"], 3);
    assert_eq!(body["event"]["task"]["status"], "queued");
}

fn decode_body(kind: &str, extra: Value) -> Value {
    let mut map = json!({
        "kind": kind,
        "request_id": "req-1",
        "project_alias": "homelab",
    });
    map.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    map
}

fn invalid() -> WorkError {
    WorkError::rejected(400, "invalid_request")
}

#[test]
fn decode_get_requires_a_task_id() {
    let task_id = Uuid::from_u128(77);
    let decoded = decode(
        WorkDestination::Get,
        "req-1",
        &decode_body("work_get", json!({"task_id": task_id.to_string()})),
    )
    .expect("get");
    match decoded {
        WorkCommand::Get {
            project_alias,
            task_id: got,
        } => {
            assert_eq!(project_alias, "homelab");
            assert_eq!(got, task_id);
        }
        other => panic!("decoded {other:?}"),
    }
    // Missing task_id, an unknown key, a malformed UUID and a
    // correlation mismatch are all invalid.
    assert_eq!(
        decode(
            WorkDestination::Get,
            "req-1",
            &decode_body("work_get", json!({}))
        )
        .err(),
        Some(invalid())
    );
    assert_eq!(
        decode(
            WorkDestination::Get,
            "req-1",
            &decode_body(
                "work_get",
                json!({"task_id": task_id.to_string(), "surprise": 1}),
            ),
        )
        .err(),
        Some(invalid())
    );
    assert_eq!(
        decode(
            WorkDestination::Get,
            "req-1",
            &decode_body("work_get", json!({"task_id": "not-a-uuid"})),
        )
        .err(),
        Some(invalid())
    );
    assert_eq!(
        decode(
            WorkDestination::Get,
            "req-2",
            &decode_body("work_get", json!({"task_id": task_id.to_string()})),
        )
        .err(),
        Some(invalid())
    );
}

#[test]
fn decode_list_defaults_and_bounds() {
    let decoded = decode(
        WorkDestination::List,
        "req-1",
        &decode_body("work_list", json!({})),
    )
    .expect("list");
    match decoded {
        WorkCommand::List {
            project_alias,
            status_filter,
            limit,
            cursor,
            task_kind_filter,
        } => {
            assert_eq!(project_alias, "homelab");
            assert_eq!(status_filter, None);
            assert_eq!(limit, 20);
            assert_eq!(cursor, None);
            assert_eq!(task_kind_filter, None);
        }
        other => panic!("decoded {other:?}"),
    }
    assert_eq!(
        decode(
            WorkDestination::List,
            "req-1",
            &decode_body("work_list", json!({"status_filter": "bogus"})),
        )
        .err(),
        Some(invalid())
    );
    assert_eq!(
        decode(
            WorkDestination::List,
            "req-1",
            &decode_body("work_list", json!({"limit": 0})),
        )
        .err(),
        Some(invalid())
    );
    assert_eq!(
        decode(
            WorkDestination::List,
            "req-1",
            &decode_body("work_list", json!({"limit": 51})),
        )
        .err(),
        Some(invalid())
    );
    let decoded = decode(
        WorkDestination::List,
        "req-1",
        &decode_body("work_list", json!({"task_kind_filter": "defect"})),
    )
    .expect("defect list");
    assert!(matches!(
        decoded,
        WorkCommand::List {
            task_kind_filter: Some(ref filter),
            ..
        } if filter == "defect"
    ));
    assert_eq!(
        decode(
            WorkDestination::List,
            "req-1",
            &decode_body("work_list", json!({"task_kind_filter": "other"})),
        )
        .err(),
        Some(WorkError::rejected(
            400,
            "invalid_request:defect.task_kind_filter"
        ))
    );
}

#[test]
fn decode_events_defaults_and_bounds() {
    let task_id = Uuid::from_u128(78);
    let decoded = decode(
        WorkDestination::Events,
        "req-1",
        &decode_body("work_events", json!({"task_id": task_id.to_string()})),
    )
    .expect("events");
    match decoded {
        WorkCommand::Events {
            project_alias,
            task_id: got,
            after_sequence,
            limit,
        } => {
            assert_eq!(project_alias, "homelab");
            assert_eq!(got, task_id);
            assert_eq!(after_sequence, 0);
            assert_eq!(limit, 50);
        }
        other => panic!("decoded {other:?}"),
    }
    assert_eq!(
        decode(
            WorkDestination::Events,
            "req-1",
            &decode_body(
                "work_events",
                json!({"task_id": task_id.to_string(), "limit": 101}),
            ),
        )
        .err(),
        Some(invalid())
    );
    assert_eq!(
        decode(
            WorkDestination::Events,
            "req-1",
            &decode_body(
                "work_events",
                json!({"task_id": task_id.to_string(), "after_sequence": -1}),
            ),
        )
        .err(),
        Some(invalid())
    );
}

#[test]
fn decode_cancel_requires_the_full_key_set() {
    let task_id = Uuid::from_u128(79);
    let full = json!({
        "task_id": task_id.to_string(),
        "expected_revision": 3,
        "idempotency_key": "cancel-1",
    });
    let decoded = decode(
        WorkDestination::Cancel,
        "req-1",
        &decode_body("work_cancel", full.clone()),
    )
    .expect("cancel");
    match decoded {
        WorkCommand::Cancel(command) => {
            assert_eq!(command.task_id, task_id);
            assert_eq!(command.expected_revision, 3);
            assert_eq!(command.idempotency_key, "cancel-1");
        }
        other => panic!("decoded {other:?}"),
    }
    let mut missing = full.clone();
    missing.as_object_mut().unwrap().remove("idempotency_key");
    assert_eq!(
        decode(
            WorkDestination::Cancel,
            "req-1",
            &decode_body("work_cancel", missing),
        )
        .err(),
        Some(invalid())
    );
}

#[test]
fn decode_accept_defaults_the_review_note() {
    let task_id = Uuid::from_u128(80);
    let decoded = decode(
        WorkDestination::Accept,
        "req-1",
        &decode_body(
            "work_accept",
            json!({
                "task_id": task_id.to_string(),
                "expected_revision": 2,
                "idempotency_key": "accept-1",
            }),
        ),
    )
    .expect("accept");
    match decoded {
        WorkCommand::Accept(command) => {
            assert_eq!(command.task_id, task_id);
            assert_eq!(command.review_note, "");
        }
        other => panic!("decoded {other:?}"),
    }
}

#[test]
fn decode_resume_requires_agent_and_receipt() {
    let task_id = Uuid::from_u128(81);
    let receipt_id = Uuid::from_u128(82);
    let full = json!({
        "task_id": task_id.to_string(),
        "expected_revision": 4,
        "idempotency_key": "resume-1",
        "agent_profile": "agy-author",
        "reconciliation_receipt_id": receipt_id.to_string(),
    });
    let decoded = decode(
        WorkDestination::Resume,
        "req-1",
        &decode_body("work_resume", full.clone()),
    )
    .expect("resume");
    match decoded {
        WorkCommand::Resume(command) => {
            assert_eq!(command.agent_profile, "agy-author");
            assert_eq!(command.reconciliation_receipt_id, receipt_id);
            assert_eq!(command.note, "");
        }
        other => panic!("decoded {other:?}"),
    }
    let mut missing = full.clone();
    missing.as_object_mut().unwrap().remove("agent_profile");
    assert_eq!(
        decode(
            WorkDestination::Resume,
            "req-1",
            &decode_body("work_resume", missing),
        )
        .err(),
        Some(invalid())
    );
}

#[test]
fn decode_result_bounds_the_page_size() {
    let task_id = Uuid::from_u128(83);
    let attempt_id = Uuid::from_u128(84);
    let base = json!({
        "task_id": task_id.to_string(),
        "attempt_id": attempt_id.to_string(),
    });
    let decoded = decode(
        WorkDestination::Result,
        "req-1",
        &decode_body("work_result", base.clone()),
    )
    .expect("result");
    assert!(matches!(
        decoded,
        WorkCommand::Result {
            limit_bytes: 16384,
            cursor: None,
            ..
        }
    ));
    let mut too_small = base.clone();
    too_small["limit_bytes"] = json!(3);
    assert_eq!(
        decode(
            WorkDestination::Result,
            "req-1",
            &decode_body("work_result", too_small),
        )
        .err(),
        Some(invalid())
    );
    let mut too_big = base.clone();
    too_big["limit_bytes"] = json!(16385);
    assert_eq!(
        decode(
            WorkDestination::Result,
            "req-1",
            &decode_body("work_result", too_big),
        )
        .err(),
        Some(invalid())
    );
    // The attempt id is required alongside the task id.
    let mut no_attempt = base.clone();
    no_attempt.as_object_mut().unwrap().remove("attempt_id");
    assert_eq!(
        decode(
            WorkDestination::Result,
            "req-1",
            &decode_body("work_result", no_attempt),
        )
        .err(),
        Some(invalid())
    );
}
