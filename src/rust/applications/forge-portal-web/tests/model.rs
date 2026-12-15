use forge_portal_web::view::{FilterAction, ViewModel};
use forge_portal_web::{protocol::*, *};

fn visible(view: &ViewModel, id: &str) -> bool {
    view.visibility
        .iter()
        .any(|binding| binding.id == id && binding.visible)
}
fn catalog() -> Catalog {
    Catalog {
        recent_write: None,
        protocol_version: 1,
        session_epoch: "session-a".into(),
        timeout_ms: 1000,
        chat_history: false,
        async_chat: false,
        mail_enabled: false,
        mail_archive_enabled: false,
        work_enabled: false,
        usage_enabled: false,
        nodes: vec![NodeChoice {
            write_projects: vec![],
            key: "lab".into(),
            label: "Lab".into(),
            node: "node-a".into(),
            incarnation: "boot-a".into(),
            projects: vec![
                ProjectChoice {
                    alias: "workspace".into(),
                    label: "Workspace".into(),
                },
                ProjectChoice {
                    alias: "other".into(),
                    label: "Other".into(),
                },
            ],
        }],
    }
}
fn event(m: &mut UiModel, e: UiEvent) -> Output {
    m.dispatch(Input {
        now_ms: 100,
        event: e,
    })
    .unwrap()
}
fn connected_portal() -> UiModel {
    let mut catalog = catalog();
    catalog.nodes[0].write_projects.push("workspace".into());
    let mut m = UiModel::default();
    let o = event(&mut m, UiEvent::Resume {});
    let UiEffect::Resume { request_id } = &o.effects[0] else {
        panic!("resume")
    };
    event(
        &mut m,
        UiEvent::Paired {
            request_id: request_id.clone(),
            catalog,
        },
    );
    m
}
fn connected() -> UiModel {
    let mut model = connected_portal();
    event(&mut model, UiEvent::OpenWorkbench {});
    model
}
fn declaration(id: u32, parent: Option<u32>, kind: DeclarationKind, name: &str) -> DeclarationView {
    DeclarationView {
        id,
        parent,
        kind,
        name: name.into(),
        span: SourceSpan {
            start: Position { line: 1, column: 0 },
            end: Position { line: 3, column: 1 },
        },
        module_inline: None,
        implementation: None,
    }
}
fn report() -> ReportView {
    ReportView {
        format_version: 1,
        complete: true,
        files: 1,
        bytes_read: 50,
        entries: vec![
            EntryView {
                id: 0,
                parent: None,
                name: NativeName::Utf8("project".into()),
                kind: EntryKind::Directory,
                size_bytes: None,
                lines: None,
                content_status: String::new(),
                diagnostics: vec![],
                declarations: vec![],
            },
            EntryView {
                id: 1,
                parent: Some(0),
                name: NativeName::Utf8("lib.rs".into()),
                kind: EntryKind::File,
                size_bytes: Some(50),
                lines: Some(3),
                content_status: "text".into(),
                diagnostics: vec![],
                declarations: vec![
                    declaration(0, None, DeclarationKind::Trait, "Tool"),
                    declaration(1, Some(0), DeclarationKind::TraitMethod, "run"),
                ],
            },
        ],
    }
}
fn inspect(m: &mut UiModel) -> PreparedInspection {
    let o = event(m, UiEvent::Inspect {});
    let request = o
        .effects
        .iter()
        .find_map(|e| match e {
            UiEffect::Inspect { request } => Some(request),
            _ => None,
        })
        .expect("inspect");
    request.clone()
}
fn result(p: &PreparedInspection, r: ReportView) -> UiEvent {
    UiEvent::Result {
        result: ResultEvent {
            protocol_version: 1,
            token: p.token.clone(),
            node_key: p.node_key.clone(),
            project: p.project.clone(),
            outcome: Outcome::Report { report: r },
        },
    }
}
fn status(m: &UiModel) -> String {
    m.view()
        .texts
        .into_iter()
        .find(|t| t.id == "status")
        .unwrap()
        .text
}

include!("model/workspace_and_sources.rs");
include!("model/session_and_inspections.rs");
include!("model/report_navigation.rs");
include!("model/bounded_views_and_editor.rs");
