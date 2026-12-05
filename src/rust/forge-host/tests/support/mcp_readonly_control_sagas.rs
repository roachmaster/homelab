//! Protected counterpart of the branch HTTP and SQL-boundary tests. Only the
//! first reply-loss scenario interferes with the runner transport.
use super::fixture::Harness;
use forge_mcp_db::http::test_support::wire::{request, transact};
use forge_postgres::pg_fixture::pg16_available;
use forge_scene::bdd::{ensure, verify, Steps};
use serde_json::{json, Value};

#[derive(Default)]
struct World {
    host: Option<Harness>,
    replies: Vec<Value>,
    task: String,
    before: Value,
}

impl World {
    fn start(&mut self, lost: bool) {
        self.host = Some(Harness::new(lost));
    }

    fn call(&self, name: &str, mut args: Value, granted: bool) -> Value {
        let host = self.host.as_ref().unwrap();
        let token = if granted {
            &host.token
        } else {
            &host.reader_token
        };
        args["view"] = json!("structured");
        let msg = json!({"jsonrpc":"2.0","id":27,"method":"tools/call","params":{"name":name,"arguments":args}});
        let headers = [
            ("Host", "mcp.fixture"),
            ("Authorization", &format!("Bearer {token}")),
            ("Content-Type", "application/json"),
        ];
        let reply = transact(
            host.app.clone(),
            &[request("POST", "/mcp", &headers, &msg.to_string())],
        )
        .remove(0);
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body["id"], 27);
        reply.body["result"].clone()
    }

    fn inspect(&self, sql: &str) -> Value {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let db = self
                .host
                .as_ref()
                .unwrap()
                .cluster
                .connect("postgres")
                .await
                .unwrap();
            db.query_one(sql, &[]).await.unwrap().get(0)
        })
    }

    fn phase(&self) -> Value {
        self.inspect("SELECT jsonb_build_object('status',t.status,'revision',t.revision,
            'events',(SELECT count(*) FROM forge_agent.coding_events e WHERE e.task_id=t.id),
            'cancels',(SELECT count(*) FROM forge_agent.coding_events e WHERE e.task_id=t.id AND e.event_kind='cancelled'),
            'receipts',(SELECT count(*) FROM forge_agent.coding_control_receipts r WHERE r.task_id=t.id))
            FROM forge_agent.coding_tasks t WHERE t.owner_id='mcp-fixture'")
    }

    /// Seed an independently reviewed plan at revision two. No coordinator
    /// permit is necessary for this standalone task. The verdict must reach
    /// the store's revision check before consulting the attempt artifact.
    fn prepare_review(&mut self) -> Result<(), String> {
        self.start(false);
        let host = self.host.as_ref().unwrap();
        self.task = "ef9990ba-a143-4807-9fa3-c8c0302bc601".into();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(host.cluster.admin_exec(&[r#"INSERT INTO forge_agent.coding_tasks(
            owner_id,project_alias,id,idempotency_key,intent_digest,base_revision,mode,agent_profile,title,
            prompt,acceptance_criteria,pinned_recipe,recipe_digest,status,revision,review_required,workflow_required)
            VALUES ('mcp-fixture','homelab','ef9990ba-a143-4807-9fa3-c8c0302bc601','standalone-plan',repeat('a',64),
            repeat('b',40),'plan','muse-db-primary','Operator plan','Review the plan','Owner decides',
            jsonb_build_object('version',2,'backend','muse','model','external-runner','resource_profile',
                'forge-external-db-v1','mode','plan','generation_token_limit',NULL,'policy_digest',repeat('a',64)),
            repeat('c',64),'awaiting_review',2,true,false)"#],false))?;
        self.before = self.phase();
        ensure(
            self.before["status"] == "awaiting_review" && self.before["revision"] == 2,
            "missing reviewable revision",
        )
    }

    fn submit(&mut self, drop_reply: bool) -> Result<(), String> {
        self.start(drop_reply);
        let snapshot = &self.host.as_ref().unwrap().snapshot;
        let result=self.call("forge.work_submit",json!({"project_alias":"homelab","agent_profile":"grok-primary",
            "base_revision":"a".repeat(40),"workflow_policy_digest":snapshot["policy_digest"],
            "prompt":"Prepare an implementation plan","acceptance_criteria":"The operator can review it",
            "idempotency_key":"protected-scene-submit"}),true);
        self.task = result["structuredContent"]["task_id"]
            .as_str()
            .ok_or_else(|| format!("missing admitted task: {result}"))?
            .into();
        self.before = self.phase();
        ensure(
            self.before["status"] == "queued" && self.before["revision"] == 1,
            "unexpected new task state",
        )
    }
}

fn open_reader(w: &mut World, _: &[String]) -> Result<(), String> {
    w.start(false);
    Ok(())
}
fn rejected(v: &Value, reason: &str) -> bool {
    v["isError"] == true
        && v["content"][0]["text"]
            .as_str()
            .is_some_and(|s| s.contains(reason))
}

#[test]
fn postgres_readonly_and_control_contracts_through_authenticated_mcp() {
    if !pg16_available() {
        eprintln!("protected PostgreSQL 16 MCP scenarios did not execute");
        return;
    }
    let steps=Steps::<World>::new()
        .given("the read-only SQL gateway can parse and scope incoming queries to granted views and tables", open_reader)
        .when("a caller submits INSERT, UPDATE, DELETE, DDL, COPY, advisory lock, or sleep functions",|w,_|{
            w.before=w.inspect("SELECT jsonb_agg(to_jsonb(items) ORDER BY id) FROM observed.items");
            for sql in ["INSERT INTO observed.items VALUES (3,'three')","UPDATE observed.items SET id=8",
                "DELETE FROM observed.items","DROP TABLE observed.items","COPY observed.items TO STDOUT",
                "SELECT pg_advisory_lock(1)","SELECT pg_sleep(1)"] {
                w.replies.push(w.call("query",json!({"sql":sql}),false));
            } Ok(())})
        .then("the gateway rejects the statement before execution and leaves PostgreSQL unchanged",|w,_|ensure(
            w.replies.len()==7 && w.replies.iter().all(|r|r["isError"]==true) &&
            w.inspect("SELECT jsonb_agg(to_jsonb(items) ORDER BY id) FROM observed.items")==w.before,
            "guard accepted a statement or table contents changed"))
        .given("the read-only SQL gateway can issue signed or bound continuation cursors for ordered queries",open_reader)
        .when("a caller supplies a cursor from one SQL statement alongside a modified SQL query or page filter",|w,_|{
            let sql="SELECT id FROM observed.items ORDER BY id";
            let first=w.call("query",json!({"sql":sql,"page_size":1}),false);
            let cursor=first["structuredContent"]["next_cursor"].as_str().ok_or("missing cursor")?.to_owned();
            w.replies.push(first);
            for (text,n) in [("SELECT id FROM observed.items WHERE id>1 ORDER BY id",1),(sql,2),(sql,1)] {
                w.replies.push(w.call("query",json!({"sql":text,"page_size":n,"cursor":cursor}),false));
            } Ok(())})
        .then("the gateway refuses the mismatched cursor before running a second query",|w,_|ensure(
            w.replies[0]["structuredContent"]["rows"]==json!([[1]]) && rejected(&w.replies[1],"cursor does not match")
            && rejected(&w.replies[2],"cursor does not match") && w.replies[3]["structuredContent"]["rows"]==json!([[2]]),
            "resumption did not preserve its exact read scope"))
        .given("the metadata inspector can filter PostgreSQL catalog results by the database role's grants",open_reader)
        .when("a caller lists tables or describes a table outside the granted read scope",|w,_|{
            for (name,args) in [("list_tables",json!({"schema":"observed"})),("list_tables",json!({"schema":"hidden_observed"})),
                ("describe_table",json!({"schema":"observed","table":"items"})),("describe_table",json!({"schema":"hidden_observed","table":"notes"}))] {
                w.replies.push(w.call(name,args,false));
            } Ok(())})
        .then("ungranted objects are omitted or refused without leaking column definitions",|w,_|ensure(
            w.replies[0]["structuredContent"]["rows"]==json!([["observed","items"]]) &&
            w.replies[1]["structuredContent"]["rows"]==json!([]) &&
            w.replies[2]["structuredContent"]["rows"]==json!([["id","integer"]]) &&
            rejected(&w.replies[3],"no readable table") && !w.replies[3].to_string().contains("never_visible"),
            "metadata response differed from the actual role grants"))
        .given("the runner transport can drop the first cancellation response after recording the request",|w,_|w.submit(true))
        .when("the granted caller retries task cancellation with the same subject-scoped idempotency key",|w,_|{
            let args=json!({"project_alias":"homelab","task_id":w.task,"expected_revision":1,"idempotency_key":"same-caller"});
            for _ in 0..2 {w.replies.push(w.call("forge.work_cancel",args.clone(),true));}
            w.host.as_mut().unwrap().lost_reply.take().unwrap().join().map_err(|_|"transport fixture failed")?;
            Ok(())})
        .then("the retry returns the settled cancellation receipt without recording a duplicate cancel event",|w,_|{
            let phase=w.phase();
            ensure(rejected(&w.replies[0],"Retry with the same idempotency key") &&
                w.replies[1]["structuredContent"]["task_id"]==w.task && w.replies[1]["structuredContent"]["status"]=="cancelled" &&
                phase["status"]=="cancelled" && phase["revision"]==2 && phase["cancels"]==1 && phase["receipts"]==1,"cancel did not settle once")
        })
        .given("Forge MCP can check decision grants and forward expected task revisions",|w,_|w.prepare_review())
        .when("a caller without decision authority or with a superseded revision submits a plan verdict",|w,_|{
            let args=json!({"project_alias":"homelab","task_id":w.task,"approve":true,"agent_profile":"grok-primary",
                "plan_attempt_id":"33333333-3456-4012-8888-000000000001","plan_sha256":"a".repeat(64),
                "expected_revision":1,"idempotency_key":"stale-plan"});
            for granted in [false,true] {w.replies.push(w.call("forge.decide",args.clone(),granted));}
            Ok(())})
        .then("MCP reports forbidden or conflict and leaves the active workflow phase intact",|w,_|ensure(
            (rejected(&w.replies[0],"not granted") || rejected(&w.replies[0],"unknown tool")) &&
            rejected(&w.replies[1],"conflicts with the current revision") && w.phase()==w.before,
            "decision changed phase, receipts or events on refusal"));
    let feature =
        include_str!("../../../forge-mcp-db/features/readonly_sql_and_control_sagas.feature");
    assert_eq!(verify(feature, &steps).unwrap().scenarios, 5);
}

/// Real gateways use the least-privileged catalog role. Probe that role in
/// PostgreSQL as well, since an HTTP guard alone cannot establish its grants.
#[test]
fn mcp_database_edge_preserves_read_grants_and_rolls_back_refused_writes() {
    if !pg16_available() {
        return;
    }
    let steps=Steps::<World>::new()
        .given("Forge MCP can connect to Private PostgreSQL using the read-only homelab_mcp role",open_reader)
        .given("Private PostgreSQL can enforce role grants and read-only transaction mode on MCP sessions",open_reader)
        .when("an authenticated reader requests a task brief or an ordered SELECT query",|w,_|{
            w.replies.push(w.call("query",json!({"sql":"SELECT id FROM observed.items ORDER BY id"}),false));
            Ok(())
        })
        .then("PostgreSQL returns the scoped rows and refuses any table or sequence mutation",|w,_|{
            ensure(w.replies[0]["structuredContent"]["rows"]==json!([[1],[2]]),"missing authorized HTTP projection")?;
            let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e|e.to_string())?;
            rt.block_on(async {
                let db=w.host.as_ref().unwrap().cluster.connect("homelab_mcp").await?;
                let identity=db.query_one("SELECT current_user::text,current_setting('transaction_read_only')",&[]).await.map_err(|e|e.to_string())?;
                ensure(identity.get::<_,String>(0)=="homelab_mcp" && identity.get::<_,String>(1)=="on","unexpected database identity or transaction mode")?;
                // A client choosing READ WRITE still cannot use these objects.
                for sql in ["UPDATE observed.items SET id=7 WHERE id=1","SELECT nextval('observed.forbidden_seq')"]{
                    db.batch_execute("BEGIN READ WRITE").await.map_err(|e|e.to_string())?;
                    let error=db.simple_query(sql).await.err().ok_or("reader mutated protected state")?;
                    ensure(error.code().is_some_and(|c|c.code()=="42501"),"expected a database privilege refusal")?;
                    db.batch_execute("ROLLBACK").await.map_err(|e|e.to_string())?;
                }
                Ok::<(),String>(())
            })?;
            ensure(w.inspect("SELECT to_jsonb((last_value,is_called)) FROM observed.forbidden_seq")==json!({"f1":1,"f2":false}),"sequence advanced during refusal")
        })
        .when("a session attempts a mutating statement or accesses an ungranted table",|w,_|{
            w.before=w.inspect("SELECT jsonb_agg(id ORDER BY id) FROM observed.items");
            let host=w.host.as_ref().unwrap();
            let req=request("POST","/mcp",&[("Host","mcp.fixture"),("Content-Type","application/json")],r#"{"jsonrpc":"2.0","id":12,"method":"tools/list"}"#);
            let unauthenticated=transact(host.app.clone(),&[req]).remove(0);
            ensure(unauthenticated.status==401,"uncredentialed HTTP read was admitted")?;
            w.replies.push(w.call("query",json!({"sql":"DELETE FROM observed.items"}),false));
            w.replies.push(w.call("query",json!({"sql":"SELECT never_visible FROM hidden_observed.notes ORDER BY never_visible"}),false));
            Ok(())
        })
        .then("PostgreSQL denies the statement and rolls back the read-only transaction cleanly",|w,_|{
            ensure(w.replies.iter().all(|v|v["isError"]==true),"protected objects were exposed")?;
            let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e|e.to_string())?;
            rt.block_on(async {
                let db=w.host.as_ref().unwrap().cluster.connect("homelab_mcp").await?;
                db.batch_execute("BEGIN READ ONLY").await.map_err(|e|e.to_string())?;
                let err=db.simple_query("UPDATE observed.items SET id=8").await.err().ok_or("read-only write succeeded")?;
                ensure(err.code().is_some_and(|c|c.code()=="25006"),"expected read_only_sql_transaction")?;
                db.batch_execute("ROLLBACK").await.map_err(|e|e.to_string())?;
                let rows=db.query("SELECT id FROM observed.items ORDER BY id",&[]).await.map_err(|e|e.to_string())?;
                ensure(rows.iter().map(|r|r.get::<_,i32>(0)).collect::<Vec<_>>()==[1,2],"reader did not recover after rollback")
            })?;
            ensure(w.inspect("SELECT jsonb_agg(id ORDER BY id) FROM observed.items")==w.before,"fixture rows changed")
        });
    assert_eq!(
        verify(
            include_str!("../../../forge-scene/features/forge_edge_mcp_database.feature"),
            &steps
        )
        .unwrap()
        .scenarios,
        2
    );
}

#[path = "mcp_submit_transaction.rs"]
mod submission;
