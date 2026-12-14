//! MCP protocol behavior over the same stream transport used by the stdio host.

use crate::host::{Backend, FakePort, LivePort, McpServer};
use crate::{TASK_AUTHORING_PROMPT, TOOLS};
use rmcp::ServiceExt;
use serde_json::{json, Value};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, ReadHalf, WriteHalf};

fn server() -> McpServer {
    McpServer::new(Backend::Fake(FakePort))
}

struct Wire {
    read: BufReader<ReadHalf<DuplexStream>>,
    write: WriteHalf<DuplexStream>,
    next_id: u32,
}

impl Wire {
    async fn start(server: McpServer) -> (Self, tokio::task::JoinHandle<()>) {
        let (local, transport) = tokio::io::duplex(8192);
        let task = tokio::spawn(async move {
            server
                .serve(transport)
                .await
                .unwrap()
                .waiting()
                .await
                .unwrap();
        });
        let (read, write) = tokio::io::split(local);
        let mut wire = Self {
            read: BufReader::new(read),
            write,
            next_id: 1,
        };
        let initialized = wire
            .call(
                "initialize",
                json!({
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "clientInfo": {"name":"forge-protocol-test","version":"1"}
                }),
            )
            .await;
        assert_eq!(initialized["result"]["serverInfo"]["name"], "forge-mcp");
        wire.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await;
        (wire, task)
    }

    async fn send(&mut self, message: Value) {
        tokio::time::timeout(Duration::from_secs(5), async {
            let mut packet = serde_json::to_vec(&message).unwrap();
            packet.push(b'\n');
            self.write.write_all(&packet).await.unwrap();
            self.write.flush().await.unwrap();
        })
        .await
        .expect("send MCP request before deadline");
    }

    async fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params}))
            .await;
        let mut reply = String::new();
        let count = tokio::time::timeout(Duration::from_secs(5), self.read.read_line(&mut reply))
            .await
            .expect("receive MCP reply before deadline")
            .unwrap();
        assert!(count > 0, "MCP connection closed");
        let response: Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(response["id"], id);
        response
    }

    async fn close(mut self, server: tokio::task::JoinHandle<()>) {
        self.write.shutdown().await.unwrap();
        drop(self);
        tokio::time::timeout(Duration::from_secs(5), server)
            .await
            .expect("server drains on EOF")
            .unwrap();
    }
}

#[tokio::test]
async fn wire_discovery_tools_resources_and_prompts_match_the_server_contract() {
    let (mut wire, server) = Wire::start(server()).await;
    let tools = wire.call("tools/list", json!({})).await;
    let descriptions = tools["result"]["tools"].as_array().unwrap();
    assert_eq!(descriptions.len(), TOOLS.len());
    let submit = descriptions
        .iter()
        .find(|tool| tool["name"] == "forge.work_submit")
        .unwrap();
    assert_eq!(submit["annotations"]["readOnlyHint"], false);
    assert_eq!(submit["inputSchema"]["additionalProperties"], false);
    let get = descriptions
        .iter()
        .find(|tool| tool["name"] == "forge.work_get")
        .unwrap();
    assert_eq!(get["annotations"]["readOnlyHint"], true);

    let invalid = wire
        .call(
            "tools/call",
            json!({"name":"forge.work_get","arguments":{}}),
        )
        .await;
    assert_eq!(invalid["result"]["isError"], true);
    assert!(invalid["result"]["structuredContent"].is_null());
    assert_eq!(
        invalid["result"]["content"][0]["text"],
        "invalid_args: invalid arguments: missing string field 'task_id'"
    );
    let valid = wire
        .call(
            "tools/call",
            json!({"name":"forge.work_get","arguments":{"task_id":"task-9"}}),
        )
        .await;
    assert_eq!(valid["result"]["isError"], false);
    let content = &valid["result"]["structuredContent"];
    assert_eq!(content["work"]["task_id"], "task-9");
    assert_eq!(content["work"]["status"], "awaiting_review");
    let text = valid["result"]["content"][0]["text"].as_str().unwrap();
    assert_eq!(&serde_json::from_str::<Value>(text).unwrap(), content);

    let resources = wire.call("resources/list", json!({})).await;
    let items = resources["result"]["resources"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["uri"], "forge://events/recent");
    for (uri, response_key, expected) in [
        ("forge://tasks/task-9", "/work/task_id", json!("task-9")),
        (
            "forge://workflows/wf-9",
            "/workflow/workflow_id",
            json!("wf-9"),
        ),
        ("forge://events/recent", "/events/0/sequence", json!(2000)),
        (
            "forge://telemetry/dora/mission-control/homelab",
            "/dora_metrics/deployment_count",
            json!(2),
        ),
        (
            "forge://telemetry/toc/mission-control/homelab",
            "/toc_telemetry/authorization_gate_summary/open_gate_decisions",
            json!(1),
        ),
    ] {
        let resource = wire.call("resources/read", json!({"uri":uri})).await;
        let entry = &resource["result"]["contents"][0];
        assert_eq!(entry["uri"], uri);
        assert_eq!(entry["mimeType"], "application/json");
        let text: Value = serde_json::from_str(entry["text"].as_str().unwrap()).unwrap();
        assert_eq!(text.pointer(response_key), Some(&expected));
    }

    let dora_call = wire
        .call(
            "tools/call",
            json!({
                "name": "forge.dora_metrics",
                "arguments": {"owner_id": "mission-control", "project_alias": "homelab"}
            }),
        )
        .await;
    assert_eq!(dora_call["result"]["isError"], false);
    assert_eq!(
        dora_call["result"]["structuredContent"]["dora_metrics"]["change_fail_percentage"],
        json!(50.0)
    );

    let toc_open = wire
        .call(
            "tools/call",
            json!({
                "name": "forge.toc_telemetry",
                "arguments": {
                    "owner_id": "mission-control",
                    "project_alias": "homelab",
                    "include_resolved_gates": false
                }
            }),
        )
        .await;
    assert_eq!(toc_open["result"]["isError"], false);
    let open_gates = toc_open["result"]["structuredContent"]["toc_telemetry"]
        ["authorization_gate_dwell"]
        .as_array()
        .unwrap();
    assert_eq!(open_gates.len(), 1);
    assert_eq!(open_gates[0]["is_open"], json!(true));
    assert_eq!(
        toc_open["result"]["structuredContent"]["toc_telemetry"]["wip_aging"][0]["work_state"],
        json!("stage3_rc")
    );
    let unknown = wire
        .call("resources/read", json!({"uri":"forge://unknown"}))
        .await;
    assert_eq!(unknown["error"]["code"], -32602);

    let prompts = wire.call("prompts/list", json!({})).await;
    assert_eq!(
        prompts["result"]["prompts"][0]["name"],
        "forge_task_authoring"
    );
    let prompt = wire
        .call("prompts/get", json!({"name":"forge_task_authoring"}))
        .await;
    assert_eq!(prompt["result"]["messages"][0]["role"], "user");
    assert_eq!(
        prompt["result"]["messages"][0]["content"]["text"],
        TASK_AUTHORING_PROMPT
    );
    let unknown = wire.call("prompts/get", json!({"name":"unknown"})).await;
    assert_eq!(unknown["error"]["code"], -32602);

    wire.close(server).await;
}

#[tokio::test]
async fn wire_surfaces_unavailable_live_dependencies_without_a_receipt() {
    let (mut wire, server) = Wire::start(McpServer::new(Backend::Live(LivePort::new(
        None,
        "http://dispatch.invalid/v1/dispatch".into(),
        None,
    ))))
    .await;
    let missing_read = wire
        .call("resources/read", json!({"uri":"forge://workflows/wf-9"}))
        .await;
    assert_eq!(missing_read["error"]["code"], -32603);
    assert_eq!(
        missing_read["error"]["message"],
        "unavailable: no Postgres DSN configured for reads"
    );
    let missing_write = wire
        .call(
            "tools/call",
            json!({
                "name":"forge.work_cancel",
                "arguments":{"project_alias":"homelab","task_id":"task-9","expected_revision":7}
            }),
        )
        .await;
    assert_eq!(missing_write["result"]["isError"], true);
    assert!(missing_write["result"]["structuredContent"].is_null());
    assert_eq!(
        missing_write["result"]["content"][0]["text"],
        "unavailable: unavailable: no dispatch credential configured"
    );
    wire.close(server).await;
}
