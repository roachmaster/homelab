//! Unit tests for the declarative Forge Studio ViewModel, worker cell, and
//! `forge-ui-web` asset bundle emitters.

use super::{
    worker_cell, ProjectKey, StudioArtifact, StudioBuild, StudioBuildEvent, StudioCheckpoint,
    StudioEvent, StudioModel, StudioProject, SubmitIntent, SubmitTarget,
};
use forge_ui::{
    FailureKind, FrameError, InputFrame, RenderView, ViewModelBindings, WasmModel, MAX_JS_INTEGER,
    PROTOCOL_VERSION,
};

fn rev(c: char) -> String {
    c.to_string().repeat(40)
}

fn sha(c: char) -> String {
    c.to_string().repeat(64)
}

fn sample_build_id() -> String {
    "12345678-1234-4234-8234-123456789abc".into()
}

fn sample_projects() -> Vec<StudioProject> {
    vec![
        StudioProject {
            node: "lab".into(),
            project: "scout".into(),
            revision: rev('a'),
            profiles: vec!["static-web".into(), "release".into()],
        },
        StudioProject {
            node: "lab".into(),
            project: "arena".into(),
            revision: rev('b'),
            profiles: vec!["debug".into()],
        },
    ]
}

fn dispatch(cell: &super::StudioWorkerCell, event: StudioEvent) -> serde_json::Value {
    let bytes = serde_json::to_vec(&InputFrame {
        now_ms: 1_000,
        event,
    })
    .unwrap();
    let reply = cell.dispatch_bytes(&bytes).expect("bounded output");
    serde_json::from_slice(&reply).unwrap()
}

#[test]
fn studio_lifecycle_drives_worker_cell_submit_poll_cancel_and_preview() {
    let cell = worker_cell();
    assert_eq!(super::StudioWorkerCell::abi_version(), 19);

    let resumed = dispatch(&cell, StudioEvent::Resume {});
    assert_eq!(resumed["protocol_version"], PROTOCOL_VERSION);
    assert_eq!(resumed["effects"][0]["kind"], "resume");
    let resume_id = resumed["effects"][0]["request_id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Paired ignores IDE catalog fields and triggers game_project_list.
    let paired_raw = serde_json::json!({
        "now_ms": 1_010,
        "event": {
            "kind": "paired",
            "request_id": resume_id,
            "catalog": {"session_epoch": "ignored-by-studio"}
        }
    });
    let paired_bytes = cell
        .dispatch_bytes(&serde_json::to_vec(&paired_raw).unwrap())
        .unwrap();
    let paired: serde_json::Value = serde_json::from_slice(&paired_bytes).unwrap();
    assert_eq!(paired["effects"][0]["kind"], "game_project_list");
    let list_id = paired["effects"][0]["request_id"]
        .as_str()
        .unwrap()
        .to_owned();

    let listed = dispatch(
        &cell,
        StudioEvent::ProjectsListed {
            request_id: list_id,
            projects: sample_projects(),
        },
    );
    assert_eq!(listed["error"], serde_json::Value::Null);
    assert_eq!(
        listed["view"]["choices"][0]["options"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(listed["view"]["inputs"][0]["value"], rev('a'));

    // Invalid revision is rejected before dispatching.
    let _ = dispatch(
        &cell,
        StudioEvent::SetRevision {
            value: "short".into(),
        },
    );
    let bad_submit = dispatch(
        &cell,
        StudioEvent::SubmitBuild {
            idempotency_key: "key-1".into(),
        },
    );
    assert!(bad_submit["effects"].as_array().unwrap().is_empty());
    assert_eq!(
        bad_submit["view"]["texts"][0]["text"],
        "Enter the full 40-character commit revision."
    );

    // Valid revision submits with idempotency key and emits checkpoint.
    let _ = dispatch(&cell, StudioEvent::SetRevision { value: rev('c') });
    let submitted_req = dispatch(
        &cell,
        StudioEvent::SubmitBuild {
            idempotency_key: "key-2".into(),
        },
    );
    assert_eq!(submitted_req["effects"][0]["kind"], "game_build_submit");
    assert_eq!(submitted_req["effects"][0]["idempotency_key"], "key-2");
    assert_eq!(submitted_req["checkpoint"]["intent"]["key"], "key-2");
    let submit_id = submitted_req["effects"][0]["request_id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Retry after transient failure reuses the same idempotency key for identical target.
    let failed = dispatch(
        &cell,
        StudioEvent::GameFailed {
            request_id: submit_id,
            code: "capacity".into(),
        },
    );
    assert_eq!(
        failed["view"]["texts"][0]["text"],
        "Studio is busy. Try again shortly."
    );
    let retried = dispatch(
        &cell,
        StudioEvent::SubmitBuild {
            idempotency_key: "key-3-should-not-replace".into(),
        },
    );
    assert_eq!(retried["effects"][0]["idempotency_key"], "key-2");
    let retry_id = retried["effects"][0]["request_id"]
        .as_str()
        .unwrap()
        .to_owned();

    let queued_build = StudioBuild {
        build_id: sample_build_id(),
        project: ProjectKey {
            node: "lab".into(),
            project: "scout".into(),
        },
        revision: rev('c'),
        profile: "static-web".into(),
        state: "running".into(),
        events: vec![StudioBuildEvent {
            sequence: 1,
            state: "queued".into(),
        }],
        artifact: None,
    };
    let accepted = dispatch(
        &cell,
        StudioEvent::BuildSubmitted {
            request_id: retry_id,
            build: queued_build,
        },
    );
    assert_eq!(accepted["view"]["texts"][0]["text"], "Building");
    assert_eq!(accepted["effects"][0]["kind"], "schedule_poll");
    let build_rev = accepted["effects"][0]["build_revision"].as_u64().unwrap();

    // Poll transitions to completed with artifact and stops polling.
    let poll_req = dispatch(
        &cell,
        StudioEvent::PollBuild {
            build_revision: build_rev,
        },
    );
    assert_eq!(poll_req["effects"][0]["kind"], "game_build_get");
    let poll_id = poll_req["effects"][0]["request_id"]
        .as_str()
        .unwrap()
        .to_owned();

    let ready_build = StudioBuild {
        build_id: sample_build_id(),
        project: ProjectKey {
            node: "lab".into(),
            project: "scout".into(),
        },
        revision: rev('c'),
        profile: "static-web".into(),
        state: "succeeded".into(),
        events: vec![
            StudioBuildEvent {
                sequence: 1,
                state: "queued".into(),
            },
            StudioBuildEvent {
                sequence: 2,
                state: "succeeded".into(),
            },
        ],
        artifact: Some(StudioArtifact {
            sha256: sha('d'),
            bytes: 4096,
            preview_url: "https://preview.example.invalid/build/1".into(),
        }),
    };
    let done = dispatch(
        &cell,
        StudioEvent::BuildStatus {
            request_id: poll_id,
            build: ready_build,
        },
    );
    assert_eq!(done["view"]["texts"][0]["text"], "Ready");
    assert!(done["effects"].as_array().unwrap().is_empty());

    // Open preview fetches signed artifact URL and emits Navigate effect.
    let preview_req = dispatch(&cell, StudioEvent::OpenPreview {});
    assert_eq!(preview_req["effects"][0]["kind"], "game_artifact_get");
    let artifact_id = preview_req["effects"][0]["request_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let navigated = dispatch(
        &cell,
        StudioEvent::ArtifactOpened {
            request_id: artifact_id,
            artifact: StudioArtifact {
                sha256: sha('d'),
                bytes: 4096,
                preview_url: "https://preview.example.invalid/build/1?sig=ok".into(),
            },
        },
    );
    assert_eq!(navigated["effects"][0]["kind"], "navigate");
    assert_eq!(
        navigated["effects"][0]["url"],
        "https://preview.example.invalid/build/1?sig=ok"
    );
}

#[test]
fn checkpoint_restores_selection_intent_and_build_poll_after_projects_load() {
    let cell = worker_cell();
    let saved = StudioCheckpoint {
        project: ProjectKey {
            node: "lab".into(),
            project: "arena".into(),
        },
        profile: "debug".into(),
        revision: rev('e'),
        build_id: Some(sample_build_id()),
        intent: Some(SubmitIntent {
            target: SubmitTarget {
                project: ProjectKey {
                    node: "lab".into(),
                    project: "arena".into(),
                },
                profile: "debug".into(),
                revision: rev('e'),
            },
            key: "saved-intent-key".into(),
        }),
    };
    let _ = dispatch(&cell, StudioEvent::RestoreCheckpoint { checkpoint: saved });
    let resumed = dispatch(&cell, StudioEvent::Resume {});
    let resume_id = resumed["effects"][0]["request_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let paired = dispatch(
        &cell,
        StudioEvent::Paired {
            request_id: resume_id,
        },
    );
    let list_id = paired["effects"][0]["request_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let listed = dispatch(
        &cell,
        StudioEvent::ProjectsListed {
            request_id: list_id,
            projects: sample_projects(),
        },
    );
    assert_eq!(listed["view"]["choices"][0]["value"], "1");
    assert_eq!(listed["view"]["inputs"][0]["value"], rev('e'));
    assert_eq!(listed["effects"][0]["kind"], "game_build_get");
    assert_eq!(listed["effects"][0]["build_id"], sample_build_id());
}

#[test]
fn model_enforces_clock_bounds_and_handles_resume_network_failure() {
    let mut model = StudioModel::default();
    let initial = model.render_view();
    assert!(initial
        .texts()
        .iter()
        .any(|binding| binding.id == "studio-status"));
    assert!(initial
        .texts()
        .iter()
        .any(|binding| { binding.id == "studio-preview-expiry" && binding.text.is_empty() }));
    assert!(initial
        .visibility()
        .iter()
        .any(|binding| { binding.id == "studio-preview-expiry" && !binding.visible }));
    assert_eq!(initial.choices().len(), 2);

    let bad = InputFrame {
        now_ms: MAX_JS_INTEGER + 1,
        event: StudioEvent::Resume {},
    };
    assert_eq!(
        model.dispatch_frame(bad).unwrap_err(),
        FrameError::InvalidClock
    );

    let resumed = model
        .dispatch_frame(InputFrame {
            now_ms: 100,
            event: StudioEvent::Resume {},
        })
        .unwrap();
    let req_id = match &resumed.effects[0] {
        super::StudioEffect::Resume { request_id } => request_id.clone(),
        other => panic!("unexpected effect: {other:?}"),
    };
    let failed = model
        .dispatch_frame(InputFrame {
            now_ms: 200,
            event: StudioEvent::NetworkFailed {
                request_id: req_id,
                category: FailureKind::Denied,
            },
        })
        .unwrap();
    assert_eq!(
        failed.view.texts()[0].text,
        "Sign in to Forge IDE, then reopen Studio."
    );
}

#[cfg(feature = "build-assets")]
mod asset_bundle_tests {
    use super::StudioModel;
    use crate::ui::page::{
        render_studio_shell, studio_mount, STUDIO_ASSET_PREFIX, STUDIO_CHECKPOINT_KEY, STUDIO_THEME,
    };
    use forge_ui::{RenderView, ViewModelBindings};
    use forge_ui_web::Theme;

    #[test]
    fn studio_page_builds_deterministically_and_declares_every_view_binding_id() {
        assert!(Theme::parse(STUDIO_THEME).is_ok());
        assert_eq!(studio_mount().asset_prefix, STUDIO_ASSET_PREFIX);
        assert_eq!(
            studio_mount().checkpoint_key.as_deref(),
            Some(STUDIO_CHECKPOINT_KEY)
        );

        let first = render_studio_shell().expect("first Studio bundle");
        let second = render_studio_shell().expect("second Studio bundle");
        assert_eq!(first, second);
        assert_eq!(first.len(), 4);

        let html = std::str::from_utf8(&first["index.html"]).unwrap();
        assert!(!html.contains("data-workspace-navigation-cache"));
        assert!(html.contains("data-worker=\"/studio/worker.js\""));
        assert!(html.contains("data-checkpoint-key=\"forge.studio.workspace\""));
        assert!(html.contains("href=\"/studio/style.css\""));
        assert!(html.contains("src=\"/studio/main.js\""));
        assert!(html.contains("class=\"fg-brand-link\" href=\"/home\""));
        assert!(!html.contains("onclick="));
        assert!(!html.contains("<style"));

        let view = StudioModel::default().render_view();
        for id in view
            .texts()
            .iter()
            .map(|item| item.id)
            .chain(view.visibility().iter().map(|item| item.id))
            .chain(view.choices().iter().map(|item| item.id))
            .chain(view.inputs.iter().map(|item| item.id))
            .chain(view.buttons.iter().map(|item| item.id))
            .chain(view.timelines.iter().map(|item| item.id))
        {
            assert!(
                html.contains(&format!("id=\"{id}\"")),
                "missing declared DOM target for Studio view binding `{id}`"
            );
        }

        let main = std::str::from_utf8(&first["main.js"]).unwrap();
        assert!(!main.contains("fetch("));
        assert!(!main.contains("eval("));

        let worker = std::str::from_utf8(&first["worker.js"]).unwrap();
        assert!(worker.contains("const WASM_PATH=\"/studio/app.wasm\";"));
        assert!(worker.contains("game.project.list"));
        assert!(worker.contains("game.build.submit"));
        assert!(worker.contains("game.build.get"));
        assert!(worker.contains("game.build.cancel"));
        assert!(worker.contains("game.artifact.get"));
        assert!(worker.contains("ui.session.resume"));
    }
}
