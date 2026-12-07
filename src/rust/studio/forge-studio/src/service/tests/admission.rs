//! Tests Studio admission and response rendering with scripted store calls.

#[cfg(feature = "server")]
use std::cell::RefCell;
#[cfg(feature = "server")]
use std::collections::VecDeque;
#[cfg(feature = "server")]
use std::path::PathBuf;

#[cfg(feature = "server")]
use forge_core::io_client::IoClient;
#[cfg(feature = "server")]
use serde_json::{json, Value};

use super::super::*;
#[cfg(feature = "server")]
use crate::artifact;
#[cfg(feature = "server")]
use crate::boot::{StudioStoreRequest, StudioStoreResponse};
#[cfg(feature = "server")]
use crate::store::{BuildRow, Store, StoreError};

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

#[cfg(feature = "server")]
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
#[cfg(feature = "server")]
fn studio_project(project: &str, revision: &str) -> Value {
    json!({
        "node": "local",
        "project": project,
        "revision": revision,
        "repository": "/owned/repository",
        "directory": "dist",
    })
}

#[cfg(feature = "server")]
fn studio_with_catalog(projects: Vec<Value>) -> Service {
    Service {
        store: Store::new("offline test: no database access".into()),
        catalog: Catalog::load(&json!({"projects": projects})).unwrap(),
        preview_origin: "https://preview.invalid".into(),
        signing_key: b"test-credential-for-preview-rendering".to_vec(),
    }
}

#[cfg(feature = "server")]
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

#[cfg(feature = "server")]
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
            .expect_err("admission must reject the mismatched field");
        assert_eq!(
            (rejection.status, rejection.code.as_str()),
            (400, "invalid_request")
        );
    }
    let mut missing = request;
    missing["project"]["project"] = json!("undeclared");
    let rejection = service
        .dispatch("game.build.submit", "req", &missing)
        .expect_err("undeclared project");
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
            .expect_err("invalid cursor");
        assert_eq!(
            (rejected.status, rejected.code.as_str()),
            (400, "invalid_request")
        );
    }
}

#[cfg(feature = "server")]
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

#[cfg(feature = "server")]
const BUILD: &str = "12345678-1234-1234-1234-123456789012";

#[cfg(feature = "server")]
type StoreStep = (StudioStoreRequest, Result<StudioStoreResponse, StoreError>);

#[cfg(feature = "server")]
#[derive(Default)]
struct ScriptedStore(RefCell<VecDeque<StoreStep>>);

#[cfg(feature = "server")]
impl IoClient for ScriptedStore {
    type Request = StudioStoreRequest;
    type Response = StudioStoreResponse;
    type Error = StoreError;

    fn execute(&self, request: StudioStoreRequest) -> Result<StudioStoreResponse, StoreError> {
        let (expected, reply) = self
            .0
            .borrow_mut()
            .pop_front()
            .expect("unexpected store call");
        assert_eq!(request, expected);
        reply
    }
}

#[cfg(feature = "server")]
fn scripted_service(steps: impl IntoIterator<Item = StoreStep>) -> Service<ScriptedStore> {
    let declared = studio_with_catalog(vec![studio_project("alpha", &"a".repeat(40))]);
    Service {
        store: ScriptedStore(RefCell::new(steps.into_iter().collect())),
        catalog: declared.catalog,
        preview_origin: declared.preview_origin,
        signing_key: declared.signing_key,
    }
}

#[cfg(feature = "server")]
fn row(state: &str, sequence: i32) -> BuildRow {
    BuildRow {
        build_id: BUILD.into(),
        node_alias: "local".into(),
        project_alias: "alpha".into(),
        revision: "a".repeat(40),
        profile: PROFILE.into(),
        source_recipe: "internal-recipe".into(),
        intent_key: "internal-intent".into(),
        state: state.into(),
        attempts: 1,
        attempt_token: Some("internal-attempt".into()),
        artifact_digest: None,
        artifact_bytes: None,
        events: vec![crate::store::EventRow {
            sequence,
            state: state.into(),
        }],
    }
}

#[cfg(feature = "server")]
fn status_request(after_sequence: i32) -> StudioStoreRequest {
    StudioStoreRequest::Status {
        node_alias: "local".into(),
        project_alias: "alpha".into(),
        build_id: BUILD.into(),
        after_sequence,
    }
}

#[cfg(feature = "server")]
fn build_request(kind: &str) -> Value {
    json!({"kind":kind,"request_id":"wire-1",
        "project":{"node":"local","project":"alpha"},"build_id":BUILD})
}

#[cfg(feature = "server")]
#[test]
fn dispatch_binds_build_intent_and_catalog_revision_before_rendering_the_receipt() {
    let revision = "a".repeat(40);
    let service = scripted_service([(
        StudioStoreRequest::Submit {
            project: ("local".into(), "alpha".into()),
            revision: revision.clone(),
            profile: PROFILE.into(),
            intent: "fixture-submit".into(),
            max_builds: 256,
            approved_revision: revision.clone(),
            source_recipe: artifact::sha256_hex(
                br#"[1, "static-web", "/owned/repository", "dist"]"#,
            ),
        },
        Ok(StudioStoreResponse::Build(Some(row("queued", 1)))),
    )]);
    let (status, receipt) = service
        .dispatch(
            "game.build.submit",
            "wire-1",
            &json!({"kind":"game_build_submit","request_id":"wire-1",
            "project":{"node":"local","project":"alpha"},"revision":revision,
            "profile":"static-web","idempotency_key":"fixture-submit"}),
        )
        .unwrap_or_else(|error| panic!("submit rejected: {}", error.code));
    assert_eq!(status, 202);
    assert_eq!(
        receipt,
        json!({"kind":"game_build_submitted","request_id":"wire-1",
        "build":{"build_id":BUILD,"project":{"node":"local","project":"alpha"},
            "revision":revision,"profile":"static-web","state":"queued",
            "events":[{"sequence":1,"state":"queued"}],"artifact":null}})
    );
    assert!(service.store.0.borrow().is_empty());
}

#[cfg(feature = "server")]
#[test]
fn dispatch_replays_status_after_the_declared_cursor_and_cancels_the_same_build() {
    let service = scripted_service([
        (
            status_request(3),
            Ok(StudioStoreResponse::Build(Some(row("building", 4)))),
        ),
        (
            StudioStoreRequest::Cancel {
                project: ("local".into(), "alpha".into()),
                build_id: BUILD.into(),
            },
            Ok(StudioStoreResponse::Build(Some(row("cancelled", 5)))),
        ),
    ]);
    let mut status_request = build_request("game_build_get");
    status_request["after_sequence"] = json!(3);
    let (status, body) = service
        .dispatch("game.build.get", "wire-1", &status_request)
        .unwrap_or_else(|error| panic!("status rejected: {}", error.code));
    assert_eq!(status, 200);
    assert_eq!(body["kind"], "game_build_status");
    assert_eq!(
        body["build"]["events"],
        json!([{"sequence":4,"state":"building"}])
    );
    let (status, body) = service
        .dispatch(
            "game.build.cancel",
            "wire-1",
            &build_request("game_build_cancel"),
        )
        .unwrap_or_else(|error| panic!("cancel rejected: {}", error.code));
    assert_eq!(status, 200);
    assert_eq!(body["kind"], "game_build_cancelled");
    assert_eq!(
        body["build"]["events"],
        json!([{"sequence":5,"state":"cancelled"}])
    );
    assert!(service.store.0.borrow().is_empty());
}

#[cfg(feature = "server")]
#[test]
fn dispatch_preserves_artifact_absence_and_masks_store_diagnostics() {
    let digest = "d".repeat(64);
    let mut completed = row("succeeded", 2);
    completed.artifact_digest = Some(digest.clone());
    completed.artifact_bytes = Some(24);
    let service = scripted_service([
        (
            status_request(0),
            Ok(StudioStoreResponse::Build(Some(row("queued", 1)))),
        ),
        (
            status_request(0),
            Err(StoreError::Db("private fixture diagnostic".into())),
        ),
        (
            status_request(0),
            Ok(StudioStoreResponse::Build(Some(completed))),
        ),
    ]);
    let request = build_request("game_artifact_get");
    for (status, code) in [(404, "not_found"), (503, "unavailable")] {
        let rejected = service
            .dispatch("game.artifact.get", "wire-1", &request)
            .expect_err("artifact lookup rejected");
        assert_eq!((rejected.status, rejected.code.as_str()), (status, code));
    }
    let (status, body) = service
        .dispatch("game.artifact.get", "wire-1", &request)
        .unwrap_or_else(|error| panic!("artifact rejected: {}", error.code));
    assert_eq!(status, 200);
    assert_eq!(body["kind"], "game_artifact_opened");
    assert_eq!(body["artifact"]["sha256"], digest);
    assert_eq!(body["artifact"]["bytes"], 24);
    assert!(service.store.0.borrow().is_empty());
}
