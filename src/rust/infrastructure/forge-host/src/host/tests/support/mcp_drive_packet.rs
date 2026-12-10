//! End-to-end PG16 verification of `POST /mcp` (`forge_drive_packet_notify`) ->
//! `RunnerSubmitClient` -> `POST /forge/v1/dispatch` (`drive.packet.notify`) ->
//! single-transaction `PgKernelStore` commit, atomic rollback on outbox failure,
//! and `PgKernelOutbox` relay publication + pruning.

use super::fixture::{call, Harness};
use forge_core::io_client::IoClient;
use forge_mcp::DRIVE_PACKET_NOTIFY_TOOL;
use forge_postgres::pg_fixture::pg16_available;
use forge_postgres::{PgConfig, PgKernelOutbox};
use forge_work::drive_packet::{MAC_DRIVE_INGEST_PROFILE, MAC_DRIVE_INGEST_SUBJECT};
use forge_work::event_delivery::{
    DeliveryError, DeliveryEvent, DeliveryKind, OutboxRelay, PublishReceipt, TASK_STREAM,
};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct SpyPublisher(Arc<Mutex<Vec<DeliveryEvent>>>);

impl IoClient for SpyPublisher {
    type Request = DeliveryEvent;
    type Response = PublishReceipt;
    type Error = DeliveryError;

    fn execute(&self, event: Self::Request) -> Result<Self::Response, Self::Error> {
        let mut guard = self.0.lock().unwrap();
        guard.push(event);
        Ok(PublishReceipt {
            stream: TASK_STREAM.into(),
            sequence: u64::try_from(guard.len()).unwrap(),
        })
    }
}

fn candidate_args(idem: &str) -> Value {
    json!({
        "project_alias": "homelab",
        "packet_kind": "candidate_test",
        "drive_folder_path": "ide/homelab-drive-packet-automation-slice-a",
        "patch_file_name": "forge-drive-packet-automation-slice-a.patch",
        "bundle_file_name": "forge-drive-packet-automation-slice-a-bundle.zip",
        "packet_sha256": "5".repeat(64),
        "base_revision": "ee58a1399edcca5fe5e2625ec973c2f9cab648a4",
        "target_branch": "rc/drive-packet-slice-a",
        "summary": "Verify Slice A MCP-to-runner single-transaction persistence",
        "idempotency_key": idem,
    })
}

#[test]
fn mcp_drive_packet_notify_commits_replays_relays_and_rolls_back_atomically_on_pg16() {
    if !pg16_available() {
        return;
    }
    let fixture = Harness::new(false);
    let authenticate = |tok: &str| {
        fixture
            .app
            .auth
            .authenticate(&[("Authorization".into(), format!("Bearer {tok}"))])
            .unwrap()
    };
    let granted = authenticate(&fixture.token);
    let reader = authenticate(&fixture.reader_token);

    // 1. Discovery exposes forge_drive_packet_notify only to granted principals.
    let list_msg = json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});
    let tools_for = |who| {
        fixture.app.handle_rpc(&list_msg, who).unwrap()["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert!(tools_for(&granted).contains(&DRIVE_PACKET_NOTIFY_TOOL.to_owned()));
    assert!(!tools_for(&reader).contains(&DRIVE_PACKET_NOTIFY_TOOL.to_owned()));

    // 2. Reader token and ungranted packet_kind ("pull_request") fail closed.
    assert_eq!(
        call(
            &fixture.app,
            &fixture.reader_token,
            DRIVE_PACKET_NOTIFY_TOOL,
            candidate_args("k1")
        )["isError"],
        true
    );
    let mut ungranted_pr = candidate_args("k-pr");
    ungranted_pr["packet_kind"] = json!("pull_request");
    assert_eq!(
        call(
            &fixture.app,
            &fixture.token,
            DRIVE_PACKET_NOTIFY_TOOL,
            ungranted_pr
        )["isError"],
        true
    );

    // 3. Valid candidate_test packet commits and replays identically on retry.
    let first = call(
        &fixture.app,
        &fixture.token,
        DRIVE_PACKET_NOTIFY_TOOL,
        candidate_args("mcp-drive-idem-1"),
    );
    assert_eq!(first["isError"], false, "{first}");
    let second = call(
        &fixture.app,
        &fixture.token,
        DRIVE_PACKET_NOTIFY_TOOL,
        candidate_args("mcp-drive-idem-1"),
    );
    assert_eq!(first["structuredContent"], second["structuredContent"]);

    let receipt = &first["structuredContent"];
    let corr_id = receipt["correlation_id"].as_str().unwrap();
    let sub_ev_id = receipt["sub_event_id"].as_str().unwrap();

    // 4. Relay committed outbox row via PgKernelOutbox under forge_event_relay role.
    let relay_pg = PgConfig {
        host: fixture.cluster.root.display().to_string(),
        user: "forge_event_relay".into(),
        ..PgConfig::new("mcp-fixture")
    };
    let spy = SpyPublisher::default();
    let relay = OutboxRelay::new(PgKernelOutbox::new(relay_pg), spy.clone());
    assert_eq!(relay.run_once(16).unwrap(), 1);
    assert_eq!(relay.prune_confirmed(16).unwrap(), 1);
    let published = spy.0.lock().unwrap().clone();
    assert_eq!(published.len(), 1);
    assert_eq!(published[0].event_id.to_string(), sub_ev_id);
    assert_eq!(published[0].subject(), MAC_DRIVE_INGEST_SUBJECT);
    match &published[0].kind {
        DeliveryKind::TaskDispatch { task_id, profile } => {
            assert_eq!(task_id.to_string(), corr_id);
            assert_eq!(profile, MAC_DRIVE_INGEST_PROFILE);
        }
        other => panic!("expected task dispatch, got {other:?}"),
    }

    // 5. Prove single-transaction rollback: fail the final forge_kernel.outbox INSERT via trigger
    // and assert neither orchestrations, sub_events, nor artifacts retain partial state.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(fixture.cluster.admin_exec(
        &[
            "CREATE FUNCTION public.reject_kernel_outbox_insert() RETURNS trigger \
             LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'simulated outbox failure'; END $$; \
             CREATE TRIGGER reject_kernel_outbox_insert BEFORE INSERT ON forge_kernel.outbox \
             FOR EACH ROW WHEN (NEW.owner_id = 'mcp-fixture') \
             EXECUTE FUNCTION public.reject_kernel_outbox_insert()",
        ],
        false,
    ))
    .unwrap();

    let mut rollback_args = candidate_args("mcp-drive-rollback-key");
    rollback_args["packet_sha256"] = json!("8".repeat(64));
    let failed_call = call(
        &fixture.app,
        &fixture.token,
        DRIVE_PACKET_NOTIFY_TOOL,
        rollback_args,
    );
    assert_eq!(failed_call["isError"], true);

    rt.block_on(async {
        let db = fixture.cluster.connect("postgres").await.unwrap();
        let orch_count: i64 = db
            .query_one(
                "SELECT count(*) FROM forge_kernel.orchestrations WHERE owner_id = 'mcp-fixture'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        let ev_count: i64 = db
            .query_one("SELECT count(*) FROM forge_kernel.sub_events", &[])
            .await
            .unwrap()
            .get(0);
        let art_count: i64 = db
            .query_one("SELECT count(*) FROM forge_kernel.artifacts", &[])
            .await
            .unwrap()
            .get(0);
        // Only the 1st submission committed; the 2nd rolled back completely.
        assert_eq!(orch_count, 1);
        assert_eq!(ev_count, 1);
        assert_eq!(art_count, 1);
    });
}
