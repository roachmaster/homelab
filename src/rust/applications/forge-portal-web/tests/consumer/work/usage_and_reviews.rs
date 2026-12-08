fn usage_settings(files: &Files, upstream: &TcpListener) -> forge_portal_web::UsageConfig {
    let work = settings(files, upstream);
    forge_portal_web::UsageConfig {
        endpoint: work.endpoint,
        token_file: work.token_file,
        allowed_projects: work.allowed_projects,
        allowed_profiles: work.allowed_profiles,
    }
}
fn configured_usage(files: &Files, upstream: &TcpListener) -> Host {
    let mut value = config(files);
    value.usage = Some(usage_settings(files, upstream));
    assert!(value.work.is_none() && value.chat.is_none());
    host_with_config(value).0
}
fn usage_provider(alias: &str) -> Value {
    json!({"alias":alias,"label":"Codex","provider":"codex","model":"fixture-model",
        "worker_state":"idle","active_task_id":null,"snapshot_state":"unknown","observed_at":null,
        "source":"fixture-metadata","version":"1","last_error":null,"refresh_pending":false,
        "allowance":{"state":"unknown","reason":null,"ordinary_usage_allowed":null,"buckets":[]},
        "jobs":{"scope":"forge_project","input_tokens":"9007199254740993","output_tokens":"7","cached_input_tokens":null,
                "total_tokens":"9007199254741000","known_attempts":1,"unknown_attempts":0,"elapsed_ms":"1000"},
        "account_activity":{"state":"unknown","lifetime_tokens":null,"daily":[]}})
}
fn usage_failure(code: &str) -> Value {
    reply("usage_failed", json!({"code":code}))
}

#[test]
fn usage_selected_singleton_is_independent_and_filters_metadata_profiles() {
    let files = Files::new();
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = configured_usage(&files, &upstream);
    let auth = authenticate(&host);
    let overview = reply(
        "usage_overview",
        json!({"project_alias":PROJECT,"providers":[usage_provider("agy-plan-v1"),usage_provider("foreign")]}),
    );
    let expected = reply(
        "usage_overview",
        json!({"project_alias":PROJECT,"providers":[usage_provider("agy-plan-v1")]}),
    );
    let refresh = reply(
        "usage_refresh_queued",
        json!({"project_alias":PROJECT,"refresh_id":TASK,"profiles":["agy-plan-v1"],"coalesced":true}),
    );
    let worker = backend(upstream, vec![(200, overview), (202, refresh.clone())]);
    assert_reply(
        &host,
        "ide.usage.overview",
        common("usage_overview"),
        &auth,
        200,
        expected,
    );
    let mut request = common("usage_refresh");
    request["agent_profile"] = json!("agy-plan-v1");
    assert_reply(&host, "ide.usage.refresh", request, &auth, 202, refresh);
    let calls = worker.join().unwrap();
    assert_eq!(calls.len(), 2);
    assert!(calls
        .iter()
        .all(|c| c["kind"].as_str().unwrap().starts_with("usage_")));
}

#[test]
fn usage_grants_and_refresh_scope_are_checked_before_io() {
    let files = Files::new();
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = configured_usage(&files, &upstream);
    let auth = authenticate(&host);
    for kind in ["usage_overview", "usage_detail", "usage_refresh"] {
        let mut request = common(kind);
        request["project_alias"] = json!("foreign");
        if kind != "usage_overview" {
            request["agent_profile"] = json!("agy-plan-v1");
        }
        let dest = format!("ide.usage.{}", kind.strip_prefix("usage_").unwrap());
        assert_reply(&host, &dest, request, &auth, 403, usage_failure("denied"));
    }
    for alias in [json!(null), json!("foreign")] {
        let mut request = common("usage_refresh");
        request["agent_profile"] = alias;
        assert_reply(
            &host,
            "ide.usage.refresh",
            request,
            &auth,
            403,
            usage_failure("denied"),
        );
    }
    assert!(exchange(
        &host,
        post(&host, "ide.usage.overview", common("usage_overview"), "")
    )
    .starts_with("HTTP/1.1 401 "));
    no_calls(&upstream);
}

#[test]
fn agents_and_legacy_mail_entries_redirect_in_the_same_document_and_usage_is_default_off() {
    let files = Files::new();
    let (host, _) = host(&files);
    let auth = authenticate(&host);
    for path in ["/agents", "/agents/", "/mail", "/mail/"] {
        for method in ["GET", "HEAD"] {
            let response = exchange(
                &host,
                format!(
                    "{method} {path} HTTP/1.1\r\nHost: {}\r\n\r\n",
                    host.local_addr().unwrap()
                ),
            );
            assert!(response.starts_with("HTTP/1.1 302 "));
            assert!(response.contains("Location: /#agents\r\n"));
            assert!(response.ends_with("\r\n\r\n"));
        }
        let denied = exchange(
            &host,
            format!(
                "POST {path} HTTP/1.1\r\nHost: {}\r\nContent-Length: 0\r\n\r\n",
                host.local_addr().unwrap()
            ),
        );
        assert!(denied.starts_with("HTTP/1.1 405 "));
        assert!(denied.contains("Allow: GET, HEAD\r\n"));
        assert!(!denied.contains("Location:"));
    }
    assert_reply(
        &host,
        "ide.usage.overview",
        common("usage_overview"),
        &auth,
        503,
        usage_failure("unavailable"),
    );
    assert_reply(
        &host,
        "ide.usage.unknown",
        common("usage_unknown"),
        &auth,
        404,
        usage_failure("not_found"),
    );
}

fn plan_decision(decision: &str) -> Value {
    let mut request = task_request("work_plan_decide");
    for (key,value) in json!({"expected_revision":4,"plan_attempt_id":OTHER,"plan_sha256":"c".repeat(64),
        "decision":decision,"agent_profile":"agy-plan-v1","idempotency_key":format!("plan-{decision}"),"note":"Include failure-path tests."}).as_object().unwrap() {
        request[key]=value.clone();
    }
    request
}
fn plan_decided(decision: &str) -> Value {
    reply(
        "work_plan_decided",
        json!({"project_alias":PROJECT,"task_id":TASK,"base_revision":4,"revision":5,
        "status":if decision=="cancel" {"cancelled"} else {"queued"},
        "mode":if decision=="resume" {"implement"} else {"plan"}}),
    )
}
#[test]
fn plan_decision_admission_requires_target_mode_but_cancel_needs_no_profile_execution_grant() {
    let files = Files::new();
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = configured(&files, &upstream);
    let auth = authenticate(&host);
    assert_reply(
        &host,
        "ide.work.plan.decide",
        plan_decision("resume"),
        &auth,
        403,
        failure("denied"),
    );
    no_calls(&upstream);
    let mut invalid = plan_decision("revise");
    invalid["note"] = json!(" ");
    assert_reply(
        &host,
        "ide.work.plan.decide",
        invalid,
        &auth,
        400,
        failure("invalid_request"),
    );
    no_calls(&upstream);
    let mut cancel = plan_decision("cancel");
    cancel["agent_profile"] = json!("removed-profile");
    let worker = backend(upstream, vec![(200, plan_decided("cancel"))]);
    assert_reply(
        &host,
        "ide.work.plan.decide",
        cancel,
        &auth,
        200,
        plan_decided("cancel"),
    );
    let calls = worker.join().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["agent_profile"], "removed-profile");
}
#[test]
fn plan_decisions_keep_the_exact_intent_and_replay_without_a_stale_saved_plan_precheck() {
    let files = Files::new();
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut value = config(&files);
    let mut grants = settings(&files, &upstream);
    grants.allowed_modes.push(WorkMode::Implement);
    value.work = Some(grants);
    let host = host_with_config(value).0;
    let auth = authenticate(&host);
    let responses = vec![
        (202, plan_decided("resume")),
        (202, plan_decided("resume")),
        (202, plan_decided("revise")),
    ];
    let worker = backend(upstream, responses);
    for decision in ["resume", "resume", "revise"] {
        assert_reply(
            &host,
            "ide.work.plan.decide",
            plan_decision(decision),
            &auth,
            202,
            plan_decided(decision),
        );
    }
    let calls = worker.join().unwrap();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0], calls[1]);
    assert!(calls.iter().all(|r| r["kind"] == "work_plan_decide"));
    assert_eq!(calls[0]["plan_sha256"], "c".repeat(64));
}
#[test]
fn work_publication_projection_rejects_an_arbitrary_href_before_returning_it_to_the_browser() {
    let files = Files::new();
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = configured(&files, &upstream);
    let auth = authenticate(&host);
    let mut safe = opened();
    safe["event"]["task"]["publication"] = json!({"status":"published",
        "pr_url":"https://github.com/roachmaster/homelab/pull/42","commit_sha":"e".repeat(40),"branch":"forge/task-fixture","summary":"Checks passed."});
    let mut unsafe_reply = safe.clone();
    unsafe_reply["event"]["task"]["publication"]["pr_url"] = json!("javascript:alert(1)");
    let worker = backend(upstream, vec![(200, unsafe_reply), (200, safe.clone())]);
    assert_reply(
        &host,
        "ide.work.get",
        task_request("work_get"),
        &auth,
        503,
        failure("unavailable"),
    );
    assert_reply(
        &host,
        "ide.work.get",
        task_request("work_get"),
        &auth,
        200,
        safe,
    );
    assert_eq!(worker.join().unwrap().len(), 2);
}

fn review_decision(decision: &str) -> Value {
    let mut value = task_request("work_review_decide");
    value["expected_revision"] = json!(4);
    value["review_id"] = json!(OTHER);
    value["decision"] = json!(decision);
    value["agent_profile"] = json!("agy-plan-v1");
    value["note"] = json!("Owner-reviewed compiler evidence");
    value["idempotency_key"] = json!("review-intent");
    value
}

fn verification_retry_receipt() -> Value {
    reply(
        "work_review_decided",
        json!({"project_alias":PROJECT,"task_id":TASK,"base_revision":4,"revision":5,
            "status":"awaiting_review","review_id":"90b8e250-6824-4ef9-af75-078389e71960"}),
    )
}

#[test]
fn review_infrastructure_retry_relays_new_review_once_through_authenticated_gateway() {
    let files = Files::new();
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = configured(&files, &upstream);
    let auth = authenticate(&host);
    let mut request = review_decision("retry_infrastructure");
    request["findings"] = json!([]);
    request["verified_finding_ids"] = json!([]);
    let receipt = verification_retry_receipt();
    let worker = backend(upstream, vec![(202, receipt.clone())]);
    assert_reply(
        &host,
        "ide.work.review.decide",
        request.clone(),
        &auth,
        202,
        receipt,
    );
    assert_eq!(worker.join().unwrap(), vec![request]);
}

#[test]
fn review_infrastructure_retry_rejects_wrong_scope_revision_identity_and_repair_receipts() {
    let files = Files::new();
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = configured(&files, &upstream);
    let auth = authenticate(&host);
    let request = review_decision("retry_infrastructure");
    let invalid: Vec<_> = [
        ("project_alias", json!("foreign")),
        ("task_id", json!(OTHER)),
        ("base_revision", json!(3)),
        ("revision", json!(4)),
        ("revision", json!(6)),
        ("review_id", json!(OTHER)),
        ("review_id", json!("not-a-uuid")),
        ("review_id", json!("90B8E250-6824-4EF9-AF75-078389E71960")),
        ("review_id", Value::Null),
        (
            "repair_task_id",
            json!("90b8e250-6824-4ef9-af75-078389e71960"),
        ),
        ("status", json!("running")),
        ("status", json!("completed")),
    ]
    .into_iter()
    .map(|(key, value)| {
        let mut receipt = verification_retry_receipt();
        receipt["event"][key] = value;
        (202, receipt)
    })
    .collect();
    let count = invalid.len();
    let worker = backend(upstream, invalid);
    for _ in 0..count {
        assert_reply(
            &host,
            "ide.work.review.decide",
            request.clone(),
            &auth,
            503,
            failure("unavailable"),
        );
    }
    assert_eq!(worker.join().unwrap(), vec![request; count]);
}

#[test]
fn nonexecution_review_controls_survive_removed_profile_and_implementation_grant() {
    let files = Files::new();
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = configured(&files, &upstream);
    let auth = authenticate(&host);
    let mut repair = review_decision("repair");
    repair["agent_profile"] = json!("removed-profile");
    assert_reply(
        &host,
        "ide.work.review.decide",
        repair,
        &auth,
        403,
        failure("denied"),
    );
    no_calls(&upstream);
    let mut foreign = review_decision("approve");
    foreign["project_alias"] = json!("ungranted-project");
    assert_reply(
        &host,
        "ide.work.review.decide",
        foreign,
        &auth,
        403,
        failure("denied"),
    );
    no_calls(&upstream);
    let receipt = reply(
        "work_review_decided",
        json!({"project_alias":PROJECT,"task_id":TASK,"base_revision":4,"revision":5,"status":"awaiting_review","review_id":OTHER}),
    );
    let retried = verification_retry_receipt();
    let publication = reply(
        "work_publication_retry_queued",
        json!({"project_alias":PROJECT,"task_id":TASK,"base_revision":4,"revision":5,"status":"awaiting_review","publication_id":OTHER}),
    );
    let worker = backend(
        upstream,
        vec![
            (200, receipt.clone()),
            (200, retried.clone()),
            (200, receipt.clone()),
            (202, publication.clone()),
        ],
    );
    for decision in ["approve", "retry_infrastructure", "escalate"] {
        let mut request = review_decision(decision);
        request["agent_profile"] = json!("removed-profile");
        assert_reply(
            &host,
            "ide.work.review.decide",
            request,
            &auth,
            200,
            if decision == "retry_infrastructure" {
                retried.clone()
            } else {
                receipt.clone()
            },
        );
    }
    let mut retry = task_request("work_publication_retry");
    for (key,value) in json!({"expected_revision":4,"publication_id":OTHER,"candidate_commit":"e".repeat(40),"note":"Retry the same artifact","idempotency_key":"publication-retry"}).as_object().unwrap() { retry[key]=value.clone(); }
    assert_reply(
        &host,
        "ide.work.publication.retry",
        retry,
        &auth,
        202,
        publication,
    );
    let calls = worker.join().unwrap();
    assert_eq!(calls.len(), 4);
    assert!(
        calls.iter().all(|call| call["kind"] != "work_get"),
        "nonexecution controls do not perform a model-grant precheck"
    );
}
#[test]
fn review_repair_rechecks_the_saved_implementation_mode_before_mutation() {
    let files = Files::new();
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut value = config(&files);
    let mut grants = settings(&files, &upstream);
    grants.allowed_modes.push(WorkMode::Implement);
    value.work = Some(grants);
    let host = host_with_config(value).0;
    let auth = authenticate(&host);
    let worker = backend(upstream, vec![(200, opened())]);
    assert_reply(
        &host,
        "ide.work.review.decide",
        review_decision("repair"),
        &auth,
        403,
        failure("denied"),
    );
    let calls = worker.join().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["kind"], "work_get");
}

#[test]
fn autonomous_submission_forwards_exact_policy_without_receipt_stranding_precheck() {
    let files = Files::new();
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = configured(&files, &upstream);
    let auth = authenticate(&host);
    let mut request = submit();
    request["workflow_policy_digest"] = json!("c".repeat(64));
    let worker = backend(upstream, vec![(202, receipt()), (202, receipt())]);
    for _ in 0..2 {
        assert_reply(
            &host,
            "ide.work.submit",
            request.clone(),
            &auth,
            202,
            receipt(),
        );
    }
    let calls = worker.join().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0], calls[1]);
    assert_eq!(calls[0]["workflow_policy_digest"], "c".repeat(64));
    assert!(calls.iter().all(|call| call["kind"] == "work_submit"));
}

#[test]
fn cicd_stage_log_admission_bounds_and_catalog_branch_filtering() {
    let files = Files::new();
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = configured(&files, &upstream);
    let auth = authenticate(&host);

    let corr = "99999999-9999-4999-8999-999999999999";
    let action = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let valid_req = json!({
        "kind": "work_cicd_stage_log",
        "request_id": "request-1",
        "project_alias": PROJECT,
        "task_id": TASK,
        "correlation_id": corr,
        "action_id": action,
        "stage_id": "unit-tests",
        "view": "console",
        "limit_bytes": 4096
    });
    let log_text = "running 3 tests\ntest result: ok. 3 passed; 0 failed; 0 ignored;";
    let valid_page = json!({
        "kind": "work_cicd_stage_log_page",
        "request_id": "request-1",
        "project_alias": PROJECT,
        "task_id": TASK,
        "correlation_id": corr,
        "action_id": action,
        "stage_id": "unit-tests",
        "view": "console",
        "content": log_text,
        "truncated": false,
        "total_bytes": log_text.len(),
        "byte_offset": 0,
        "next_cursor": null,
        "prev_cursor": null,
        "tests_passed": 3,
        "tests_failed": 0,
        "tests_skipped": 0,
        "test_cases": [],
        "error_excerpt": null
    });
    let catalog_raw = json!({
        "kind": "work_catalog",
        "request_id": "request-1",
        "projects": [
            {"alias": PROJECT, "label": "Workspace", "base_revision": "a".repeat(40)},
            {"alias": "other-project", "label": "Other", "base_revision": "a".repeat(40)}
        ],
        "profiles": [
            {"alias": "agy-plan-v1", "label": "AGY", "backend": "antigravity", "model": "gemini", "modes": ["plan", "review"], "branch": "forge/agent/agy-plan-v1"},
            {"alias": "other-profile", "label": "Other", "backend": "codex", "model": "gpt", "modes": ["plan"], "branch": "forge/agent/other-profile"}
        ],
        "worker_status": "ready",
        "observed_at": "2026-11-19T18:00:00Z",
        "agent_branches": [
            {
                "project_alias": PROJECT,
                "agent_profile": "agy-plan-v1",
                "branch_name": "forge/agent/agy-plan-v1",
                "branch_scope": "branch/forge-agent-agy-plan-v1-0123456789abcdef",
                "sync_status": "synced_with_main",
                "cache_status": "hit_branch",
                "reservation_status": "idle",
                "reservation_epoch": 1
            },
            {
                "project_alias": "other-project",
                "agent_profile": "agy-plan-v1",
                "branch_name": "forge/agent/agy-plan-v1",
                "branch_scope": "branch/forge-agent-agy-plan-v1-0123456789abcdef",
                "sync_status": "unknown",
                "cache_status": "unknown",
                "reservation_status": "idle",
                "reservation_epoch": 0
            },
            {
                "project_alias": PROJECT,
                "agent_profile": "other-profile",
                "branch_name": "forge/agent/other-profile",
                "branch_scope": "branch/forge-agent-other-profile-0123456789abcdef",
                "sync_status": "unknown",
                "cache_status": "unknown",
                "reservation_status": "idle",
                "reservation_epoch": 0
            }
        ]
    });
    let valid_page_env = json!({"protocol_version": 1, "event": valid_page});
    let catalog_env = json!({"protocol_version": 1, "event": catalog_raw});
    let worker = backend(
        upstream,
        vec![(200, valid_page_env.clone()), (200, catalog_env)],
    );

    // Oversized limit_bytes -> rejected before runner I/O
    let mut oversized = valid_req.clone();
    oversized["limit_bytes"] = json!(65_536);
    assert_reply(
        &host,
        "ide.work.cicd.stage_log",
        oversized,
        &auth,
        400,
        failure("invalid_request"),
    );
    // Unauthorized project -> rejected before runner I/O
    let mut denied_proj = valid_req.clone();
    denied_proj["project_alias"] = json!("other-project");
    assert_reply(
        &host,
        "ide.work.cicd.stage_log",
        denied_proj,
        &auth,
        403,
        failure("denied"),
    );

    // Valid stage log request -> forwarded and validated
    assert_reply(
        &host,
        "ide.work.cicd.stage_log",
        valid_req,
        &auth,
        200,
        valid_page_env,
    );

    // Catalog filters agent_branches to allowed_projects & allowed_profiles
    let cat_req = json!({"kind": "work_catalog", "request_id": "request-1"});
    let reply = exchange(&host, post(&host, "ide.work.catalog", cat_req, &auth));
    assert!(reply.starts_with("HTTP/1.1 200 "));
    let body: Value = serde_json::from_str(reply.split("\r\n\r\n").nth(1).unwrap()).unwrap();
    let branches = body["event"]["agent_branches"].as_array().unwrap();
    assert_eq!(branches.len(), 1);
    assert_eq!(branches[0]["project_alias"], PROJECT);
    assert_eq!(branches[0]["agent_profile"], "agy-plan-v1");

    let calls = worker.join().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0]["kind"], "work_cicd_stage_log");
    assert_eq!(calls[1]["kind"], "work_catalog");
}
