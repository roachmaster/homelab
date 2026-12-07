//! Reusability proof: a minimal non-IDE second-page fixture built strictly
//! from `forge-ui` and `forge-ui-web` primitives with zero IDE crate imports.

use forge_ui::{
    failure_label, is_valid_token, render_markdown,
    view::{
        BadgeBinding, BadgeTone, BadgeView, ButtonBinding, ListBinding, MarkdownPreview, Property,
        RowIcon, RowView, SourceBinding, TableBinding, Tone,
    },
    FailureKind, FrameError, InputFrame, OutputFrame, RenderView, ViewModel, ViewModelBindings,
    WasmModel, MAX_JS_INTEGER, PROTOCOL_VERSION,
};
use forge_ui_web::WasmWorkerCell;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum StatusAction {
    Refresh {},
    SelectService { service_id: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct ServiceEntry {
    id: String,
    name: String,
    healthy: bool,
    detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum StatusEvent {
    Mount {},
    Refresh {},
    SelectService {
        service_id: String,
    },
    SnapshotLoaded {
        request_id: String,
        summary_md: String,
        services: Vec<ServiceEntry>,
    },
    NetworkFailed {
        request_id: String,
        category: FailureKind,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum StatusEffect {
    FetchStatus { request_id: String },
}

#[derive(Default)]
struct StatusPageModel {
    request_seq: u32,
    in_flight: Option<String>,
    banner: String,
    banner_tone: Tone,
    summary_md: String,
    services: Vec<ServiceEntry>,
    selected_id: Option<String>,
}

impl RenderView for StatusPageModel {
    type View = ViewModel<StatusAction>;

    fn render_view(&self) -> Self::View {
        let mut view = ViewModel::default();
        let banner = if self.banner.is_empty() {
            "Ready"
        } else {
            &self.banner
        };
        view.set_text("status-banner", banner, self.banner_tone);
        view.set_visible("status-screen", true);

        let healthy = self.services.iter().filter(|svc| svc.healthy).count();
        let total = self.services.len();
        let badge = if total == 0 {
            BadgeView {
                label: "Checking".into(),
                tone: BadgeTone::Neutral,
            }
        } else if healthy == total {
            BadgeView {
                label: format!("Healthy ({healthy}/{total})"),
                tone: BadgeTone::Success,
            }
        } else {
            BadgeView {
                label: format!("Degraded ({healthy}/{total})"),
                tone: BadgeTone::Warning,
            }
        };
        view.badges.push(BadgeBinding {
            id: "health-badge",
            badge,
        });
        view.buttons.push(ButtonBinding {
            id: "refresh-status",
            disabled: self.in_flight.is_some(),
            pressed: None,
            action: Some(StatusAction::Refresh {}),
        });

        let rows = self
            .services
            .iter()
            .map(|svc| RowView {
                id: svc.id.clone(),
                label: svc.name.clone(),
                glyph: if svc.healthy { "ok" } else { "!!" }.into(),
                icon: RowIcon::Symbol,
                kind_label: "service",
                parent: None,
                secondary: svc.detail.clone(),
                depth: 0,
                selected: self.selected_id.as_deref() == Some(svc.id.as_str()),
                expanded: None,
                action: StatusAction::SelectService {
                    service_id: svc.id.clone(),
                },
                toggle: None,
                summary: None,
            })
            .collect();
        view.lists.push(ListBinding {
            id: "service-list",
            context: Some("services".into()),
            rows,
            empty_message: "No services reported yet.".into(),
        });

        let detail_rows = self
            .selected_id
            .as_deref()
            .and_then(|id| self.services.iter().find(|svc| svc.id == id))
            .map(|svc| {
                vec![
                    Property {
                        label: "Service".into(),
                        value: svc.name.clone(),
                    },
                    Property {
                        label: "Health".into(),
                        value: if svc.healthy { "Healthy" } else { "Degraded" }.into(),
                    },
                    Property {
                        label: "Detail".into(),
                        value: svc.detail.clone(),
                    },
                ]
            })
            .unwrap_or_default();
        view.tables.push(TableBinding {
            id: "service-details",
            rows: detail_rows,
        });

        let total_lines = u32::try_from(self.summary_md.lines().count().max(1)).unwrap_or(u32::MAX);
        view.sources.push(SourceBinding {
            id: "release-notes",
            context: (),
            text: self.summary_md.clone(),
            first_line: 1,
            first_column: 0,
            total_lines,
            target_span: None,
            markdown: Some(MarkdownPreview {
                rendered_html: render_markdown(&self.summary_md),
            }),
        });
        view
    }
}

impl WasmModel for StatusPageModel {
    const ABI_VERSION: u32 = 19;
    type Input = InputFrame<StatusEvent>;
    type Output = OutputFrame<ViewModel<StatusAction>, StatusEffect>;
    type Error = FrameError;

    fn dispatch_frame(&mut self, input: Self::Input) -> Result<Self::Output, Self::Error> {
        input.validate_clock()?;
        let mut effects = Vec::new();
        match input.event {
            StatusEvent::Mount {} | StatusEvent::Refresh {} => {
                self.request_seq = self.request_seq.saturating_add(1);
                let request_id = format!("req-{}", self.request_seq);
                self.in_flight = Some(request_id.clone());
                self.banner = "Refreshing service status...".into();
                self.banner_tone = Tone::Accent;
                effects.push(StatusEffect::FetchStatus { request_id });
            }
            StatusEvent::SelectService { service_id } => {
                if !is_valid_token(&service_id) {
                    return Err(FrameError::Limit);
                }
                if self.services.iter().any(|svc| svc.id == service_id) {
                    self.selected_id = Some(service_id);
                }
            }
            StatusEvent::SnapshotLoaded {
                request_id,
                summary_md,
                services,
            } => {
                if !is_valid_token(&request_id) {
                    return Err(FrameError::Limit);
                }
                if self.in_flight.as_deref() == Some(request_id.as_str()) {
                    self.in_flight = None;
                    self.summary_md = summary_md;
                    self.services = services;
                    let keep_selection = self
                        .selected_id
                        .as_ref()
                        .is_some_and(|id| self.services.iter().any(|svc| svc.id == *id));
                    if !keep_selection {
                        self.selected_id = self.services.first().map(|svc| svc.id.clone());
                    }
                    let healthy = self.services.iter().filter(|svc| svc.healthy).count();
                    let total = self.services.len();
                    self.banner = format!("{healthy} of {total} services healthy");
                    self.banner_tone = if healthy == total && total > 0 {
                        Tone::Accent
                    } else {
                        Tone::Warning
                    };
                }
            }
            StatusEvent::NetworkFailed {
                request_id,
                category,
            } => {
                if !is_valid_token(&request_id) {
                    return Err(FrameError::Limit);
                }
                if self.in_flight.as_deref() == Some(request_id.as_str()) {
                    self.in_flight = None;
                    self.banner = format!("Status check failed: {}", failure_label(category));
                    self.banner_tone = Tone::Error;
                }
            }
        }
        Ok(OutputFrame::new(self.render_view(), effects))
    }

    fn error_output(&self, message: String) -> Self::Output {
        OutputFrame::with_error(self.render_view(), message)
    }
}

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
    assert_eq!(parsed["view"]["texts"][0]["text"], "1 of 2 services healthy");
    assert_eq!(parsed["view"]["badges"][0]["badge"]["label"], "Degraded (1/2)");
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
    use super::StatusPageModel;
    use forge_core::bootstrap::Registry;
    use forge_core::provider::{Factory, InstanceProvider, Singleton};
    use forge_ui::{RenderView, ViewModelBindings};
    use forge_ui_web::{
        component, emit_html, register_assets, AssetBundle, AssetConfig, Document, HeaderBinding,
        RequestBinding, RequestPolicy, SiteRoute, Theme, Transport,
    };
    use sha2::{Digest, Sha256};

    const STATUS_THEME: &str = "\
background: \"#101418\"
surface: \"#182026\"
raised: \"#222c35\"
border: \"#4b5b6b\"
text: \"#eef3f7\"
muted: \"#94a3b8\"
accent: \"#38bdf8\"
warning: \"#f59e0b\"
error: \"#f87171\"
font_px: 15
radius_px: 8
spacing_px: 10
sidebar_px: 240
details_px: 280
";

    fn status_page_document() -> Document {
        Document {
            title: "Service Status <Lab>".into(),
            subtitle: "Standalone non-IDE page fixture".into(),
            children: vec![
                component!(brand_link "status-brand", "Service Status", SiteRoute::new("/status")),
                component!(navigation "status-nav", "Status views"; [
                    component!(navigation_link "nav-overview", "Overview", "/status"),
                    component!(navigation_link "nav-incidents", "Incidents", "/status/incidents"),
                ]),
                component!(screen "status-screen", "Service health", false; [
                    component!(status "status-banner", "Loading service status..."),
                    component!(toolbar [
                        component!(badge "health-badge", "Checking"),
                        component!(primary "refresh-status", "Refresh", "refresh"),
                        component!(reload "status-reload", "Reload"),
                    ]),
                    component!(layout "status-layout"; [
                        component!(pane "services-pane", "Services", Leading, 180, 240, 380; [
                            component!(tree "service-list", "Monitored services"),
                        ]),
                        component!(pane "detail-pane", "Service detail", Main, 240, 480, 960; [
                            component!(details "service-details"),
                            component!(source_formats "notes"; [
                                component!(source "release-notes", "Status summary"),
                            ]),
                        ]),
                    ]),
                ]),
            ],
        }
    }

    fn status_page_transport() -> Transport {
        Transport::minimal(
            "mount",
            vec![RequestBinding {
                kind: "fetch_status".into(),
                request_id: "request_id".into(),
                headers: vec![HeaderBinding::literal(
                    "Forge-Destination",
                    "status.snapshot",
                )],
                csrf: false,
                deadline: None,
                timeout_ms: Some(3_000),
                accept_events: vec!["snapshot_loaded".into()],
                error_events: vec![],
                policy: RequestPolicy::default(),
            }],
        )
    }

    fn build_status_bundle() -> AssetBundle {
        let config = AssetConfig {
            document: status_page_document(),
            theme_yaml: STATUS_THEME.into(),
            transport: status_page_transport(),
            wasm: vec![0, 97, 115, 109, 1, 0, 0, 0],
        };
        let group = register_assets("status-page", config).expect("valid status page config");
        let frozen = Registry::new()
            .register(group)
            .expect("register status page")
            .freeze()
            .expect("freeze status page registry");
        let ((), factory) = frozen.into_factories();
        let provider = Singleton::new(factory.create().expect("build status page bundle"));
        provider.acquire().expect("acquire bundle").clone()
    }

    #[test]
    fn non_ide_second_page_builds_deterministic_assets_from_ui_primitives_only() {
        assert!(Theme::parse(STATUS_THEME).is_ok());

        let first = build_status_bundle();
        let second = build_status_bundle();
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
