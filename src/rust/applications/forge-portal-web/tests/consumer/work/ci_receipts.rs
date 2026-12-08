//! Authenticated portal reading real Work envelopes over its configured native runner connection.
//! The scripted peer owns only the independent runner's HTTP response.
use super::*;
use forge_scene::bdd::{ensure, verify_scenarios, Steps};

#[path = "ci_receipt_reader.rs"]
mod reader;

const ACTION: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const LABEL: &str = "Workspace line coverage (85 of 100 lines)";
const DETAIL: &str = "Workspace line coverage must exceed 85%.";
const FEATURE: &str = include_str!(
    "../../../../../authoring/forge-scene/features/forge_edge_portal_ci_receipts.feature"
);

#[derive(Default)]
struct World {
    files: Option<Files>,
    host: Option<Host>,
    peer: Option<TcpListener>,
    view: Option<forge_portal_web::view::ViewModel>,
    refused: Vec<(u16, Value)>,
}

fn payload() -> Value {
    let mut reply = opened();
    reply["event"]["task"]["correlation_cicd"] = json!({"correlation_id":OTHER,"runs":[{
        "run_id":ACTION,"action_id":ACTION,"job_name":"forge-native-verify","build_number":17,
        "pipeline_scope":"branch","commit_sha":"a".repeat(40),"branch_name":"feature/codex",
        "phase":"complete","availability":"available","status":"failed",
        "stages":[{"stage_id":"workspace-line-coverage","label":LABEL,"status":"failed","error_count":1,"error_excerpt":DETAIL}]
    }]});
    reply
}

fn configured_portal(w: &mut World, _: &[String]) -> Result<(), String> {
    let files = Files::new();
    let peer = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    w.host = Some(configured(&files, &peer));
    w.files = Some(files);
    w.peer = Some(peer);
    Ok(())
}

fn inspect_run(w: &mut World, _: &[String]) -> Result<(), String> {
    let host = w.host.as_ref().unwrap();
    let peer = w.peer.take().unwrap();
    let get = task_request("work_get");
    let refused = exchange(host, post(host, "ide.work.get", get.clone(), ""));
    ensure(
        refused.starts_with("HTTP/1.1 401 "),
        "unauthenticated read was admitted",
    )?;
    no_calls(&peer);
    let (auth, view) = reader::inspect(host, &peer)?;
    w.view = Some(view);
    let mut foreign = payload();
    foreign["event"]["task"]["correlation_cicd"]["correlation_id"] = json!(ACTION);
    let mut oversized = payload();
    oversized["event"]["task"]["correlation_cicd"]["runs"][0]["stages"][0]["error_excerpt"] =
        json!("x".repeat(4097));
    let worker = backend(peer, vec![(200, foreign), (200, oversized)]);
    for _ in 0..2 {
        let (status, body, _) = reader::send(host, "ide.work.get", get.clone(), &auth);
        w.refused.push((status, body));
    }
    let calls = worker.join().map_err(|_| "runner peer failed")?;
    ensure(
        calls.len() == 2
            && calls
                .iter()
                .all(|c| c["task_id"] == TASK && c["project_alias"] == PROJECT),
        "read escaped task or project scope",
    )
}

fn visible_evidence(w: &mut World, _: &[String]) -> Result<(), String> {
    let view = w.view.as_ref().ok_or("missing reader")?;
    let diagram = view
        .flow_diagrams
        .iter()
        .find(|d| d.id == "agents-cicd-stages-diagram")
        .ok_or("missing stage diagram")?;
    ensure(
        diagram.nodes.iter().any(|node| {
            node.selected
                && node.label == LABEL
                && node.state == forge_portal_web::view::FlowStageState::Error
        }),
        "selected failed stage did not display the protected counts",
    )?;
    ensure(
        view.texts
            .iter()
            .any(|text| text.id == "agents-cicd-log-content" && text.text == DETAIL),
        "reader lost the bounded verifier reason",
    )?;
    ensure(
        w.refused.len() == 2
            && w.refused
                .iter()
                .all(|(status, body)| *status == 503 && body == &failure("unavailable")),
        "foreign or oversized evidence reached the browser",
    )
}

#[test]
fn authenticated_ci_read_rejects_foreign_correlation_and_unbounded_failure() {
    let steps=Steps::<World>::new()
        .given("Forge Portal can read protected CI receipts and lifecycle records by correlation identity", configured_portal)
        .when("an authenticated operator inspects a branch or main verification run",inspect_run)
        .then("the portal displays the authoritative stage outcomes, coverage metrics, and bounded failure details",visible_evidence);
    let report = verify_scenarios(
        FEATURE,
        &steps,
        &["Operator opens correlated CI view from immutable verifier receipts"],
    )
    .unwrap();
    assert_eq!(report.scenarios, 1);
}
