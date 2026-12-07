//! Real origin admission followed by the normal scoped query against a scripted SQL client.
use super::*;
use forge_mcp::db::http::test_support::wire::Reply;
use forge_scene::bdd::verify;

#[derive(Default)]
struct Origin {
    db: World,
    fixture: Value,
    replies: Vec<Reply>,
}

impl Origin {
    fn open(&mut self, _: &[String]) -> Result<(), String> {
        self.fixture = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/cloudflare-access.json"
        ))
        .unwrap();
        self.db.start_with_policy(Some(&self.fixture["policy"]))
    }

    fn post(&mut self, assertions: &[&str], bearer: bool) {
        let mut headers = vec![
            ("Host", "mcp.fixture"),
            ("Content-Type", "application/json"),
        ];
        if bearer {
            headers.push(("Authorization", self.db.auth[0].as_str()));
        }
        for name in assertions {
            headers.push((
                "Cf-Access-Jwt-Assertion",
                self.fixture[*name].as_str().unwrap_or("untrusted"),
            ));
        }
        let body = json!({"jsonrpc":"2.0","id":41,"method":"tools/call","params":{"name":"query","arguments":{"view":"structured","sql":SQL,"page_size":1}}});
        self.replies.extend(transact(
            self.db.gateway.as_ref().unwrap().clone(),
            &[request("POST", MCP_PATH, &headers, &body.to_string())],
        ));
    }
}

#[test]
fn connector_mcp_admission_and_scoped_dispatch() {
    let steps = Steps::<Origin>::new()
        .given(
            "the connector can select the configured MCP origin",
            Origin::open,
        )
        .when("an admitted MCP request arrives over the tunnel", |w, _| {
            w.post(&["person"], false);
            w.post(&["service"], true);
            Ok(())
        })
        .then(
            "Forge MCP receives the request and its trusted principal",
            |w, _| {
                ensure(
                    w.replies.len() == 2
                        && w.replies[0].status == 401
                        && w.replies[1].status == 200
                        && w.replies[1].body["id"] == 41
                        && w.replies[1].body["result"]["structuredContent"]["rows"] == json!([[1]])
                        && w.db.queries.count() == 1,
                    "outer assertion must precede independent scoped MCP authorization",
                )
            },
        )
        .given(
            "Forge MCP can validate the ingress identity for its application",
            Origin::open,
        )
        .when(
            "a client supplies a forged identity header or a standalone MCP credential",
            |w, _| {
                for assertions in [
                    vec![],
                    vec!["forged"],
                    vec!["wrong_app"],
                    vec!["wrong_issuer"],
                    vec!["person", "person"],
                ] {
                    w.post(&assertions, true);
                }
                Ok(())
            },
        )
        .then("the request is rejected before tool dispatch", |w, _| {
            ensure(
                w.replies.len() == 5
                    && w.replies.iter().all(|r| {
                        r.status == 403 && r.body == json!({"error":"ingress_identity_required"})
                    })
                    && w.db.queries.count() == 0,
                "an untrusted request reached the registered query backend",
            )
        });
    assert_eq!(
        verify(
            include_str!("../../features/forge_edge_connector_mcp.feature"),
            &steps
        )
        .unwrap()
        .scenarios,
        2
    );
}
