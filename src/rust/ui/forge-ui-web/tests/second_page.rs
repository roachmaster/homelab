//! Verify the reusable standalone status page and its generated assets.
#[path = "support/status_page.rs"]
mod status_page;
use forge_ui::{
    FailureKind, FrameError, InputFrame, RenderView, ViewModelBindings, WasmModel, MAX_JS_INTEGER,
    PROTOCOL_VERSION,
};
use forge_ui_web::WasmWorkerCell;
use status_page::{ServiceEntry, StatusEvent, StatusPageModel};

#[test]
fn second_page_model_drives_wasm_worker_cell_without_ide_crates() {
    let cell = WasmWorkerCell::<StatusPageModel>::new();
    assert_eq!(WasmWorkerCell::<StatusPageModel>::abi_version(), 19);

    let mount_bytes = serde_json::to_vec(&InputFrame {
        now_ms: 1_000,
        event: StatusEvent::Mount {},
    })
    .unwrap();
    let reply = cell.dispatch_bytes(&mount_bytes).expect("mount reply");
    let parsed: serde_json::Value = serde_json::from_slice(&reply).unwrap();
    assert_eq!(parsed["protocol_version"], PROTOCOL_VERSION);
    assert_eq!(parsed["error"], serde_json::Value::Null);
    assert_eq!(parsed["effects"][0]["kind"], "fetch_status");
    assert_eq!(parsed["effects"][0]["request_id"], "req-1");
    assert_eq!(parsed["view"]["buttons"][0]["disabled"], true);

    let loaded_bytes = serde_json::to_vec(&InputFrame {
        now_ms: 1_050,
        event: StatusEvent::SnapshotLoaded {
            request_id: "req-1".into(),
            summary_md: "## Status Update\n\nGateway is **healthy**.\n\n- gateway ok".into(),
            services: vec![
                ServiceEntry {
                    id: "gateway".into(),
                    name: "Gateway".into(),
                    healthy: true,
                    detail: "200 OK".into(),
                },
                ServiceEntry {
                    id: "worker".into(),
                    name: "Worker".into(),
                    healthy: false,
                    detail: "Queue paused".into(),
                },
            ],
        },
    })
    .unwrap();
    let loaded = cell.dispatch_bytes(&loaded_bytes).expect("snapshot reply");
    let parsed: serde_json::Value = serde_json::from_slice(&loaded).unwrap();
    assert_eq!(parsed["error"], serde_json::Value::Null);
    assert_eq!(
        parsed["view"]["texts"][0]["text"],
        "1 of 2 services healthy"
    );
    assert_eq!(
        parsed["view"]["badges"][0]["badge"]["label"],
        "Degraded (1/2)"
    );
    assert_eq!(parsed["view"]["badges"][0]["badge"]["tone"], "warning");
    assert_eq!(parsed["view"]["buttons"][0]["disabled"], false);
    assert_eq!(parsed["view"]["lists"][0]["rows"][0]["selected"], true);
    assert_eq!(parsed["view"]["tables"][0]["rows"][0]["value"], "Gateway");
    assert_eq!(
        parsed["view"]["sources"][0]["markdown"]["rendered_html"],
        "<h2>Status Update</h2><p>Gateway is <strong>healthy</strong>.</p><ul><li>gateway ok</li></ul>"
    );

    let select_bytes = serde_json::to_vec(&InputFrame {
        now_ms: 1_100,
        event: StatusEvent::SelectService {
            service_id: "worker".into(),
        },
    })
    .unwrap();
    let selected = cell.dispatch_bytes(&select_bytes).expect("select reply");
    let parsed: serde_json::Value = serde_json::from_slice(&selected).unwrap();
    assert_eq!(parsed["view"]["lists"][0]["rows"][1]["selected"], true);
    assert_eq!(parsed["view"]["tables"][0]["rows"][0]["value"], "Worker");
    assert_eq!(parsed["view"]["tables"][0]["rows"][1]["value"], "Degraded");

    let refresh_bytes = serde_json::to_vec(&InputFrame {
        now_ms: 1_200,
        event: StatusEvent::Refresh {},
    })
    .unwrap();
    let refreshed = cell.dispatch_bytes(&refresh_bytes).expect("refresh reply");
    let parsed: serde_json::Value = serde_json::from_slice(&refreshed).unwrap();
    assert_eq!(parsed["effects"][0]["request_id"], "req-2");

    let failed_bytes = serde_json::to_vec(&InputFrame {
        now_ms: 1_250,
        event: StatusEvent::NetworkFailed {
            request_id: "req-2".into(),
            category: FailureKind::Timeout,
        },
    })
    .unwrap();
    let failed = cell.dispatch_bytes(&failed_bytes).expect("failure reply");
    let parsed: serde_json::Value = serde_json::from_slice(&failed).unwrap();
    assert_eq!(
        parsed["view"]["texts"][0]["text"],
        "Status check failed: Deadline expired (remote completion unknown)"
    );
    assert_eq!(parsed["view"]["texts"][0]["tone"], "error");
}

#[test]
fn second_page_model_enforces_frame_clock_and_binding_traits() {
    let mut model = StatusPageModel::default();
    let initial = model.render_view();
    assert_eq!(initial.texts().len(), 1);
    assert_eq!(initial.visibility().len(), 1);
    assert_eq!(initial.badges().len(), 1);
    assert_eq!(initial.tables().len(), 1);

    let bad_clock = InputFrame {
        now_ms: MAX_JS_INTEGER + 1,
        event: StatusEvent::Mount {},
    };
    assert_eq!(
        model.dispatch_frame(bad_clock).unwrap_err(),
        FrameError::InvalidClock
    );
}

#[cfg(feature = "build-assets")]
mod asset_bundle {
    use super::status_page::assets::{build_status_bundle, STATUS_THEME};
    use super::status_page::StatusPageModel;
    use forge_ui::{RenderView, ViewModelBindings};
    use forge_ui_web::{component, emit_html, Theme};
    use sha2::{Digest, Sha256};
    #[test]
    fn non_ide_second_page_builds_deterministic_assets_from_ui_primitives_only() {
        assert!(Theme::parse(STATUS_THEME).is_ok());

        let first = build_status_bundle("mount");
        let second = build_status_bundle("mount");
        assert_eq!(first, second);
        assert_eq!(first.files.len(), 5);

        let manifest: serde_json::Value = serde_json::from_slice(&first.manifest).unwrap();
        assert_eq!(manifest["format_version"], 1);
        assert_eq!(manifest["abi_version"], 19);
        for entry in manifest["files"].as_array().unwrap() {
            let path = entry["path"].as_str().unwrap();
            assert_eq!(
                entry["sha256"].as_str().unwrap(),
                format!("{:x}", Sha256::digest(&first.files[path]))
            );
        }

        let html = std::str::from_utf8(&first.files["index.html"]).unwrap();
        assert!(html.contains("<title>Service Status &lt;Lab&gt;</title>"));
        assert!(html.contains("<p>Standalone non-IDE page fixture</p>"));
        assert!(html.contains("id=\"status-brand\""));
        assert!(html.contains("href=\"/status/incidents\""));
        assert!(html.contains("data-action=\"refresh\""));
        assert!(html.contains("id=\"notes-preview\""));
        assert!(!html.contains("onclick="));
        assert!(!html.contains("<style"));
        assert!(!html.contains("Workbench"));
        assert!(!html.contains("Project files"));

        // Every ViewModel binding emitted by the standalone model targets a declared DOM id.
        let view = StatusPageModel::default().render_view();
        for id in view
            .texts()
            .iter()
            .map(|item| item.id)
            .chain(view.visibility().iter().map(|item| item.id))
            .chain(view.badges().iter().map(|item| item.id))
            .chain(view.buttons.iter().map(|item| item.id))
            .chain(view.lists.iter().map(|item| item.id))
            .chain(view.tables().iter().map(|item| item.id))
            .chain(view.sources.iter().map(|item| item.id))
        {
            assert!(
                html.contains(&format!("id=\"{id}\"")),
                "missing declared DOM target for view binding `{id}`"
            );
        }

        let css = std::str::from_utf8(&first.files["style.css"]).unwrap();
        assert!(css.starts_with(":root{\n--bg:#101418;--surface:#182026;"));
        assert!(css.contains("--accent:#38bdf8;"));
        assert!(css.contains("--font:15px;"));

        let worker = std::str::from_utf8(&first.files["worker.js"]).unwrap();
        let (config_line, adapter) = worker.split_once('\n').unwrap();
        let config_json = config_line
            .strip_prefix("const CONFIG=")
            .unwrap()
            .strip_suffix(';')
            .unwrap();
        let transport: serde_json::Value = serde_json::from_str(config_json).unwrap();
        assert_eq!(transport["initial_event"], "mount");
        assert!(transport.get("workspace_checkpoint").is_none());
        assert_eq!(transport["preserve_workspace_chat"], false);
        assert_eq!(transport["bindings"][0]["kind"], "fetch_status");
        assert_eq!(
            transport["bindings"][0]["headers"][0]["literal"],
            "status.snapshot"
        );
        assert!(adapter.contains("WebAssembly.instantiate"));

        let main = std::str::from_utf8(&first.files["main.js"]).unwrap();
        assert!(!main.contains("fetch("));
        assert!(!main.contains("eval("));
        assert!(!main.contains("outerHTML"));
    }

    #[test]
    fn standalone_component_emitter_escapes_second_page_fragment() {
        let fragment = component!(primary "ping-btn", "Check <health> & notify", "refresh");
        let mut html = String::new();
        emit_html(&fragment, &mut html);
        assert!(html.contains("id=\"ping-btn\""));
        assert!(html.contains("data-action=\"refresh\""));
        assert!(html.contains("Check &lt;health&gt; &amp; notify"));
    }
}
