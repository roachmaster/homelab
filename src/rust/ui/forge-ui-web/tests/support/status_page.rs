//! Shared standalone status page consumer used by the model tests and dispatch saga.

use forge_ui::{
    failure_label, is_valid_token, render_markdown,
    view::{
        BadgeBinding, BadgeTone, BadgeView, ButtonBinding, ListBinding, MarkdownPreview, Property,
        RowIcon, RowView, SourceBinding, TableBinding, Tone,
    },
    FailureKind, FrameError, InputFrame, OutputFrame, RenderView, ViewModel, WasmModel,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum StatusAction {
    Refresh {},
    SelectService { service_id: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ServiceEntry {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) healthy: bool,
    pub(crate) detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum StatusEvent {
    Open {},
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
pub(crate) enum StatusEffect {
    FetchStatus { request_id: String },
}

#[derive(Default)]
pub(crate) struct StatusPageModel {
    request_seq: u32,
    in_flight: Option<String>,
    last_reply: Option<String>,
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
        if let Some(id) = &self.last_reply {
            view.set_text("status-correlation", id, Tone::Neutral);
        }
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
            StatusEvent::Open {} => {}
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
                    self.last_reply = self.in_flight.take();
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
                    self.last_reply = self.in_flight.take();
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

#[cfg(feature = "build-assets")]
pub(crate) mod assets {
    use forge_core::bootstrap::Registry;
    use forge_core::provider::{Factory, InstanceProvider, Singleton};
    use forge_ui_web::{
        component, register_assets, AssetBundle, AssetConfig, Document, HeaderBinding,
        RequestBinding, RequestPolicy, SiteRoute, Transport,
    };

    pub(crate) const STATUS_THEME: &str = "\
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
                    component!(text "status-correlation", ""),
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

    fn status_page_transport(initial: &str) -> Transport {
        Transport::minimal(
            initial,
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

    pub(crate) fn build_status_bundle(initial: &str) -> AssetBundle {
        let config = AssetConfig {
            document: status_page_document(),
            theme_yaml: STATUS_THEME.into(),
            transport: status_page_transport(initial),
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
}
