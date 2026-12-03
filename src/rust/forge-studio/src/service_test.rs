use super::*;

#[test]
fn strict_json_rejects_duplicates() {
    assert!(parse_strict_json(br#"{"a": 1, "a": 2}"#).is_err());
    assert!(parse_strict_json(br#"{"a": {"b": 1}, "c": [1, 2]}"#).is_ok());
    assert!(parse_strict_json(br#"{"a": 1, "\u0061": 2}"#).is_err());
}

#[test]
fn validators() {
    assert!(alias_ok("node-1.x"));
    assert!(!alias_ok("bad name"));
    assert!(revision_ok(&"a".repeat(40)));
    assert!(!revision_ok(&"A".repeat(40)));
    assert!(build_id_ok("12345678-1234-1234-1234-123456789012"));
    assert!(!build_id_ok("12345678-1234-1234-1234-12345678901"));
    assert!(intent_ok("key.1"));
    assert!(!intent_ok(""));
}

#[test]
fn source_recipe_shape() {
    let project = Project {
        node: "n".to_string(),
        project: "p".to_string(),
        revision: "a".repeat(40),
        repository: PathBuf::from("/srv/repo"),
        directory: "game".to_string(),
    };
    // Python: sha256(json.dumps([1, "static-web", "/srv/repo", "game"]))
    let expected = artifact::sha256_hex(br#"[1, "static-web", "/srv/repo", "game"]"#);
    assert_eq!(project.source_recipe(), expected);
}

// Catalog admission and receipt rendering run without a PostgreSQL fixture.
fn studio_project(project: &str, revision: &str) -> Value {
    json!({
        "node": "local",
        "project": project,
        "revision": revision,
        "repository": "/owned/repository",
        "directory": "dist",
    })
}

fn studio_with_catalog(projects: Vec<Value>) -> Service {
    Service {
        store: Store::new("offline test: no database access".into()),
        catalog: Catalog::load(&json!({"projects": projects})).unwrap(),
        preview_origin: "https://preview.invalid".into(),
        signing_key: b"test-credential-for-preview-rendering".to_vec(),
    }
}

#[test]
fn catalog_dispatch_returns_declared_projects_in_order_and_hides_local_paths() {
    let revision = "a".repeat(40);
    let service = studio_with_catalog(vec![
        studio_project("zeta", &revision),
        studio_project("alpha", &revision),
    ]);
    let (status, listed) = service
        .dispatch(
            "game.project.list",
            "list-1",
            &json!({"kind":"game_project_list","request_id":"list-1"}),
        )
        .ok()
        .expect("catalog list");
    assert_eq!(status, 200);
    let alpha =
        json!({"node":"local","project":"alpha","revision":revision,"profiles":["static-web"]});
    assert_eq!(
        listed,
        json!({
            "kind":"game_projects_listed",
            "request_id":"list-1",
            "projects":[alpha, {"node":"local","project":"zeta","revision":revision,"profiles":["static-web"]}],
        })
    );
    let (status, opened) = service
        .dispatch(
            "game.project.get",
            "get-1",
            &json!({
                "kind":"game_project_get","request_id":"get-1",
                "project":{"node":"local","project":"alpha"}
            }),
        )
        .ok()
        .expect("catalog project");
    assert_eq!(status, 200);
    assert_eq!(
        opened,
        json!({"kind":"game_project_opened","request_id":"get-1","project":alpha})
    );
}

#[test]
fn dispatch_rejects_unbound_build_before_reaching_the_store() {
    let revision = "a".repeat(40);
    let service = studio_with_catalog(vec![studio_project("alpha", &revision)]);
    let request = json!({
        "kind":"game_build_submit","request_id":"req",
        "project":{"node":"local","project":"alpha"},
        "revision":revision,"profile":"static-web","idempotency_key":"submit-1",
    });
    for (field, value) in [
        ("request_id", json!("wrong")),
        ("kind", json!("game_build_get")),
        ("project", json!({"node":"invalid node","project":"alpha"})),
        ("revision", json!("latest")),
        ("profile", json!("different")),
        ("idempotency_key", json!("")),
        ("unexpected", json!(true)),
    ] {
        let mut bad = request.clone();
        bad[field] = value;
        let rejection = service
            .dispatch("game.build.submit", "req", &bad)
            .err()
            .expect("admission must reject the mismatched field");
        assert_eq!(
            (rejection.status, rejection.code.as_str()),
            (400, "invalid_request")
        );
    }
    let mut missing = request;
    missing["project"]["project"] = json!("undeclared");
    let rejection = service
        .dispatch("game.build.submit", "req", &missing)
        .err()
        .expect("undeclared project");
    assert_eq!(
        (rejection.status, rejection.code.as_str()),
        (404, "not_found")
    );

    for cursor in [json!(-1), json!(1.5), json!(2147483648_u64)] {
        let rejected = service
            .dispatch(
                "game.build.get",
                "req",
                &json!({
                    "kind":"game_build_get","request_id":"req",
                    "project":{"node":"local","project":"alpha"},
                    "build_id":"12345678-1234-1234-1234-123456789012",
                    "after_sequence":cursor,
                }),
            )
            .err()
            .expect("invalid cursor");
        assert_eq!(
            (rejected.status, rejected.code.as_str()),
            (400, "invalid_request")
        );
    }
}

#[test]
fn build_view_binds_a_completed_artifact_to_its_preview_token() {
    let revision = "a".repeat(40);
    let service = studio_with_catalog(vec![studio_project("alpha", &revision)]);
    let mut row = BuildRow {
        build_id: "12345678-1234-1234-1234-123456789012".into(),
        node_alias: "local".into(),
        project_alias: "alpha".into(),
        revision,
        profile: PROFILE.into(),
        source_recipe: "internal-source".into(),
        intent_key: "internal-intent".into(),
        state: "queued".into(),
        attempts: 0,
        attempt_token: None,
        artifact_digest: None,
        artifact_bytes: None,
        events: vec![crate::store::EventRow {
            sequence: 1,
            state: "queued".into(),
        }],
    };
    assert!(service.build_view(&row)["artifact"].is_null());

    let digest = artifact::sha256_hex(b"preview byte fixture");
    row.state = "succeeded".into();
    row.events.push(crate::store::EventRow {
        sequence: 2,
        state: "succeeded".into(),
    });
    row.artifact_digest = Some(digest.clone());
    row.artifact_bytes = Some(20);
    let view = service.build_view(&row);
    assert_eq!(view["state"], "succeeded");
    assert_eq!(
        view["events"],
        json!([{"sequence":1,"state":"queued"},{"sequence":2,"state":"succeeded"}])
    );
    assert_eq!(view["artifact"]["sha256"], digest);
    assert_eq!(view["artifact"]["bytes"], 20);
    let preview_url = view["artifact"]["preview_url"].as_str().unwrap();
    let token = preview_url
        .strip_prefix(&format!("https://preview.invalid/preview/{digest}/"))
        .and_then(|value| value.strip_suffix("/index.html"))
        .expect("preview path bound to digest");
    assert!(artifact::valid_signature(
        &service.signing_key,
        &digest,
        token,
        None
    ));
    assert!(!artifact::valid_signature(
        &service.signing_key,
        &"0".repeat(64),
        token,
        None
    ));
}
