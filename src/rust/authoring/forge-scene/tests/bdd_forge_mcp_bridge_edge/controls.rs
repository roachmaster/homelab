//! Exercise HTTP authentication, MCP tool selection, typed grants and runner envelopes.
use super::{Auth, DSN, ID, SUBJECT};
use forge_core::io_client::IoClient;
use forge_mcp::db::{
    app::McpApp, auth::FailureLimiter, backend::Backend, config::load_config,
    http::handle_connection, SubmitRequest, SubmitResponse, SubmitTransportError,
};
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::work_api::{decode, WorkCommand, WorkDestination};
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    sync::{Arc, Mutex},
    time::Duration,
};
use uuid::Uuid;

#[derive(Default)]
struct Runner(Mutex<Vec<(String, WorkDestination)>>);
impl IoClient for Runner {
    type Request = SubmitRequest;
    type Response = SubmitResponse;
    type Error = SubmitTransportError;
    fn execute(&self, request: SubmitRequest) -> Result<SubmitResponse, SubmitTransportError> {
        let value: Value = serde_json::from_slice(&request.body).unwrap();
        let (route, kind, status, state) = match request.destination {
            "ide.work.submit" => (WorkDestination::Submit, "work_submitted", 202, "queued"),
            "ide.work.cancel" => (
                WorkDestination::Cancel,
                "work_cancel_recorded",
                200,
                "cancelled",
            ),
            "ide.work.plan.decide" => (
                WorkDestination::PlanDecide,
                "work_plan_decided",
                202,
                "queued",
            ),
            destination => panic!("unexpected runner destination {destination}"),
        };
        let command = decode(route, &request.request_id, &value).unwrap();
        assert!(matches!(
            command,
            WorkCommand::Submit(_) | WorkCommand::Cancel(_) | WorkCommand::PlanDecide(_)
        ));
        assert_eq!(value["project_alias"], "homelab");
        self.0
            .lock()
            .unwrap()
            .push((request.request_id.clone(), route));
        let receipt = json!({"protocol_version":1,"event":{"kind":kind,"request_id":request.request_id,"project_alias":"homelab",
            "status":state,"base_revision":1,"revision":if route==WorkDestination::Submit {1}else{2},"task_id":ID,"recipe_digest":"a".repeat(64)}});
        Ok(SubmitResponse {
            status,
            body: serde_json::to_vec(&receipt).unwrap(),
        })
    }
}

#[derive(Default)]
struct World {
    app: Option<Arc<McpApp>>,
    runner: Arc<Runner>,
    replies: Vec<Value>,
}
impl World {
    fn prepare(&mut self, granted: bool) -> Result<(), String> {
        let subject = if granted {
            SUBJECT
        } else {
            "static:aaaaaaaaaaaa"
        };
        let config = json!({"allowed_hosts":["mcp.fixture"],"task_submit":{"dispatch_url":"http://127.0.0.1:9/forge/v1/dispatch",
            "credential_file":"/unused/submit","grants":[{"subject":subject,"project_alias":"homelab","agent_profile":"planner"}]},
            "task_control":{"dispatch_url":"http://127.0.0.1:9/forge/v1/dispatch","credential_file":"/unused/control",
            "grants":[{"subject":subject,"project_alias":"homelab","operation":"cancel"},{"subject":subject,"project_alias":"homelab","operation":"decide","agent_profile":"planner"}]}});
        let path = std::env::temp_dir().join(format!("mcp-controls-{}.json", Uuid::new_v4()));
        std::fs::write(&path, config.to_string()).unwrap();
        let config = load_config(path.to_str().unwrap());
        std::fs::remove_file(path).unwrap();
        self.app = Some(Arc::new(
            McpApp::new(
                Arc::new(config.unwrap()),
                Arc::new(Auth),
                Backend::new(DSN.into(), 100),
                Arc::new(FailureLimiter::new(5, 60, 60, 60)),
            )
            .with_task_submission_client(self.runner.clone())
            .with_task_control_client(self.runner.clone()),
        ));
        Ok(())
    }

    fn args(tool: &str) -> Value {
        let mut v = json!({"project_alias":"homelab","task_id":ID,"expected_revision":1,"idempotency_key":"retry","view":"structured"});
        if tool == "forge.decide" {
            for (key, value) in [
                ("approve", json!(true)),
                ("agent_profile", json!("planner")),
                ("plan_sha256", json!("b".repeat(64))),
                ("plan_attempt_id", json!(ID)),
            ] {
                v[key] = value;
            }
        }
        if tool == "forge.work_submit" {
            return json!({"project_alias":"homelab","agent_profile":"planner","prompt":"Create a plan","acceptance_criteria":"A plan exists","base_revision":"a".repeat(40),
            "workflow_policy_digest":"b".repeat(64),"idempotency_key":"create-one","view":"structured"});
        }
        v
    }

    fn call(&mut self, name: &str, args: Value) {
        let id = self.replies.len() + 1;
        let body=json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}}).to_string();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let (server, _) = listener.accept().unwrap();
        let app = self.app.clone().unwrap();
        let worker = std::thread::spawn(move || handle_connection(server, app));
        write!(socket,"POST /mcp HTTP/1.1\r\nHost: mcp.fixture\r\nAuthorization: Bearer spruce-fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        socket.shutdown(Shutdown::Write).unwrap();
        let mut response = String::new();
        socket.read_to_string(&mut response).unwrap();
        worker.join().unwrap();
        let (headers, body) = response.split_once("\r\n\r\n").unwrap();
        assert!(
            headers.starts_with("HTTP/1.1 200") || headers.starts_with("HTTP/1.0 200"),
            "{response}"
        );
        let reply: Value = serde_json::from_str(body).unwrap();
        assert_eq!(reply["id"], id);
        self.replies.push(reply["result"].clone());
    }
}

#[test]
fn authenticated_tools_bind_one_matching_runner_command_per_request() {
    let steps=Steps::<World>::new()
        .given("Forge MCP can project an authenticated tool call into a canonical Forge header and typed payload",|w,_|w.prepare(true))
        .given("the caller can perform the destination operation under the role granted by Forge",|w,_|ensure(w.app.is_some(),"missing gateway"))
        .given("Forge Bridge can evaluate the verified principal and header-variant agreement before port execution",|w,_|w.prepare(false))
        .when("the caller invokes an admitted create, cancel, or decision tool",|w,_|{
            for tool in ["forge.work_submit","forge.work_cancel","forge.decide"]{w.call(tool,World::args(tool))}
            Ok(())
        })
        .when("an authenticated caller requests an ungranted operation or supplies a mismatched payload variant",|w,_|{
            w.call("forge.work_cancel",World::args("forge.work_cancel"));w.prepare(true)?;
            w.call("forge.work_cancel",World::args("forge.decide"));Ok(())
        })
        .then("Forge Bridge records one admitted dispatch where destination, contract version, and payload variant agree",|w,_|{
            let effects=w.runner.0.lock().unwrap();
            ensure(effects.iter().map(|(_,route)|*route).eq([WorkDestination::Submit,WorkDestination::Cancel,WorkDestination::PlanDecide])
                && effects.iter().map(|(id,_)|id).collect::<std::collections::HashSet<_>>().len()==3,"wrong runner effects")
        })
        .then("the client receives the correlated outcome for its request",|w,_|ensure(w.replies.len()==3 && w.replies.iter().zip(["queued","cancelled","queued"]).all(|(r,status)|r["isError"]==false && r["structuredContent"]["task_id"]==ID && r["structuredContent"]["status"]==status),format!("unexpected replies {:?}",w.replies)))
        .then("the client receives a refusal before any database or runner command begins",|w,_|ensure(w.runner.0.lock().unwrap().is_empty() && w.replies.len()==2 && w.replies[0]["content"][0]["text"]=="task control is not granted" && w.replies[1]["content"][0]["text"]=="invalid cancellation fields","unauthorized or mismatched control was admitted"));
    assert_eq!(
        verify(
            include_str!("../../features/forge_edge_mcp_bridge.feature"),
            &steps
        )
        .unwrap()
        .scenarios,
        2
    );
}
