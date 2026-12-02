use super::*;

fn headers(pairs: &[(&str, &str)]) -> Headers {
    pairs
        .iter()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect()
}

#[test]
fn request_id_rules() {
    assert_eq!(
        request_id(&headers(&[("Forge-Request-Id", "req-1")])),
        Some("req-1".to_string())
    );
    assert_eq!(request_id(&headers(&[])), None);
    assert_eq!(
        request_id(&headers(&[
            ("Forge-Request-Id", "a"),
            ("Forge-Request-Id", "b"),
        ])),
        None
    );
    assert_eq!(
        request_id(&headers(&[("Forge-Request-Id", "has space")])),
        None
    );
    assert_eq!(
        request_id(&headers(&[("Forge-Request-Id", "comma,sep")])),
        None
    );
}

#[test]
fn destination_rules() {
    let good = headers(&[
        ("Forge-Envelope-Version", "1"),
        ("Forge-Contract-Version", "1"),
        ("Forge-Destination", "ide.work.get"),
    ]);
    assert_eq!(dispatch_destination(&good).unwrap(), "ide.work.get");
    let mut extra = good.clone();
    extra.push(("Forge-Other".to_string(), "1".to_string()));
    assert!(dispatch_destination(&extra).is_err());
    let mut bad_version = good.clone();
    bad_version[0].1 = "2".to_string();
    assert!(dispatch_destination(&bad_version).is_err());
}

#[test]
fn body_rules() {
    assert!(parse_body(br#"{"a":1}"#, 1024).is_ok());
    assert!(parse_body(br#"{"a":1,"a":2}"#, 1024).is_err());
    assert!(parse_body(br#"{"a":"x"}"#, 4).is_err());
    assert!(parse_body(b"", 1024).is_err());
}

#[test]
fn listener_rules() {
    let mut env = std::collections::HashMap::new();
    assert_eq!(configured_listener(&env).unwrap(), (18083, false));
    env.insert("FORGE_RUNNER_PORT".to_string(), "abc".to_string());
    assert!(configured_listener(&env).is_err());
    env.insert("FORGE_RUNNER_PORT".to_string(), "8080".to_string());
    env.insert("FORGE_RUNNER_API_ONLY".to_string(), "1".to_string());
    assert_eq!(configured_listener(&env).unwrap(), (8080, true));
}

#[test]
fn history_failure_shape() {
    let (status, body) = history_failed(Some("r1"), 404, "not_found");
    assert_eq!(status, 404);
    assert_eq!(body["event"]["kind"], "chat_history_failed");
    assert_eq!(body["event"]["code"], "not_found");
    let (status, body) = history_failed(None, 400, "invalid_request");
    assert_eq!(status, 400);
    assert_eq!(body, json!({"error": "invalid_request"}));
}

#[test]
fn task_submission_credential_only_admits_the_plan_submission_destination() {
    let submit = headers(&[
        ("Forge-Envelope-Version", "1"),
        ("Forge-Contract-Version", "1"),
        ("Forge-Destination", "ide.work.submit"),
    ]);
    assert!(task_submit_route("POST", DISPATCH_PATH, &submit));
    assert!(!task_submit_route("GET", DISPATCH_PATH, &submit));
    assert!(!task_submit_route("POST", "/v1/workspace", &submit));
    for destination in ["ide.work.cancel", "ci.jenkins.event.emit"] {
        let mut wrong = submit.clone();
        wrong[2].1 = destination.into();
        assert!(!task_submit_route("POST", DISPATCH_PATH, &wrong));
    }
    let mut body = json!({
        "kind": "work_submit", "request_id": "test", "project_alias": "homelab",
        "mode": "plan", "agent_profile": "codex-primary", "base_revision": "a".repeat(40),
        "workflow_policy_digest": "b".repeat(64), "prompt": "Outline a plan",
        "acceptance_criteria": "Return an outline", "idempotency_key": "example"
    });
    let decode =
        |body: &Value| work_api::decode(work_api::WorkDestination::Submit, "test", body).unwrap();
    assert!(plan_submission(&decode(&body)));
    body["mode"] = json!("implement");
    assert!(!plan_submission(&decode(&body)));
    body["mode"] = json!("plan");
    body["auto_repair"] = json!(true);
    assert!(!plan_submission(&decode(&body)));
}
