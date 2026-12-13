//! Drive the public MCP handler through the registered runner to an isolated PostgreSQL 16 transaction.
use super::World;
use forge_postgres::pg_fixture::pg16_available;
use forge_scene::bdd::{ensure, verify, Steps};
use serde_json::{json, Value};

const FEATURE: &str = include_str!(
    "../../../../../../authoring/forge-scene/features/forge_edge_bridge_database.feature"
);

fn setup(world: &mut World, reject: bool) -> Result<(), String> {
    world.start(false);
    let mut sql = vec![
        "INSERT INTO forge_agent.jetstream_relay_owners(owner_id)
        VALUES('mcp-fixture') ON CONFLICT DO NOTHING",
    ];
    if reject {
        // Fail the final outbox write after the queued event and task INSERTs
        // have started. Each scenario owns its entire disposable cluster.
        sql.push(
            "CREATE FUNCTION public.reject_fixture_dispatch() RETURNS trigger
            LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'fixture rejected dispatch'; END $$",
        );
        sql.push(
            "CREATE TRIGGER reject_fixture_dispatch BEFORE INSERT ON forge_agent.jetstream_outbox
            FOR EACH ROW WHEN (NEW.owner_id='mcp-fixture')
            EXECUTE FUNCTION public.reject_fixture_dispatch()",
        );
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(world.host.as_ref().unwrap().cluster.admin_exec(&sql, false))
}

fn submit(world: &mut World) {
    let policy = &world.host.as_ref().unwrap().snapshot["policy_digest"];
    let args = json!({"project_alias":"homelab","agent_profile":"grok-primary",
        "base_revision":"a".repeat(40),"workflow_policy_digest":policy,
        "prompt":"Prepare the dispatch plan", "acceptance_criteria":"One durable queued task",
        "idempotency_key":"durable-bridge-dispatch"});
    world
        .replies
        .push(world.call("forge.work_submit", args, true));
}

fn persisted(world: &World) -> Value {
    world.inspect("SELECT jsonb_build_object(
        'tasks',(SELECT count(*) FROM forge_agent.coding_tasks WHERE owner_id='mcp-fixture'),
        'events',(SELECT count(*) FROM forge_agent.coding_events WHERE owner_id='mcp-fixture'),
        'wakeups',(SELECT count(*) FROM forge_agent.jetstream_outbox WHERE owner_id='mcp-fixture'),
        'linked',(SELECT jsonb_agg(jsonb_build_object('id',t.id,'sequence',e.sequence,'status',t.status,
                    'event',e.event_kind,'profile',o.profile))
             FROM forge_agent.coding_tasks t
             JOIN forge_agent.coding_events e ON e.task_id=t.id AND e.owner_id=t.owner_id
             JOIN forge_agent.jetstream_outbox o ON o.coding_event_id=e.event_id AND o.owner_id=t.owner_id
             WHERE t.owner_id='mcp-fixture'))")
}

fn assert_accepted(world: &World) -> Result<(), String> {
    let response = &world.replies[0];
    let receipt = &response["structuredContent"];
    ensure(
        response["isError"] == false
            && receipt["task_id"].is_string()
            && receipt["sequence"] == 1
            && receipt["event"] == "queued",
        "expected a durable admission receipt",
    )?;
    let state = persisted(world);
    let expected = json!({"tasks":1,"events":1,"wakeups":1,
        "linked":[{"id":receipt["task_id"],"sequence":1,"status":"queued","event":"queued","profile":"grok-primary"}]});
    ensure(
        state == expected,
        format!("expected {expected}, observed {state}"),
    )
}

#[test]
fn public_submission_commits_replays_and_rolls_back_as_one_transaction() {
    if !pg16_available() {
        return;
    }
    let steps = Steps::<World>::new()
        .given("Forge Bridge can admit work submissions for a caller's role", |w,_| setup(w,false))
        .when("a valid typed submission reaches the task store", |w,_| {submit(w); Ok(())})
        .then("the caller receives a task ID after PostgreSQL commits the task and its dispatch event together",
               |w,_| assert_accepted(w))
        .given("the task store can recognize an already accepted submission", |w,_| setup(w,false))
        .when("Forge Bridge repeats the submission with the same request identity", |w,_| {
            submit(w);
            submit(w);
            Ok(())
        })
        .then("the result references the original task and exactly one dispatch event exists", |w,_| {
            assert_accepted(w)?;
            ensure(w.replies[0] == w.replies[1], "retry returned a different durable receipt")
        })
        .given("the task and dispatch event need one successful database transaction", |w,_| setup(w,true))
        .when("PostgreSQL rejects the transaction", |w,_| {submit(w); Ok(())})
        .then("Forge returns a submission failure before reporting acceptance", |w,_| {
            let result = &w.replies[0];
            ensure(result["isError"] == true && result["structuredContent"]["task_id"].is_null(),
                   "caller received an acceptance after dispatch failed")?;
            ensure(persisted(w) == json!({"tasks":0,"events":0,"wakeups":0,"linked":null}),
                   "rollback left a task, coding event or outbox item")
        });
    assert_eq!(verify(FEATURE, &steps).unwrap().scenarios, 3);
}
