#[test]
fn every_bounded_page_including_native_names_and_escaped_diagnostics_fits_abi_limit() {
    let mut c = catalog();
    c.session_epoch = "s".repeat(128);
    c.nodes[0].label = "\0".repeat(MAX_TEXT_BYTES);
    c.nodes[0].projects = (0..128)
        .map(|i| ProjectChoice {
            alias: format!("project{i}"),
            label: "\0".repeat(MAX_TEXT_BYTES),
        })
        .collect();
    for i in 1..32 {
        let mut n = c.nodes[0].clone();
        n.key = format!("node{i}");
        n.projects.clear();
        c.nodes.push(n);
    }
    let mut m = UiModel::default();
    let startup = event(&mut m, UiEvent::Resume {});
    let UiEffect::Resume { request_id } = &startup.effects[0] else {
        panic!()
    };
    event(
        &mut m,
        UiEvent::Paired {
            request_id: request_id.clone(),
            catalog: c,
        },
    );
    let mut r = report();
    let template = r.entries[1].clone();
    r.entries.truncate(1);
    for id in 1..201 {
        let mut e = template.clone();
        e.id = id;
        e.name = NativeName::UnixBytes(vec![0xff; MAX_TEXT_BYTES]);
        e.declarations.clear();
        if id <= 10 {
            e.diagnostics = vec!["\0".repeat(MAX_TEXT_BYTES); 10];
        }
        r.entries.push(e);
    }
    r.files = 200;
    r.entries[1].declarations = (0..100)
        .map(|i| {
            declaration(
                i,
                None,
                DeclarationKind::Function,
                &"\0".repeat(MAX_TEXT_BYTES),
            )
        })
        .collect();
    let p = inspect(&mut m);
    event(&mut m, result(&p, r));
    event(
        &mut m,
        UiEvent::SelectEntry {
            report: p.token.clone(),
            value: 1,
        },
    );
    event(
        &mut m,
        UiEvent::SelectDeclaration {
            report: p.token.clone(),
            entry: 1,
            value: 0,
        },
    );
    let mut pages = 0;
    loop {
        let output = m.output(None);
        assert!(serde_json::to_vec(&output).unwrap().len() < MAX_MESSAGE_BYTES);
        let next = output
            .view
            .buttons
            .iter()
            .find(|b| matches!(b.id, "tree-more" | "outline-more" | "problems-more") && !b.disabled)
            .and_then(|b| b.action.as_ref())
            .map(action_event);
        match next {
            Some(e) => {
                event(&mut m, e);
                pages += 1;
                assert!(pages < 100);
            }
            None => break,
        }
    }
    assert!(pages > 5, "long names should force byte-bounded pages");
}

#[test]
fn duplicate_basenames_have_diagnostic_context_and_complete_selected_report_path() {
    let mut r = report();
    let root = r.entries[0].clone();
    let file = r.entries[1].clone();
    r.entries.truncate(1);
    for (directory_id, file_id, label) in [(1, 2, "src"), (3, 4, "tests")] {
        let mut directory = root.clone();
        directory.id = directory_id;
        directory.parent = Some(0);
        directory.name = NativeName::Utf8(label.into());
        r.entries.push(directory);
        let mut e = file.clone();
        e.id = file_id;
        e.parent = Some(directory_id);
        e.diagnostics = vec!["supplied diagnostic".into()];
        r.entries.push(e);
    }
    r.files = 2;
    let mut m = connected();
    let p = inspect(&mut m);
    event(&mut m, result(&p, r));
    let problems = rows_named(&m, "problems");
    assert!(problems[0].secondary.contains("src / lib.rs"));
    assert!(problems[1].secondary.contains("tests / lib.rs"));
    assert_ne!(problems[0].secondary, problems[1].secondary);
    event(&mut m, action_event(&problems[1].action));
    assert!(m.view().tables[0]
        .rows
        .iter()
        .any(|p| p.label == "Path in report" && p.value == "project / tests / lib.rs"));
}
#[test]
fn deepest_full_safe_path_and_escaped_catalog_still_leave_room_for_all_five_lists() {
    let mut c = catalog();
    c.nodes[0].label = "\u{1f}".repeat(MAX_TEXT_BYTES);
    c.nodes[0].projects = (0..128)
        .map(|i| ProjectChoice {
            alias: format!("project{i}"),
            label: "\u{1f}".repeat(MAX_TEXT_BYTES),
        })
        .collect();
    for i in 1..32 {
        let mut n = c.nodes[0].clone();
        n.key = format!("node{i}");
        n.projects.clear();
        c.nodes.push(n);
    }
    let mut m = UiModel::default();
    let start = event(&mut m, UiEvent::Resume {});
    let UiEffect::Resume { request_id } = &start.effects[0] else {
        panic!()
    };
    event(
        &mut m,
        UiEvent::Paired {
            request_id: request_id.clone(),
            catalog: c,
        },
    );
    event(&mut m, UiEvent::OpenWorkbench {});
    let mut r = report();
    let root = r.entries[0].clone();
    let file = r.entries[1].clone();
    r.entries.clear();
    for id in 0..64 {
        let mut e = root.clone();
        e.id = id;
        e.parent = id.checked_sub(1);
        e.name = NativeName::Utf8("\u{1f}".repeat(MAX_TEXT_BYTES));
        r.entries.push(e);
    }
    for id in 64..200 {
        let mut e = file.clone();
        e.id = id;
        e.parent = Some(63);
        e.name = NativeName::Utf8(format!("{}.rs", "\u{1f}".repeat(MAX_TEXT_BYTES - 3)));
        e.declarations.clear();
        r.entries.push(e);
    }
    r.files = 136;
    r.entries[64].declarations = (0..100)
        .map(|id| {
            declaration(
                id,
                None,
                DeclarationKind::Function,
                &"\u{1f}".repeat(MAX_TEXT_BYTES),
            )
        })
        .collect();
    r.entries[64].diagnostics = vec!["\u{1f}".repeat(MAX_TEXT_BYTES); 16];
    r.entries[64].declarations[0].kind = DeclarationKind::Impl;
    r.entries[64].declarations[0].implementation = Some(Implementation {
        target: "\u{1f}".repeat(MAX_TEXT_BYTES),
        trait_path: Some("\u{1f}".repeat(MAX_TEXT_BYTES)),
        negative: false,
        is_unsafe: false,
    });
    let p = inspect(&mut m);
    event(&mut m, result(&p, r));
    event(
        &mut m,
        UiEvent::SetFileFilter {
            report: p.token.clone(),
            value: "\\u{1f}".into(),
        },
    );
    let selected = event(
        &mut m,
        UiEvent::SelectEntry {
            report: p.token.clone(),
            value: 64,
        },
    );
    let source = source_request(&selected);
    event(
        &mut m,
        source_result(&source, "\u{1f}".repeat(MAX_SOURCE_BYTES)),
    );
    event(
        &mut m,
        UiEvent::SetProjectQuery {
            report: p.token.clone(),
            value: "\u{1f}".into(),
        },
    );
    event(
        &mut m,
        UiEvent::SelectDeclaration {
            report: p.token,
            entry: 64,
            value: 0,
        },
    );
    let output = m.output(None);
    assert!(output
        .view
        .lists
        .iter()
        .filter(|list| !["declarations"].contains(&list.id))
        .all(|list| !list.rows.is_empty()));
    let bytes = serde_json::to_vec(&output).unwrap().len();
    assert!(
        bytes < MAX_MESSAGE_BYTES,
        "complete projected output is {bytes} bytes"
    );
    let path = &output.view.tables[0]
        .rows
        .iter()
        .find(|p| p.label == "Path in report")
        .unwrap()
        .value;
    assert_eq!(path.split(" / ").count(), 65);
}

#[test]
fn status_tones_follow_typed_phase_and_empty_project_availability() {
    use forge_portal_web::view::Tone;
    let tone = |m: &UiModel| {
        m.view()
            .texts
            .into_iter()
            .find(|t| t.id == "status")
            .unwrap()
            .tone
    };
    let mut m = connected();
    assert_eq!(tone(&m), Tone::Neutral);
    let p = inspect(&mut m);
    assert_eq!(tone(&m), Tone::Accent);
    let mut partial = report();
    partial.complete = false;
    event(&mut m, result(&p, partial));
    assert_eq!(tone(&m), Tone::Warning);
    let p = inspect(&mut m);
    event(&mut m, result(&p, report()));
    assert_eq!(tone(&m), Tone::Accent);
    let rejected = m.output(Some("invalid local input".into()));
    let status = rejected
        .view
        .texts
        .iter()
        .find(|t| t.id == "status")
        .unwrap();
    assert_eq!(status.tone, Tone::Warning);
    assert!(status.text.starts_with("Input rejected:"));
    assert_eq!(
        rejected
            .view
            .texts
            .iter()
            .find(|t| t.id == "phase-label")
            .unwrap()
            .tone,
        Tone::Accent
    );
    assert_eq!(m.phase(), Phase::Ready);
    let p = inspect(&mut m);
    event(
        &mut m,
        UiEvent::NetworkFailed {
            request_id: p.token.request_id,
            category: FailureKind::Unavailable,
        },
    );
    assert_eq!(tone(&m), Tone::Error);

    let mut empty = UiModel::default();
    let output = event(&mut empty, UiEvent::Resume {});
    let UiEffect::Resume { request_id } = &output.effects[0] else {
        panic!("resume")
    };
    let mut c = catalog();
    c.nodes[0].projects.clear();
    event(
        &mut empty,
        UiEvent::Paired {
            request_id: request_id.clone(),
            catalog: c,
        },
    );
    assert_eq!(tone(&empty), Tone::Warning);
    assert_eq!(text_named(&empty, "phase-label"), "No allowed project");
    assert!(
        empty
            .view()
            .buttons
            .iter()
            .find(|b| b.id == "inspect")
            .unwrap()
            .disabled
    );
    assert!(
        !empty
            .view()
            .visibility
            .iter()
            .find(|v| v.id == "cancel")
            .unwrap()
            .visible
    );
}

#[test]
fn source_shape_pagination_is_bounded_reversible_guarded_and_cleared() {
    let mut r = report();
    let template = r.entries[1].clone();
    r.entries.truncate(1);
    for id in 1..301 {
        let mut entry = template.clone();
        entry.id = id;
        entry.name = NativeName::Utf8(format!("source-{id}.rs"));
        entry.declarations.clear();
        r.entries.push(entry);
    }
    r.files = 300;
    r.complete = false;
    let mut m = connected();
    let p = inspect(&mut m);
    event(&mut m, result(&p, r));
    let first = rows_named(&m, "source-shape");
    assert!(!first.is_empty() && first.len() <= 256);
    assert!(text_named(&m, "source-shape-summary").contains("Partial"));
    assert!(first.iter().all(|row| matches!(
        row.action,
        forge_portal_web::view::RowAction::SelectEntry { .. }
    )));
    let all = collect_paged_rows(
        &mut m,
        "source-shape",
        "source-shape-summary",
        "shape-more",
        "shape-previous",
        301,
    );
    assert_eq!(
        all[1..]
            .iter()
            .map(|row| match row.action {
                view::RowAction::SelectEntry { value, .. } => value,
                _ => panic!("source file selection"),
            })
            .collect::<Vec<_>>(),
        (1..301).collect::<Vec<_>>()
    );
    assert_eq!(rows_named(&m, "source-shape"), first);
    assert!(event(&mut m, action_event(&first[1].action))
        .effects
        .iter()
        .any(|e| matches!(e, UiEffect::Source { .. })));
    assert!(m
        .view()
        .tables
        .iter()
        .find(|table| table.id == "source-shape-details")
        .unwrap()
        .rows
        .iter()
        .any(|p| p.label == "Observed Rust files" && p.value == "300"));
    let next = inspect(&mut m);
    assert!(rows_named(&m, "source-shape").is_empty());
    assert!(m
        .view()
        .tables
        .iter()
        .find(|table| table.id == "source-shape-details")
        .unwrap()
        .rows
        .is_empty());
    event(&mut m, result(&next, report()));
    let prior = m.view();
    event(
        &mut m,
        UiEvent::MoreShape {
            report: p.token.clone(),
        },
    );
    event(&mut m, UiEvent::PreviousShape { report: p.token });
    assert_eq!(m.view(), prior);
}

#[test]
fn workspace_presentation_context_tracks_report_entry_and_declaration() {
    let mut m = connected();
    let p = inspect(&mut m);
    event(&mut m, result(&p, report()));
    let context = |m: &UiModel| {
        m.view()
            .panes
            .into_iter()
            .find(|pane| pane.id == "workspace-panel")
            .unwrap()
            .context
    };
    let root = context(&m);
    assert_eq!(root.report, Some(p.token.clone()));
    assert_eq!(root.entry, Some(0));
    event(
        &mut m,
        UiEvent::SelectEntry {
            report: p.token.clone(),
            value: 1,
        },
    );
    let file = context(&m);
    assert_ne!(file, root);
    event(
        &mut m,
        UiEvent::SelectDeclaration {
            report: p.token.clone(),
            entry: 1,
            value: 0,
        },
    );
    let declaration = context(&m);
    assert_eq!(declaration.declaration, Some(0));
    assert_ne!(declaration, file);
    event(&mut m, UiEvent::MoreShape { report: p.token });
    assert_eq!(context(&m), declaration);
    inspect(&mut m);
    assert_eq!(context(&m).report, None);
    assert_eq!(context(&m).entry, None);
    assert_eq!(context(&m).declaration, None);
}

#[test]
fn shape_navigation_rows_do_not_pretend_multiple_symbols_are_selected() {
    let mut r = report();
    r.entries[1]
        .declarations
        .push(declaration(2, None, DeclarationKind::Struct, "Sample"));
    let mut implementation = declaration(3, None, DeclarationKind::Impl, "Tool for Sample");
    implementation.implementation = Some(Implementation {
        target: "Sample".into(),
        trait_path: Some("Tool".into()),
        negative: false,
        is_unsafe: false,
    });
    r.entries[1].declarations.push(implementation);
    let mut m = connected();
    let p = inspect(&mut m);
    event(&mut m, result(&p, r));
    let candidate = rows_named(&m, "source-shape")
        .into_iter()
        .find(|row| row.kind_label == "candidate struct")
        .unwrap();
    event(&mut m, action_event(&candidate.action));
    let rows = rows_named(&m, "source-shape");
    let selected: Vec<_> = rows.iter().filter(|row| row.selected).collect();
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].id, "shape-source-1");
}

#[test]
fn synthetic_root_uses_admitted_project_label_consistently() {
    let mut model = connected();
    let request = inspect(&mut model);
    let mut accepted = report();
    accepted.entries[0].name = NativeName::Utf8(".".into());
    event(&mut model, result(&request, accepted));
    assert_eq!(rows_named(&model, "files")[0].label, "Workspace");
    let output = event(
        &mut model,
        UiEvent::SelectEntry {
            report: request.token.clone(),
            value: 0,
        },
    );
    assert!(output.effects.is_empty());
    assert_eq!(text_named(&model, "selection-title"), "Workspace");
    let output = event(
        &mut model,
        UiEvent::SetFileFilter {
            report: request.token,
            value: "Workspace".into(),
        },
    );
    assert!(output.effects.is_empty());
    assert_eq!(rows_named(&model, "files").len(), 1);
    assert_eq!(rows_named(&model, "files")[0].label, "Workspace");
}

#[test]
fn workbench_header_context_tracks_admitted_selection() {
    let assert_context = |model: &UiModel, expected: &str| {
        let view = model.view();
        assert_eq!(
            view.texts
                .iter()
                .find(|binding| binding.id == "workbench-context")
                .unwrap()
                .text,
            expected
        );
        assert_eq!(
            view.visibility
                .iter()
                .find(|binding| binding.id == "workbench-context")
                .unwrap()
                .visible,
            !expected.is_empty()
        );
    };
    let mut model = UiModel::default();
    assert_context(&model, "");
    let resume = event(&mut model, UiEvent::Resume {});
    let UiEffect::Resume { request_id } = &resume.effects[0] else {
        panic!("resume")
    };
    let mut catalog = catalog();
    let mut empty = catalog.nodes[0].clone();
    empty.key = "empty".into();
    empty.label = "Empty Lab".into();
    empty.projects.clear();
    catalog.nodes.push(empty);
    event(
        &mut model,
        UiEvent::Paired {
            request_id: request_id.clone(),
            catalog,
        },
    );
    assert_context(&model, "");
    event(&mut model, UiEvent::OpenWorkbench {});
    assert_context(&model, "Lab / Workspace");
    let selected = event(
        &mut model,
        UiEvent::SelectProject {
            value: "other".into(),
        },
    );
    assert!(selected.effects.is_empty());
    assert_context(&model, "Lab / Other");
    event(
        &mut model,
        UiEvent::SelectNode {
            value: "empty".into(),
        },
    );
    assert_context(&model, "Empty Lab");
    event(&mut model, UiEvent::OpenChat {});
    assert_context(&model, "");
}

#[test]
fn direct_workbench_editor_save_check_and_undo_keep_managed_write_lifecycle_intact() {
    let mut model = connected();
    let request = inspect(&mut model);
    event(&mut model, result(&request, report()));
    let selected = event(
        &mut model,
        UiEvent::SelectEntry {
            report: request.token.clone(),
            value: 1,
        },
    );
    let source = source_request(&selected);
    event(
        &mut model,
        source_result(&source, "fn original() {}\n".into()),
    );
    let opened = event(
        &mut model,
        UiEvent::OpenDocument {
            report: request.token.clone(),
            entry: 1,
        },
    );
    let editor_id = match &opened
        .view
        .inputs
        .iter()
        .find(|b| b.id == "document-text")
        .unwrap()
        .action
    {
        Some(FilterAction::SetDocument { editor_id }) => editor_id.clone(),
        _ => panic!("owned editor action"),
    };
    event(
        &mut model,
        UiEvent::SetDocument {
            editor_id: editor_id.clone(),
            value: "fn updated() {}\n".into(),
        },
    );
    let saving = event(&mut model, UiEvent::SaveDocument { editor_id });
    let [UiEffect::EditWrite { request: write }] = saving.effects.as_slice() else {
        panic!("expected managed write effect");
    };
    assert!(matches!(write.intent, EditWriteIntent::SaveDocument { .. }));
    assert!(visible(&saving.view, "workbench-write-footer"));
    let unknown = event(
        &mut model,
        UiEvent::NetworkFailed {
            request_id: write.request_id.clone(),
            category: FailureKind::Timeout,
        },
    );
    assert!(visible(&unknown.view, "check-workbench-write"));
    let checking = event(&mut model, UiEvent::CheckEditWrite {});
    let [UiEffect::EditWrite { request: check }] = checking.effects.as_slice() else {
        panic!("expected status check effect");
    };
    assert_eq!(check.operation, write.operation);
    assert_eq!(check.intent, EditWriteIntent::Status {});
    let saved_digest = "b".repeat(64);
    let applied = event(
        &mut model,
        UiEvent::EditWriteResult {
            request_id: check.request_id.clone(),
            operation: write.operation.clone(),
            outcome: EditWriteOutcome::Applied {
                sha256: saved_digest,
                undo_until_unix_ms: Some(5_000),
            },
        },
    );
    assert!(!applied.view.document_dirty);
    let [UiEffect::Inspect { request: refresh }] = applied.effects.as_slice() else {
        panic!("expected post-save inspection refresh");
    };
    let refreshed = event(&mut model, result(refresh, report()));
    assert!(visible(&refreshed.view, "workbench-write-footer"));
    assert!(visible(&refreshed.view, "undo-workbench-edit"));
    let refreshed_source = source_request(&refreshed);
    event(
        &mut model,
        source_result(&refreshed_source, "fn updated() {}\n".into()),
    );
    let undoing = event(
        &mut model,
        UiEvent::UndoEdit {
            applied_operation: write.operation.clone(),
        },
    );
    let [UiEffect::EditWrite { request: undo }] = undoing.effects.as_slice() else {
        panic!("expected undo managed write effect");
    };
    assert_eq!(
        undo.intent,
        EditWriteIntent::Undo {
            applied_operation: write.operation.clone()
        }
    );
}

#[test]
fn legacy_mail_open_navigates_to_agents_without_mail_requests() {
    let mut model = connected_portal();
    let output = event(&mut model, UiEvent::OpenMail {});
    assert!(
        output.effects.is_empty(),
        "unconfigured Agents performs no I/O"
    );
    assert!(visible(&output.view, "agents"));
    assert!(!visible(&output.view, "mail"));
    assert!(output
        .view
        .buttons
        .iter()
        .any(|b| b.id == "open-agents" && b.pressed == Some(true)));
}

#[test]
fn dirty_source_editor_survives_agents_pane_switch_without_weakening_file_fences() {
    let mut model = connected();
    let request = inspect(&mut model);
    event(&mut model, result(&request, report()));
    let selected = event(
        &mut model,
        UiEvent::SelectEntry {
            report: request.token.clone(),
            value: 1,
        },
    );
    let source = source_request(&selected);
    event(
        &mut model,
        source_result(&source, "fn original() {}\n".into()),
    );
    let opened = event(
        &mut model,
        UiEvent::OpenDocument {
            report: request.token.clone(),
            entry: 1,
        },
    );
    let editor_id = match &opened
        .view
        .inputs
        .iter()
        .find(|b| b.id == "document-text")
        .unwrap()
        .action
    {
        Some(FilterAction::SetDocument { editor_id }) => editor_id.clone(),
        _ => panic!("owned editor action"),
    };
    let draft = "fn retained_draft() {}\n";
    let dirty = event(
        &mut model,
        UiEvent::SetDocument {
            editor_id,
            value: draft.into(),
        },
    );
    assert!(dirty.view.document_dirty);
    let agents = event(&mut model, UiEvent::OpenAgents {});
    assert!(visible(&agents.view, "agents"));
    assert!(agents.view.document_dirty);
    let back = event(&mut model, UiEvent::OpenWorkbench {});
    assert!(back.view.document_dirty);
    assert_eq!(
        back.view
            .inputs
            .iter()
            .find(|b| b.id == "document-text")
            .unwrap()
            .value,
        draft
    );
    let blocked = event(
        &mut model,
        UiEvent::SelectProject {
            value: "other".into(),
        },
    );
    assert!(blocked.effects.is_empty());
    assert!(blocked.view.document_dirty);
    assert_eq!(
        blocked
            .view
            .inputs
            .iter()
            .find(|b| b.id == "document-text")
            .unwrap()
            .value,
        draft
    );
}
