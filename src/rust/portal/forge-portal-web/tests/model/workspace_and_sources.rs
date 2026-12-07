#[test]
fn unified_explorer_search_preserves_text_and_rejects_old_mode_and_report_events() {
    let mut model = connected();
    let inspection = inspect(&mut model);
    event(&mut model, result(&inspection, report()));
    let edited = event(
        &mut model,
        UiEvent::SetExplorerQuery {
            report: inspection.token.clone(),
            entry_names: false,
            value: "lib".into(),
        },
    );
    assert!(edited.effects.is_empty());
    assert!(visible(&model.view(), "search-panel"));
    let toggled = event(
        &mut model,
        UiEvent::ToggleExplorerFilter {
            report: inspection.token.clone(),
        },
    );
    assert!(toggled.effects.is_empty());
    let current = model.view();
    let input = current
        .inputs
        .iter()
        .find(|input| input.id == "project-query")
        .unwrap();
    assert_eq!(input.value, "lib");
    assert!(matches!(
        input.action,
        Some(FilterAction::SetExplorerQuery {
            entry_names: true,
            ..
        })
    ));
    assert!(current.inputs.iter().all(|input| input.id != "file-filter"));
    assert_eq!(
        current
            .buttons
            .iter()
            .find(|button| button.id == "explorer-filter-mode")
            .unwrap()
            .pressed,
        Some(true)
    );
    assert!(visible(&current, "files-panel"));
    event(
        &mut model,
        UiEvent::SetExplorerQuery {
            report: inspection.token.clone(),
            entry_names: false,
            value: "late edit".into(),
        },
    );
    assert_eq!(model.view(), current);
    event(
        &mut model,
        UiEvent::ToggleExplorerFilter {
            report: inspection.token.clone(),
        },
    );
    assert_eq!(
        model
            .view()
            .inputs
            .iter()
            .find(|input| input.id == "project-query")
            .unwrap()
            .value,
        "lib"
    );
    let refreshed = inspect(&mut model);
    event(&mut model, result(&refreshed, report()));
    let current = model.view();
    event(
        &mut model,
        UiEvent::ToggleExplorerFilter {
            report: inspection.token,
        },
    );
    assert_eq!(model.view(), current);
}

#[test]
fn workbench_idle_chrome_reports_actual_file_and_problem_availability() {
    let mut model = connected();
    let inspection = inspect(&mut model);
    event(&mut model, result(&inspection, report()));
    let idle = model.view();
    assert!(!visible(&idle, "status"));
    assert!(visible(&idle, "file-empty"));
    assert!(
        idle.buttons
            .iter()
            .find(|button| button.id == "workspace-panel-switch")
            .unwrap()
            .disabled
    );
    assert_eq!(
        idle.texts
            .iter()
            .find(|text| text.id == "problems-panel-switch")
            .unwrap()
            .text,
        "Problems (0)"
    );
    assert_eq!(
        idle.lists
            .iter()
            .find(|list| list.id == "outline")
            .unwrap()
            .empty_message,
        "No file selected"
    );
    event(
        &mut model,
        UiEvent::SelectEntry {
            report: inspection.token,
            value: 1,
        },
    );
    let selected = model.view();
    assert!(!visible(&selected, "file-empty"));
    assert!(
        !selected
            .buttons
            .iter()
            .find(|button| button.id == "workspace-panel-switch")
            .unwrap()
            .disabled
    );
    assert!(visible(&selected, "status"));
    assert_eq!(
        selected
            .texts
            .iter()
            .find(|text| text.id == "status")
            .unwrap()
            .text,
        "Loading file…"
    );
}

#[test]
fn sole_project_opens_after_session_even_when_first_node_has_no_projects() {
    let mut m = UiModel::default();
    let resume = event(&mut m, UiEvent::Resume {});
    let UiEffect::Resume { request_id } = &resume.effects[0] else {
        panic!()
    };
    let mut c = catalog();
    c.nodes[0].projects.truncate(1);
    let mut empty = c.nodes[0].clone();
    empty.key = "empty".into();
    empty.projects.clear();
    c.nodes.insert(0, empty);
    let opened = event(
        &mut m,
        UiEvent::Paired {
            request_id: request_id.clone(),
            catalog: c,
        },
    );
    assert_eq!(opened.effects.len(), 1);
    let UiEffect::Inspect { request } = &opened.effects[0] else {
        panic!()
    };
    assert_eq!(request.node_key, "lab");
    assert_eq!(request.project, "workspace");
    assert_eq!(m.phase(), Phase::Loading);
    assert!(m
        .dispatch(Input {
            now_ms: 100,
            event: UiEvent::Inspect {}
        })
        .is_err());
    assert_eq!(
        connected().phase(),
        Phase::Idle,
        "multiple choices remain explicit"
    );
}

fn source_result(request: &PreparedSource, text: String) -> UiEvent {
    UiEvent::SourceResult {
        result: SourceResultEvent {
            protocol_version: PROTOCOL_VERSION,
            token: request.token.clone(),
            report: request.report.clone(),
            node_key: request.node_key.clone(),
            project: request.project.clone(),
            entry: request.entry,
            outcome: SourceOutcome::Source {
                document: SourceDocument {
                    text,
                    sha256: "a".repeat(64),
                },
            },
        },
    }
}
fn source_request(output: &Output) -> PreparedSource {
    output
        .effects
        .iter()
        .find_map(|e| {
            if let UiEffect::Source { request } = e {
                Some(request.clone())
            } else {
                None
            }
        })
        .expect("prepared source")
}

#[test]
fn verified_markdown_preview_uses_whole_file_without_changing_raw_windows() {
    let mut model = connected();
    let inspection = inspect(&mut model);
    let mut inspected = report();
    let mut plain = inspected.entries[1].clone();
    plain.id = 2;
    inspected.entries[1].name = NativeName::Utf8("README.Markdown".into());
    inspected.entries[1].declarations.clear();
    inspected.entries.push(plain);
    inspected.files = 2;
    event(&mut model, result(&inspection, inspected));
    let opening = event(
        &mut model,
        UiEvent::SelectEntry {
            report: inspection.token.clone(),
            value: 1,
        },
    );
    assert!(opening.view.sources[0].markdown.is_none());
    let text = format!(
        "# Title\n\n**Bold** <script>alert(1)</script> [unsafe](javascript:alert(1)) ![diagram](https://example.com/p.png)\n\n{}\n## Tail\n",
        "A raw line\n".repeat(260),
    );
    let opened = event(
        &mut model,
        source_result(&source_request(&opening), text.clone()),
    );
    let source = &opened.view.sources[0];
    let markdown = source.markdown.as_ref().unwrap();
    let html = markdown.rendered_html.as_deref().unwrap();
    assert!(html.contains("<h1>Title</h1>") && html.contains("<strong>Bold</strong>"));
    assert!(
        html.contains("&lt;script&gt;alert(1)&lt;/script&gt;")
            && html.contains("unsafe")
            && html.contains("<img src=\"https://example.com/p.png\" alt=\"diagram\">")
    );
    assert!(html.contains("<h2>Tail</h2>"));
    assert!(!html.contains("<script") && !html.contains("href="));
    assert!(text.starts_with(&source.text) && !source.text.contains("## Tail"));

    let next = event(
        &mut model,
        UiEvent::MoreSource {
            report: inspection.token.clone(),
            entry: 1,
        },
    );
    assert_eq!(next.view.sources[0].markdown.as_ref(), Some(markdown));
    assert!(next.view.sources[0].text.contains("## Tail"));
    let opening = event(
        &mut model,
        UiEvent::SelectEntry {
            report: inspection.token,
            value: 2,
        },
    );
    assert!(opening.view.sources[0].markdown.is_none());
    let opened = event(
        &mut model,
        source_result(&source_request(&opening), "# Raw only".into()),
    );
    assert!(opened.view.sources[0].markdown.is_none());
    assert_eq!(opened.view.sources[0].text, "# Raw only");
}

#[test]
fn workspace_restores_source_and_declaration_only_from_fresh_report() {
    let mut prior = connected();
    let inspected = inspect(&mut prior);
    let old_request_id = inspected.token.request_id.clone();
    let mut original = report();
    original.entries[1].name = NativeName::UnixBytes(vec![b'f', 0xff]);
    event(&mut prior, result(&inspected, original.clone()));
    let selected = event(
        &mut prior,
        UiEvent::SelectEntry {
            report: inspected.token.clone(),
            value: 1,
        },
    );
    let opened = source_request(&selected);
    event(
        &mut prior,
        UiEvent::SelectDeclaration {
            report: inspected.token,
            entry: 1,
            value: 1,
        },
    );
    let old_source = "Old source must stay out of the snapshot\n";
    event(&mut prior, source_result(&opened, old_source.into()));
    assert!(prior.view().sources[0].text.contains(old_source.trim()));
    let saved = prior.output(None).workspace.unwrap();
    assert!(saved.is_valid());
    assert!(saved.workbench_open);
    let encoded = serde_json::to_string(&saved).unwrap();
    assert!(!encoded.contains(old_source.trim()));
    assert!(!encoded.contains(&old_request_id));
    assert!(!encoded.contains("session_epoch"));
    let bookmark = saved.workbench.as_ref().unwrap().entry.as_ref().unwrap();
    assert_eq!(bookmark.path, [NativeName::UnixBytes(vec![b'f', 0xff])]);
    assert_eq!(bookmark.declaration[1].name, "run");

    let mut reopened = connected_portal();
    let clean = reopened.output(None);
    assert!(!clean.has_workspace_work);
    let mut invalid = saved.clone();
    invalid
        .workbench
        .as_mut()
        .unwrap()
        .entry
        .as_mut()
        .unwrap()
        .path
        .clear();
    assert!(!invalid.is_valid());
    let rejected = event(
        &mut reopened,
        UiEvent::RestoreWorkspace { snapshot: invalid },
    );
    assert_eq!(rejected, clean);
    let output = reopened
        .dispatch(Input {
            now_ms: 200,
            event: UiEvent::RestoreWorkspace {
                snapshot: saved.clone(),
            },
        })
        .unwrap();
    let [UiEffect::Inspect { request }] = output.effects.as_slice() else {
        panic!("fresh inspection")
    };
    assert_eq!(output.workspace, Some(saved));
    assert!(output.has_workspace_work);
    assert!(output.view.sources[0].text.is_empty());
    assert!(rows_named(&reopened, "files").is_empty());
    assert_ne!(request.token.request_id, old_request_id);

    let shift = &mut original.entries[1];
    shift.id = 2;
    shift.declarations[0].id = 1;
    shift.declarations[1].id = 2;
    shift.declarations[1].parent = Some(1);
    shift.declarations[1].span.start.line = 2;
    shift
        .declarations
        .insert(0, declaration(0, None, DeclarationKind::Struct, "Added"));
    let mut extra = report().entries.pop().unwrap();
    extra.name = NativeName::Utf8("unrelated.rs".into());
    original.entries.insert(1, extra);
    original.files = 2;
    let resolved = reopened
        .dispatch(Input {
            now_ms: 201,
            event: result(request, original),
        })
        .unwrap();
    let fresh_source = source_request(&resolved);
    assert_eq!(fresh_source.entry, 2);
    assert_eq!(fresh_source.report, request.token);
    assert!(resolved.view.sources[0].text.is_empty());
    let loaded = reopened
        .dispatch(Input {
            now_ms: 202,
            event: source_result(&fresh_source, "one\ntwo\nthree\n".into()),
        })
        .unwrap();
    assert_eq!(loaded.view.sources[0].target_span.unwrap().start.line, 2);
}

#[test]
fn workspace_recovery_reuses_autoload_and_drops_missing_selection() {
    let mut reopened = UiModel::default();
    let resume = event(&mut reopened, UiEvent::Resume {});
    let UiEffect::Resume { request_id } = &resume.effects[0] else {
        panic!("resume")
    };
    let mut allowed = catalog();
    allowed.nodes[0].projects.truncate(1);
    let paired = event(
        &mut reopened,
        UiEvent::Paired {
            request_id: request_id.clone(),
            catalog: allowed,
        },
    );
    let [UiEffect::Inspect { request }] = paired.effects.as_slice() else {
        panic!("automatic inspection")
    };
    assert!(!paired.has_workspace_work);
    let mut saved = paired.workspace.unwrap();
    saved.workbench_open = true;
    saved.workbench = Some(WorkbenchBookmark {
        node_key: "lab".into(),
        project: "workspace".into(),
        entry: Some(WorkbenchEntryBookmark {
            path: vec![NativeName::Utf8("removed.rs".into())],
            kind: EntryKind::File,
            declaration: vec![],
        }),
    });
    let restored = event(
        &mut reopened,
        UiEvent::RestoreWorkspace {
            snapshot: saved.clone(),
        },
    );
    assert!(restored.effects.is_empty());
    assert_eq!(restored.workspace, Some(saved));
    let resolved = event(&mut reopened, result(request, report()));
    assert!(resolved.effects.is_empty());
    assert!(resolved
        .workspace
        .unwrap()
        .workbench
        .unwrap()
        .entry
        .is_none());
}

#[test]
fn project_search_crosses_files_and_pages_with_report_guarded_selection() {
    let mut m = connected();
    let p = inspect(&mut m);
    let mut r = report();
    let mut other = r.entries[1].clone();
    other.id = 2;
    other.name = NativeName::Utf8("Other.rs".into());
    other.declarations = (0..300)
        .map(|id| declaration(id, None, DeclarationKind::Function, &format!("Run{id}")))
        .collect();
    r.entries.push(other);
    r.files = 2;
    event(&mut m, result(&p, r));
    let searched = event(
        &mut m,
        UiEvent::SetProjectQuery {
            report: p.token.clone(),
            value: "RUN".into(),
        },
    );
    assert!(searched.effects.is_empty());
    let rows = rows_named(&m, "search-results");
    assert!(!rows.is_empty() && rows.len() <= 256);
    assert!(rows[1].secondary.contains("project / Other.rs"));
    assert!(
        !m.view()
            .visibility
            .iter()
            .find(|v| v.id == "files-panel")
            .unwrap()
            .visible
    );
    let all = collect_paged_rows(
        &mut m,
        "search-results",
        "search-summary",
        "search-more",
        "search-previous",
        301,
    );
    assert_eq!(
        all.iter().map(|r| r.label.clone()).collect::<Vec<_>>(),
        std::iter::once("run".to_string())
            .chain((0..300).map(|id| format!("Run{id}")))
            .collect::<Vec<_>>()
    );
    assert_eq!(rows_named(&m, "search-results"), rows);
    let opened = event(&mut m, action_event(&rows[1].action));
    let source = source_request(&opened);
    assert_eq!(source.entry, 2);
    assert_eq!(opened.view.sources[0].context.declaration, Some(0));
    assert!(opened
        .view
        .panes
        .iter()
        .find(|p| p.id == "workspace-panel")
        .unwrap()
        .reveal
        .is_some());
    let current = m.view();
    assert!(m
        .dispatch(Input {
            now_ms: 100,
            event: UiEvent::SetProjectQuery {
                report: p.token.clone(),
                value: "é".repeat(129)
            }
        })
        .is_err());
    assert_eq!(m.view(), current);
    let fresh = inspect(&mut m);
    event(&mut m, result(&fresh, report()));
    let current = m.view();
    assert!(event(&mut m, action_event(&rows[1].action))
        .effects
        .is_empty());
    assert_eq!(m.view(), current);
}

#[test]
fn source_identity_rejects_stale_files_and_refresh_then_reuses_accepted_document() {
    let mut m = connected();
    let p = inspect(&mut m);
    let mut r = report();
    let mut second = r.entries[1].clone();
    second.id = 2;
    second.name = NativeName::Utf8("other.rs".into());
    r.entries.push(second);
    r.files = 2;
    event(&mut m, result(&p, r));
    let first = source_request(&event(
        &mut m,
        UiEvent::SelectEntry {
            report: p.token.clone(),
            value: 1,
        },
    ));
    let changed = event(
        &mut m,
        UiEvent::SelectEntry {
            report: p.token.clone(),
            value: 2,
        },
    );
    assert!(changed
        .effects
        .iter()
        .any(|e| matches!(e, UiEffect::Abort { token } if *token == first.token)));
    let second = source_request(&changed);
    assert!(event(&mut m, source_result(&first, "wrong file".into()))
        .view
        .sources[0]
        .text
        .is_empty());
    let exact = "fn run() {\n    println!(\"<script>界</script>\");\n}\n";
    let ready = event(&mut m, source_result(&second, exact.into()));
    assert_eq!(ready.view.sources[0].text, exact);
    assert!(event(
        &mut m,
        UiEvent::SelectEntry {
            report: p.token.clone(),
            value: 2
        }
    )
    .effects
    .is_empty());
    let symbol = event(
        &mut m,
        UiEvent::SelectDeclaration {
            report: p.token.clone(),
            entry: 2,
            value: 1,
        },
    );
    assert!(symbol.effects.is_empty());
    assert!(symbol.view.sources[0].target_span.is_some());
    let fresh = inspect(&mut m);
    event(&mut m, result(&fresh, report()));
    let before = m.view();
    event(&mut m, source_result(&second, exact.into()));
    assert_eq!(m.view(), before);
}

#[test]
fn source_pages_are_exact_bounded_and_guarded_and_failures_keep_the_report() {
    let mut m = connected();
    let p = inspect(&mut m);
    let mut r = report();
    r.entries[1].lines = Some(602);
    r.entries[1].declarations[1].span = SourceSpan {
        start: Position {
            line: 600,
            column: 0,
        },
        end: Position {
            line: 601,
            column: 1,
        },
    };
    event(&mut m, result(&p, r));
    let unchanged = m.view();
    assert_eq!(
        m.dispatch(Input {
            now_ms: 9_007_199_254_740_991,
            event: UiEvent::SelectEntry {
                report: p.token.clone(),
                value: 1
            }
        }),
        Err(UiError::InvalidClock)
    );
    assert_eq!(m.view(), unchanged);
    let request = source_request(&event(
        &mut m,
        UiEvent::SelectEntry {
            report: p.token.clone(),
            value: 1,
        },
    ));
    let text = format!("{}tail\n", "line界\n".repeat(600));
    let first = event(&mut m, source_result(&request, text.clone()));
    assert_eq!(first.view.sources[0].first_line, 1);
    let mut reconstructed = first.view.sources[0].text.clone();
    while !m
        .view()
        .buttons
        .iter()
        .find(|b| b.id == "source-more")
        .unwrap()
        .disabled
    {
        let next = event(
            &mut m,
            UiEvent::MoreSource {
                report: p.token.clone(),
                entry: 1,
            },
        );
        reconstructed.push_str(&next.view.sources[0].text);
        assert!(serde_json::to_vec(&next).unwrap().len() < MAX_MESSAGE_BYTES);
    }
    assert_eq!(reconstructed, text);
    event(
        &mut m,
        UiEvent::SelectDeclaration {
            report: p.token.clone(),
            entry: 1,
            value: 1,
        },
    );
    assert!(m.view().sources[0].first_line > 256);
    event(
        &mut m,
        UiEvent::SelectEntry {
            report: p.token.clone(),
            value: 0,
        },
    );
    let retried = source_request(&event(
        &mut m,
        UiEvent::SelectEntry {
            report: p.token.clone(),
            value: 1,
        },
    ));
    let mut mismatched = match source_result(&retried, "bad".into()) {
        UiEvent::SourceResult { result } => result,
        _ => unreachable!(),
    };
    mismatched.entry = 0;
    let rejected = event(&mut m, UiEvent::SourceResult { result: mismatched });
    assert!(rejected.view.sources[0].text.is_empty());
    assert_eq!(m.phase(), Phase::Ready);
    assert!(text_named(&m, "source-status").contains("mismatched"));
    let retry = source_request(&event(
        &mut m,
        UiEvent::SelectEntry {
            report: p.token.clone(),
            value: 1,
        },
    ));
    event(
        &mut m,
        source_result(&retry, "x".repeat(MAX_SOURCE_BYTES + 1)),
    );
    assert!(m.view().sources[0].text.is_empty());
    assert!(text_named(&m, "source-status").contains("oversized"));
}
