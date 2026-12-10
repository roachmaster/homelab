//! The actual MCP and runner HTTP listeners collaborate. Only the PostgreSQL wire and
//! the one lost HTTP reply are substituted. The corresponding PG16 cases verify the SQL itself.
use super::fixture::{call, connect, work_config, Connected};
use forge_postgres::{
    boot::DatabaseSessionFactory,
    io_client::control_fixture::{ControlDatabase, TASK},
    runner_composition::create_work_service_with,
    PgConfig,
};
use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use serde_json::{json, Value};
use std::{fs, path::PathBuf, sync::Arc};

struct Fixture {
    http: Connected,
    db: ControlDatabase,
    dir: PathBuf,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}
#[derive(Default)]
struct World {
    fixture: Option<Fixture>,
    replies: Vec<Value>,
}
impl World {
    fn start(&mut self, revision: i64, lose_first_of: Option<usize>) -> Result<(), String> {
        let work = work_config();
        let dir = std::env::temp_dir().join(format!(
            "forge-mcp-control-{}",
            forge_mcp::db::auth::generate_token().0
        ));
        fs::create_dir(&dir).map_err(|e| e.to_string())?;
        let db = ControlDatabase::at_revision(revision);
        let mut pg = PgConfig::new(&work.owner);
        pg.host = dir.to_string_lossy().into_owned();
        pg.user = "forge_agent".into();
        let sessions = DatabaseSessionFactory::with_transport(pg.clone(), Arc::new(db.clone()));
        let runner = create_work_service_with(&work, sessions).map_err(|e| e.to_string())?;
        let drive_packets = Arc::new(
            forge_work::drive_packet::DrivePacketService::new(
                work.owner.clone(),
                std::collections::BTreeSet::from(["homelab".to_string()]),
                forge_work::kernel::MemoryKernelStore::new(
                    work.owner.clone(),
                    forge_work::kernel::VisibilityBoundary::External,
                ),
            )
            .map_err(|e| e.to_string())?,
        );
        let http = connect(&dir, pg, runner.service, drive_packets, lose_first_of);
        self.fixture = Some(Fixture { http, db, dir });
        Ok(())
    }
    fn invoke(&mut self, name: &str, args: Value, granted: bool) {
        let f = self.fixture.as_ref().unwrap();
        let token = if granted {
            &f.http.token
        } else {
            &f.http.reader_token
        };
        self.replies.push(call(&f.http.app, token, name, args));
    }
}
fn has_error(v: &Value, msg: &str) -> bool {
    v["isError"] == true
        && v["content"][0]["text"]
            .as_str()
            .is_some_and(|s| s.contains(msg))
}
fn retry_cancel(w: &mut World, _: &[String]) -> Result<(), String> {
    let args = json!({"project_alias":"homelab","task_id":TASK,"expected_revision":1,"idempotency_key":"same-key"});
    w.invoke("forge.work_cancel", args.clone(), true);
    let committed = w.fixture.as_ref().unwrap().db.projection();
    ensure(
        committed.revision == 2 && committed.events == 1 && committed.commits == 1,
        "first response was lost before a committed cancellation",
    )?;
    w.invoke("forge.work_cancel", args, true);
    w.fixture
        .as_mut()
        .unwrap()
        .http
        .lost_reply
        .take()
        .unwrap()
        .join()
        .map_err(|_| "reply-loss transport failed".to_owned())?;
    Ok(())
}
fn check_cancel(w: &mut World, _: &[String]) -> Result<(), String> {
    let state = w.fixture.as_ref().unwrap().db.projection();
    let key = state
        .receipt_key
        .as_deref()
        .ok_or("missing committed key")?;
    ensure(
        has_error(&w.replies[0], "Retry with the same idempotency key")
            && w.replies[1]["isError"] == false
            && w.replies[1]["structuredContent"]["status"] == "cancelled"
            && w.replies[1]["structuredContent"]["task_id"] == json!(TASK)
            && w.replies[1]["structuredContent"]["revision"] == 2,
        format!("incorrect cancellation response: {:?}", w.replies),
    )?;
    let f = w.fixture.as_ref().unwrap();
    let encoded = json!([
        "forge-mcp-control-v1",
        f.http.subject,
        "forge.work_cancel",
        "same-key"
    ]);
    let expected_key = forge_mcp::db::util::sha256_hex(encoded.to_string().as_bytes());
    ensure(
        state.cancellation_calls == [key, key]
            && key == expected_key
            && state.events == 1
            && state.revision == 2
            && state.commits == 2
            && state.rollbacks == 0,
        "replay changed the scoped identity or issued a second transition",
    )
}
fn stale_decision(w: &mut World, _: &[String]) -> Result<(), String> {
    let args = json!({"project_alias":"homelab","task_id":TASK,"approve":true,"agent_profile":"grok-primary",
        "plan_attempt_id":"33333333-3456-4012-8888-000000000001","plan_sha256":"a".repeat(64),
        "expected_revision":1,"idempotency_key":"stale-plan"});
    w.invoke("forge.decide", args.clone(), false);
    let denied = w.fixture.as_ref().unwrap().db.projection();
    ensure(
        denied.commits == 0 && denied.rollbacks == 0,
        "ungranted request opened a control transaction",
    )?;
    w.invoke("forge.decide", args, true);
    Ok(())
}
fn check_decision(w: &mut World, _: &[String]) -> Result<(), String> {
    let state = w.fixture.as_ref().unwrap().db.projection();
    ensure(
        (has_error(&w.replies[0], "not granted") || has_error(&w.replies[0], "unknown tool"))
            && has_error(&w.replies[1], "conflicts with the current revision")
            && state.commits == 1
            && state.rollbacks == 1
            && state.revision == 2
            && state.receipt_key.is_none()
            && state.events == 0,
        format!("refusal changed state: {:?}, {:?}", w.replies, state),
    )
}
#[test]
fn scoped_http_controls_reach_the_registered_runner_and_transaction_boundary() {
    let steps=Steps::<World>::new()
        .given("the runner transport can drop the first cancellation response after recording the request",|w,_|w.start(1, Some(2)))
        .when("the granted caller retries task cancellation with the same subject-scoped idempotency key",retry_cancel)
        .then("the retry returns the settled cancellation receipt without recording a duplicate cancel event",check_cancel)
        .given("Forge MCP can check decision grants and forward expected task revisions",|w,_|w.start(2, None))
        .when("a caller without decision authority or with a superseded revision submits a plan verdict",stale_decision)
        .then("MCP reports forbidden or conflict and leaves the active workflow phase intact",check_decision);
    let cases = [
        "An uncertain cancellation receipt can be retried safely under the same caller key",
        "A review decision with a stale revision or missing grant is refused",
    ];
    assert_eq!(
        verify_scenarios(
            include_str!(
                "../../../../../../interfaces/forge-mcp/src/db/features/readonly_sql_and_control_sagas.feature"
            ),
            &steps,
            &cases
        )
        .unwrap()
        .scenarios,
        2
    );
}

#[test]
fn retrying_a_lost_plan_approval_returns_the_saved_decision_and_wakes_the_worker_once() {
    let mut world = World::default();
    world.start(1, Some(3)).unwrap();
    let args = json!({
        "project_alias":"homelab","task_id":TASK,"approve":true,"agent_profile":"grok-primary",
        "plan_attempt_id":forge_postgres::io_client::control_fixture::PLAN_ATTEMPT,
        "plan_sha256":"a".repeat(64),"expected_revision":1,"idempotency_key":"one-verdict"
    });
    world.invoke("forge.decide", args.clone(), true);
    assert!(has_error(
        &world.replies[0],
        "Retry with the same idempotency key"
    ));
    let first = world.fixture.as_ref().unwrap().db.projection();
    assert_eq!(first.decisions.len(), 1);
    assert_eq!(first.events, 1);
    assert_eq!(first.revision, 2);
    let f = world.fixture.as_ref().unwrap();
    let foreign = call(
        &f.http.app,
        &f.http.other_reviewer_token,
        "forge.decide",
        args.clone(),
    );
    assert!(
        has_error(&foreign, "conflicts with the current revision"),
        "{foreign}"
    );
    assert!(foreign.get("structuredContent").is_none());
    world.invoke("forge.decide", args, true);
    world
        .fixture
        .as_mut()
        .unwrap()
        .http
        .lost_reply
        .take()
        .unwrap()
        .join()
        .unwrap();
    let reply = &world.replies[1];
    assert_eq!(reply["isError"], false, "{reply}");
    let receipt = &reply["structuredContent"];
    assert_eq!(receipt["task_id"], json!(TASK));
    assert_eq!(receipt["revision"], 2);
    assert_eq!(receipt["status"], "queued");
    let replay = world.fixture.as_ref().unwrap().db.projection();
    assert_eq!(replay.status, "queued");
    assert_eq!(replay.mode, "implement");
    assert_eq!(replay.revision, 2);
    assert_eq!(replay.events, 1);
    assert_eq!(replay.notifications, ["forge_coding_jobs"]);
    assert_eq!(replay.decisions, first.decisions);
    assert_eq!(
        replay.decision_event.unwrap()["decision_id"],
        json!(first.decisions[0])
    );
    assert_eq!(replay.rollbacks, 1);
}
