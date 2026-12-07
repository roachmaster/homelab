fn local_intents(key: &RequestToken) -> Vec<UiEvent> {
    vec![
        UiEvent::SelectEntry {
            report: key.clone(),
            value: 1,
        },
        UiEvent::ToggleEntry {
            report: key.clone(),
            value: 0,
        },
        UiEvent::SelectDeclaration {
            report: key.clone(),
            entry: 1,
            value: 1,
        },
        UiEvent::SelectProblem {
            report: key.clone(),
            entry: 1,
            value: 0,
        },
        UiEvent::SetFileFilter {
            report: key.clone(),
            value: "lib".into(),
        },
        UiEvent::SetSymbolFilter {
            report: key.clone(),
            entry: 1,
            value: "run".into(),
        },
        UiEvent::MoreTree {
            report: key.clone(),
        },
        UiEvent::MoreOutline {
            report: key.clone(),
            entry: 1,
        },
        UiEvent::MoreShape {
            report: key.clone(),
        },
        UiEvent::PreviousShape {
            report: key.clone(),
        },
        UiEvent::MoreProblems {
            report: key.clone(),
        },
        UiEvent::PreviousTree {
            report: key.clone(),
        },
        UiEvent::PreviousOutline {
            report: key.clone(),
            entry: 1,
        },
        UiEvent::PreviousProblems {
            report: key.clone(),
        },
    ]
}
fn text_named(m: &UiModel, id: &str) -> String {
    m.view()
        .texts
        .into_iter()
        .find(|t| t.id == id)
        .unwrap()
        .text
}
fn rows_named(m: &UiModel, id: &str) -> Vec<view::RowView> {
    m.view()
        .lists
        .into_iter()
        .find(|t| t.id == id)
        .unwrap()
        .rows
}
fn action_event(action: &view::RowAction) -> UiEvent {
    serde_json::from_str(&serde_json::to_string(action).unwrap()).unwrap()
}
/// Exercise the public paging controls without assuming which limit (row count
/// or serialized bytes) ends a page. Prove complete, disjoint coverage, exact
/// range captions, effect-free transitions and reversible cursor history.
fn collect_paged_rows(
    m: &mut UiModel,
    list: &str,
    summary: &str,
    more: &str,
    previous: &str,
    expected: usize,
) -> Vec<view::RowView> {
    let mut all = Vec::new();
    let mut pages = Vec::new();
    loop {
        let rows = rows_named(m, list);
        assert!(!rows.is_empty() && rows.len() <= 256);
        assert!(serde_json::to_vec(&rows).unwrap().len() <= 192 * 1024);
        assert!(text_named(m, summary).starts_with(&format!(
            "Rows {}–{} of {expected}",
            all.len() + 1,
            all.len() + rows.len()
        )));
        all.extend(rows.clone());
        pages.push(rows);
        assert!(
            all.len() <= expected,
            "paging must progress without repeating rows"
        );
        let button = m.view().buttons.into_iter().find(|b| b.id == more).unwrap();
        if button.disabled {
            break;
        }
        assert!(event(m, action_event(button.action.as_ref().unwrap()))
            .effects
            .is_empty());
    }
    assert_eq!(all.len(), expected);
    let unique = all
        .iter()
        .map(|r| &r.id)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        unique.len(),
        expected,
        "no duplicate or omitted rows across windows"
    );
    assert!(pages.len() > 1, "fixture must exercise real pagination");
    for page in pages[..pages.len() - 1].iter().rev() {
        let button = m
            .view()
            .buttons
            .into_iter()
            .find(|b| b.id == previous)
            .unwrap();
        assert!(!button.disabled);
        assert!(event(m, action_event(button.action.as_ref().unwrap()))
            .effects
            .is_empty());
        assert_eq!(&rows_named(m, list), page);
    }
    assert!(
        m.view()
            .buttons
            .iter()
            .find(|b| b.id == previous)
            .unwrap()
            .disabled
    );
    all
}
#[test]
fn every_report_intent_is_keyed_and_old_reused_ids_cannot_mutate_any_local_state() {
    let mut m = connected();
    let old = inspect(&mut m);
    event(&mut m, result(&old, report()));
    let queued = local_intents(&old.token);
    let new = inspect(&mut m);
    assert!(m.view().lists.iter().all(|list| list.rows.is_empty()));
    let loading = m.view();
    for e in &queued {
        assert!(event(&mut m, e.clone()).effects.is_empty());
        assert_eq!(m.view(), loading);
    }
    event(&mut m, result(&new, report()));
    let prior = m.view();
    for e in queued {
        assert!(event(&mut m, e).effects.is_empty());
        assert_eq!(m.view(), prior);
    }
    // Full equality includes all three correlation fields, not only revision.
    for key in [
        RequestToken {
            session_epoch: "other-session".into(),
            ..new.token.clone()
        },
        RequestToken {
            request_id: "other-request".into(),
            ..new.token.clone()
        },
        RequestToken {
            revision: new.token.revision + 1,
            ..new.token.clone()
        },
    ] {
        for e in local_intents(&key) {
            event(&mut m, e);
            assert_eq!(m.view(), prior);
        }
    }
}
#[test]
fn local_wire_actions_require_keys_and_projected_action_codecs_are_typed() {
    for (kind, fields) in [
        ("select_entry", r#", "value":0"#),
        ("toggle_entry", r#", "value":0"#),
        ("select_declaration", r#", "entry":1,"value":0"#),
        ("select_problem", r#", "entry":1,"value":0"#),
        ("set_file_filter", r#", "value":"x"#),
        ("set_symbol_filter", r#", "entry":1,"value":"x"#),
        ("more_tree", ""),
        ("more_outline", r#", "entry":1"#),
        ("more_problems", ""),
        ("more_shape", ""),
        ("previous_shape", ""),
        ("previous_tree", ""),
        ("previous_outline", r#", "entry":1"#),
        ("previous_problems", ""),
    ] {
        assert!(
            serde_json::from_str::<UiEvent>(&format!(r#"{{"kind":"{kind}"{fields}}}"#)).is_err(),
            "{kind} accepted missing report key"
        );
    }
    let mut m = connected();
    let p = inspect(&mut m);
    event(&mut m, result(&p, report()));
    for row in rows_named(&m, "files") {
        event(&mut m, action_event(&row.action));
    }
    let v = m.view();
    for row in &v.lists.iter().find(|l| l.id == "outline").unwrap().rows {
        assert!(
            matches!(action_event(&row.action),UiEvent::SelectDeclaration{report,entry:1,..} if report==p.token)
        );
    }
    for b in v.buttons {
        if let Some(a) = b.action {
            let _: UiEvent = action_event(&a);
        }
    }
}
#[test]
fn old_outline_selection_filter_and_pagination_do_not_follow_a_file_change() {
    let mut r = report();
    let mut second = r.entries[1].clone();
    second.id = 2;
    second.name = NativeName::Utf8("other.rs".into());
    r.entries.push(second);
    r.files = 2;
    let mut m = connected();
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
        UiEvent::SetSymbolFilter {
            report: p.token.clone(),
            entry: 1,
            value: "run".into(),
        },
    );
    event(
        &mut m,
        UiEvent::SelectDeclaration {
            report: p.token.clone(),
            entry: 1,
            value: 1,
        },
    );
    event(
        &mut m,
        UiEvent::SelectEntry {
            report: p.token.clone(),
            value: 2,
        },
    );
    assert!(m
        .view()
        .inputs
        .iter()
        .find(|i| i.id == "symbol-filter")
        .unwrap()
        .value
        .is_empty());
    assert!(m.view().tables[1].rows.is_empty());
    let prior = m.view();
    for e in [
        UiEvent::SelectDeclaration {
            report: p.token.clone(),
            entry: 1,
            value: 1,
        },
        UiEvent::SetSymbolFilter {
            report: p.token.clone(),
            entry: 1,
            value: "old".into(),
        },
        UiEvent::MoreOutline {
            report: p.token.clone(),
            entry: 1,
        },
        UiEvent::PreviousOutline {
            report: p.token.clone(),
            entry: 1,
        },
    ] {
        assert!(event(&mut m, e).effects.is_empty());
        assert_eq!(m.view(), prior);
    }
}
#[test]
fn file_filter_searches_beyond_pages_reveals_ancestors_and_preserves_hidden_selection() {
    let mut r = report();
    let template = r.entries[1].clone();
    let mut dir = r.entries[0].clone();
    dir.id = 1;
    dir.parent = Some(0);
    dir.name = NativeName::Utf8("nested".into());
    r.entries[1] = dir;
    for id in 2..302 {
        let mut e = template.clone();
        e.id = id;
        e.parent = Some(1);
        e.declarations.clear();
        e.name = NativeName::Utf8(format!("file-{id}.rs"));
        r.entries.push(e);
    }
    r.files = 300;
    let mut m = connected();
    let p = inspect(&mut m);
    event(&mut m, result(&p, r));
    event(
        &mut m,
        UiEvent::SelectEntry {
            report: p.token.clone(),
            value: 2,
        },
    );
    event(
        &mut m,
        UiEvent::SetFileFilter {
            report: p.token.clone(),
            value: "file-301".into(),
        },
    );
    let rows = rows_named(&m, "files");
    assert_eq!(
        rows.iter().map(|r| r.label.as_str()).collect::<Vec<_>>(),
        ["project", "nested", "file-301.rs"]
    );
    assert_eq!(rows[2].depth, 2);
    assert!(rows[0].toggle.is_none());
    assert_eq!(text_named(&m, "selection-title"), "file-2.rs");
    assert!(text_named(&m, "workspace-summary").contains("hidden by the file filter"));
    event(
        &mut m,
        UiEvent::SetFileFilter {
            report: p.token.clone(),
            value: "FILE-301".into(),
        },
    );
    assert!(rows_named(&m, "files").is_empty());
    event(
        &mut m,
        UiEvent::SetFileFilter {
            report: p.token.clone(),
            value: String::new(),
        },
    );
    // Filtering does not mutate the user's saved directory expansion.
    assert_eq!(rows_named(&m, "files").len(), 2);
    event(
        &mut m,
        UiEvent::ToggleEntry {
            report: p.token.clone(),
            value: 1,
        },
    );
    let first_page = rows_named(&m, "files");
    let all = collect_paged_rows(
        &mut m,
        "files",
        "file-filter-summary",
        "tree-more",
        "tree-previous",
        302,
    );
    assert_eq!(
        all.iter().map(|r| r.id.clone()).collect::<Vec<_>>(),
        (0..302).map(|id| format!("entry-{id}")).collect::<Vec<_>>()
    );
    assert_eq!(rows_named(&m, "files"), first_page);
}
#[test]
fn filters_are_case_sensitive_safe_display_names_and_bounded_utf8_bytes() {
    let mut r = report();
    r.entries[1].name = NativeName::UnixBytes(vec![0xff, 0xfe]);
    let mut m = connected();
    let p = inspect(&mut m);
    event(&mut m, result(&p, r));
    for (query, count) in [("unix bytes: ff", 2), ("FF", 0), (".rs", 0)] {
        event(
            &mut m,
            UiEvent::SetFileFilter {
                report: p.token.clone(),
                value: query.into(),
            },
        );
        assert_eq!(rows_named(&m, "files").len(), count);
    }
    event(
        &mut m,
        UiEvent::SetFileFilter {
            report: p.token.clone(),
            value: "é".repeat(128),
        },
    );
    let prior = m.view();
    assert_eq!(
        m.dispatch(Input {
            now_ms: 100,
            event: UiEvent::SetFileFilter {
                report: p.token.clone(),
                value: "é".repeat(129)
            }
        }),
        Err(UiError::Limit)
    );
    assert_eq!(m.view(), prior);
    event(
        &mut m,
        UiEvent::SelectEntry {
            report: p.token.clone(),
            value: 1,
        },
    );
    event(
        &mut m,
        UiEvent::SetSymbolFilter {
            report: p.token.clone(),
            entry: 1,
            value: "é".repeat(128),
        },
    );
    let prior = m.view();
    assert_eq!(
        m.dispatch(Input {
            now_ms: 100,
            event: UiEvent::SetSymbolFilter {
                report: p.token,
                entry: 1,
                value: "é".repeat(129)
            }
        }),
        Err(UiError::Limit)
    );
    assert_eq!(m.view(), prior);
    assert_eq!(text_named(&m, "selection-title"), "⟦unix bytes: ff fe⟧");
}
#[test]
fn symbol_filter_retains_ancestor_context_and_hidden_selected_structural_details() {
    let mut r = report();
    r.entries[1].declarations.extend(
        (2..300).map(|id| declaration(id, None, DeclarationKind::Function, &format!("name{id}"))),
    );
    let mut m = connected();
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
            value: 1,
        },
    );
    event(
        &mut m,
        UiEvent::SetSymbolFilter {
            report: p.token.clone(),
            entry: 1,
            value: "name299".into(),
        },
    );
    assert_eq!(rows_named(&m, "outline").len(), 1);
    assert_eq!(rows_named(&m, "outline")[0].label, "name299");
    assert!(m.view().tables[1].rows.iter().any(|p| p.value == "run"));
    assert!(text_named(&m, "symbol-filter-summary").contains("hidden by filter"));
    event(
        &mut m,
        UiEvent::SetSymbolFilter {
            report: p.token.clone(),
            entry: 1,
            value: "run".into(),
        },
    );
    assert_eq!(
        rows_named(&m, "outline")
            .iter()
            .map(|r| r.label.as_str())
            .collect::<Vec<_>>(),
        ["Tool", "run"]
    );
    assert!(
        rows_named(&m, "declarations").is_empty(),
        "Source is the center; Outline owns declaration navigation"
    );
    assert_eq!(
        text_named(&m, "declarations-summary"),
        text_named(&m, "symbol-filter-summary")
    );
}
#[test]
fn problem_navigation_is_indexed_supplied_text_without_invented_severity_or_span() {
    let mut r = report();
    r.complete = false;
    r.entries[1].diagnostics = vec![
        "<script>not executable</script>".into(),
        "E123: supplied text, not a compiler classification".into(),
    ];
    let mut m = connected();
    let p = inspect(&mut m);
    event(&mut m, result(&p, r));
    let rows = rows_named(&m, "problems");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].label, "<script>not executable</script>");
    assert_eq!(rows[0].kind_label, "supplied diagnostic");
    event(&mut m, action_event(&rows[1].action));
    assert_eq!(text_named(&m, "selection-title"), "lib.rs");
    assert!(m.view().tables[0]
        .rows
        .iter()
        .any(|p| p.label == "Selected diagnostic" && p.value.starts_with("E123:")));
    assert!(m.view().tables[1].rows.is_empty());
    assert_eq!(m.phase(), Phase::Partial);
    assert!(text_named(&m, "problems-summary").contains("partial"));
    let prior = m.view();
    assert_eq!(
        m.dispatch(Input {
            now_ms: 100,
            event: UiEvent::SelectProblem {
                report: p.token.clone(),
                entry: 1,
                value: 2
            }
        }),
        Err(UiError::InvalidAction)
    );
    assert_eq!(m.view(), prior);
    event(
        &mut m,
        UiEvent::SelectDeclaration {
            report: p.token.clone(),
            entry: 1,
            value: 0,
        },
    );
    assert!(!rows_named(&m, "problems").iter().any(|r| r.selected));
    event(&mut m, action_event(&rows[0].action));
    assert!(m.view().tables[1].rows.is_empty());
    let next = inspect(&mut m);
    assert!(text_named(&m, "problems-summary").contains("unavailable"));
    assert!(!text_named(&m, "problems-summary").contains("0 supplied"));
    let mut partial = report();
    partial.complete = false;
    event(&mut m, result(&next, partial));
    assert!(m
        .view()
        .lists
        .iter()
        .find(|l| l.id == "problems")
        .unwrap()
        .empty_message
        .contains("unknown"));
}
#[test]
fn problems_paginate_all_strings_and_context_changes_reset_local_view_state() {
    let mut r = report();
    let template = r.entries[1].clone();
    r.entries.truncate(1);
    for id in 1..22 {
        let mut e = template.clone();
        e.id = id;
        e.diagnostics = (0..16).map(|i| format!("Diagnostic {id}:{i}")).collect();
        e.declarations.clear();
        r.entries.push(e);
    }
    r.files = 21;
    let mut m = connected();
    let p = inspect(&mut m);
    event(&mut m, result(&p, r));
    let all = collect_paged_rows(
        &mut m,
        "problems",
        "problems-summary",
        "problems-more",
        "problems-previous",
        336,
    );
    assert_eq!(
        all.iter().map(|r| r.label.clone()).collect::<Vec<_>>(),
        (1..22)
            .flat_map(|id| (0..16).map(move |i| format!("Diagnostic {id}:{i}")))
            .collect::<Vec<_>>()
    );
    event(
        &mut m,
        UiEvent::SetFileFilter {
            report: p.token.clone(),
            value: "lib".into(),
        },
    );
    event(
        &mut m,
        UiEvent::SelectProject {
            value: "other".into(),
        },
    );
    let prior = m.view();
    assert!(prior
        .inputs
        .iter()
        .all(|i| i.value.is_empty() && i.disabled));
    for e in local_intents(&p.token) {
        assert!(event(&mut m, e).effects.is_empty());
        assert_eq!(m.view(), prior);
    }
    let next = inspect(&mut m);
    event(&mut m, result(&next, report()));
    assert!(m.view().inputs.iter().all(|i| i.value.is_empty()));
}
#[test]
fn generic_denial_stays_in_workbench_and_content_conditions_do_not_invent_success() {
    let mut m = connected();
    let p = inspect(&mut m);
    event(
        &mut m,
        UiEvent::Result {
            result: ResultEvent {
                protocol_version: 1,
                token: p.token,
                node_key: p.node_key,
                project: p.project,
                outcome: Outcome::Error {
                    category: FailureKind::Denied,
                    message: "Not allowed".into(),
                },
            },
        },
    );
    assert_eq!(m.phase(), Phase::Failed);
    assert!(
        m.view()
            .visibility
            .iter()
            .find(|v| v.id == "workbench")
            .unwrap()
            .visible
    );
    assert!(!status(&m).contains("session expired"));
    for (state, expected) in [
        ("rust_unavailable", "unavailable"),
        ("binary", "Binary"),
        ("unreadable", "unknown"),
        ("too_large", "unknown"),
    ] {
        let mut r = report();
        r.complete = state == "binary";
        r.entries[1].content_status = state.into();
        r.entries[1].declarations.clear();
        if state != "rust_unavailable" {
            r.entries[1].lines = None;
        }
        let p = inspect(&mut m);
        event(&mut m, result(&p, r));
        event(
            &mut m,
            UiEvent::SelectEntry {
                report: p.token,
                value: 1,
            },
        );
        assert!(m
            .view()
            .lists
            .iter()
            .find(|l| l.id == "outline")
            .unwrap()
            .empty_message
            .contains(expected));
        assert!(!m.view().tables[0]
            .rows
            .iter()
            .any(|p| p.label == "Declarations in report"));
    }
    let mut r = report();
    r.entries.truncate(1);
    r.files = 0;
    r.bytes_read = 0;
    let p = inspect(&mut m);
    event(&mut m, result(&p, r));
    assert_eq!(m.phase(), Phase::Ready);
    assert_eq!(rows_named(&m, "files").len(), 1);
}
