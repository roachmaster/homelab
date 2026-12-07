use super::format::*;
use crate::{
    model::{Phase, UiModel},
    protocol::*,
    view::*,
};

impl UiModel {
    pub(in crate::model) fn render(&self) -> ViewModel {
        let connected = self.catalog.is_some();
        let loading = self.pending.is_some();
        let source_loading = self.pending_source.is_some();
        let can_cancel = loading || source_loading;
        let can_reload = self.phase == Phase::Failed;
        let no_project = connected && self.project.is_empty();
        let status_tone = match self.phase {
            Phase::Failed => Tone::Error,
            Phase::Partial | Phase::Cancelled => Tone::Warning,
            _ if no_project => Tone::Warning,
            Phase::Ready | Phase::Loading | Phase::Pairing => Tone::Accent,
            _ => Tone::Neutral,
        };
        let key = self.accepted_report.as_ref();
        let entry = self.current_entry();
        let file_open = entry.is_some_and(|entry| entry.kind == EntryKind::File);
        let searching = !self.explorer_filter && !self.project_query.as_str().trim().is_empty();
        let tree = self.tree_page();
        let search = self.search_page();
        let outline = self.outline_page();
        let problems = self.problems_page();
        let outline_has_rows = !outline.rows.is_empty();
        let problems_have_rows = !problems.rows.is_empty();
        let source_shape = self.source_shape();
        let shape = self.shape_page_from(source_shape.as_ref());
        let shape_details = self.shape_details(source_shape.as_ref());
        let (_, file_keep) = self.file_matches();
        let (_, symbol_keep) = self.symbol_matches();
        let hidden_entry = self
            .selected_entry
            .is_some_and(|i| !file_keep.get(i as usize).copied().unwrap_or(false));
        let hidden_symbol = self
            .selected_declaration
            .is_some_and(|i| !symbol_keep.get(i as usize).copied().unwrap_or(false));
        let nodes = self
            .catalog
            .as_ref()
            .map(|c| {
                c.nodes
                    .iter()
                    .map(|n| OptionView {
                        value: n.key.clone(),
                        label: n.label.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let selected_node = self.selected_node();
        let projects = selected_node
            .map(|n| {
                n.projects
                    .iter()
                    .map(|p| OptionView {
                        value: p.alias.clone(),
                        label: p.label.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let workbench_node = selected_node.filter(|_| self.workbench);
        let workbench_context = workbench_node
            .map(|node| {
                node.projects
                    .iter()
                    .find(|project| project.alias == self.project)
                    .map_or_else(
                        || node.label.clone(),
                        |project| format!("{} / {}", node.label, project.label),
                    )
            })
            .unwrap_or_default();
        let mut details = Vec::new();
        let mut declaration_details = Vec::new();
        if let Some(e) = entry {
            details.push(prop("Name", name_label(&e.name)));
            if let Some(report) = &self.report {
                details.push(prop("Path in report", entry_path(report, e)));
            }
            details.push(prop("Kind", entry_label(e.kind)));
            if let Some(n) = e.size_bytes {
                details.push(prop("Bytes", n.to_string()));
            }
            if let Some(n) = e.lines {
                details.push(prop("Lines", n.to_string()));
            }
            if !e.content_status.is_empty() {
                details.push(prop("Content", content_label(e)));
            }
            if e.content_status == "text" {
                details.push(prop(
                    "Declarations in report",
                    e.declarations.len().to_string(),
                ));
            }
            if hidden_entry {
                details.push(prop(
                    "Explorer",
                    "Selected entry is hidden by the file filter.",
                ));
            }
            for (index, message) in e.diagnostics.iter().enumerate() {
                details.push(prop(
                    if self.selected_problem == Some((e.id, index as u16)) {
                        "Selected diagnostic"
                    } else {
                        "Diagnostic"
                    },
                    message,
                ));
            }
            if let Some(d) = self
                .selected_declaration
                .and_then(|i| e.declarations.get(i as usize))
            {
                declaration_details.push(prop("Declaration", &d.name));
                declaration_details.push(prop("Declaration kind", declaration_label(d.kind)));
                declaration_details.push(prop(
                    "Span",
                    format!(
                        "{}:{}–{}:{} (end exclusive; columns zero-based)",
                        d.span.start.line, d.span.start.column, d.span.end.line, d.span.end.column
                    ),
                ));
                if hidden_symbol {
                    declaration_details.push(prop(
                        "Outline",
                        "Selected declaration is hidden by the symbol filter.",
                    ));
                }
                if let Some(inline) = d.module_inline {
                    declaration_details.push(prop(
                        "Module",
                        if inline {
                            "inline"
                        } else {
                            "external declaration; not resolved"
                        },
                    ));
                }
                if let Some(imp) = &d.implementation {
                    declaration_details.push(prop("Impl target", &imp.target));
                    if let Some(t) = &imp.trait_path {
                        declaration_details.push(prop("Trait", t));
                    }
                    declaration_details.push(prop("Unsafe impl", imp.is_unsafe.to_string()));
                    declaration_details.push(prop("Negative impl", imp.negative.to_string()));
                }
            }
        }
        let summary = self.report.as_ref().map(summary).unwrap_or_else(|| "Read-only source and Rust declarations. No project inspection has been accepted yet.".into());
        let workspace_summary = if let Some(e) = entry {
            let hidden = if hidden_entry {
                " Selected entry is hidden by the file filter."
            } else {
                ""
            };
            format!("{}{}", entry_overview(e), hidden)
        } else if loading {
            "Inspection is in progress. The previous report was cleared; Cancel stops waiting locally.".into()
        } else if connected && self.project.is_empty() {
            "No allowed project is available on this node. Choose another admitted node; no arbitrary path can be inspected.".into()
        } else {
            "Choose an allowed node and project, then Refresh project. Find a file or function to read its checked source.".into()
        };
        let file_summary = if self.report.is_none() {
            "No accepted report. Filters apply only to inspected names.".into()
        } else {
            format!(
                "{} · {} name matches{}",
                tree.range(),
                tree.matches,
                if hidden_entry {
                    " Selection hidden by filter."
                } else {
                    ""
                }
            )
        };
        let symbol_summary = if entry.is_none() {
            "Select an inspected file. No source-content search.".into()
        } else {
            format!(
                "{} · {} declaration matches{}",
                outline.range(),
                outline.matches,
                if hidden_symbol {
                    " Selection hidden by filter."
                } else {
                    ""
                }
            )
        };
        let problems_summary = match &self.report {
            None => "No accepted report; diagnostic count is unavailable.".into(),
            Some(r) => format!("{} · {} supplied diagnostics in this {} report. No compiler severity or source location is inferred.{}",problems.range(),problems.total,if r.complete { "complete" } else { "partial" },if r.complete { "" } else { " Missing diagnostics do not mean a clean or complete project." }),
        };
        let outline_empty_message = entry
            .filter(|entry| entry.kind == EntryKind::File)
            .map(|e| outline_empty(e, !self.symbol_filter.is_empty()))
            .unwrap_or("No file selected")
            .to_owned();
        let opaque_entries = source_shape
            .as_ref()
            .map(|shape| {
                shape
                    .groups
                    .iter()
                    .map(|group| group.opaque_entries)
                    .sum::<usize>()
            })
            .unwrap_or(0);
        let shape_summary = match &self.report {
            None => "No accepted report. Inspect a project to inventory its source shape.".into(),
            Some(report) => format!("{} · {} inspected report. {opaque_entries} opaque entries may conceal sources or boundaries. Counts describe observed source only; absent or unreadable content is unknown. Select a group or source row for group counts and file details.", shape.range(), if report.complete { "Complete" } else { "Partial" }),
        };
        let shape_more = shape.more();
        let tree_more = tree.more();
        let outline_more = outline.more();
        let problems_more = problems.more();
        let search_more = search.more();
        let context = SelectionContext {
            report: self.accepted_report.clone(),
            entry: self.selected_entry,
            declaration: self.selected_declaration,
        };
        let target_span = entry
            .and_then(|e| {
                self.selected_declaration
                    .and_then(|id| e.declarations.get(id as usize))
            })
            .map(|d| d.span);
        let source_binding = self
            .source
            .as_ref()
            .map(|s| s.binding(context.clone(), target_span))
            .unwrap_or_else(|| SourceBinding {
                id: "source-view",
                context: context.clone(),
                text: String::new(),
                first_line: 1,
                first_column: 0,
                total_lines: 0,
                target_span,
                markdown: None,
            });
        let source_range = self.source.as_ref().map(|s| s.range()).unwrap_or_default();
        let source_status = if source_loading {
            "Loading source…".into()
        } else {
            self.source_message.clone()
        };
        let search_summary = format!("{} · files and Rust symbols in the {} inspection. Name search, not source-content search.", search.range(), if self.report.as_ref().is_some_and(|r| r.complete) { "loaded" } else { "partial" });
        let navigation =
            (self.navigation_revision > 0 && key.is_some()).then_some(self.navigation_revision);

        let mut view = ViewModel {
            checks: vec![],
            document_dirty: false,
            panes: vec![
                PaneBinding {
                    id: "workspace-panel",
                    context: context.clone(),
                    reveal: if entry.is_some_and(|e| e.kind == EntryKind::File) {
                        navigation
                    } else {
                        None
                    },
                },
                PaneBinding {
                    id: "explorer-panel",
                    context,
                    reveal: if entry.is_some_and(|e| e.kind != EntryKind::File) {
                        navigation
                    } else {
                        None
                    },
                },
            ],
            sources: vec![source_binding],
            texts: vec![
                tone_text(
                    "status",
                    if source_loading {
                        "Loading file…".into()
                    } else {
                        self.message.clone()
                    },
                    status_tone,
                ),
                tone_text(
                    "phase-label",
                    if no_project {
                        "No allowed project"
                    } else {
                        phase_label(self.phase)
                    },
                    status_tone,
                ),
                text("workbench-context", workbench_context),
                text(
                    "explorer-summary",
                    format!(
                        "{} matches{}",
                        if searching {
                            search.matches
                        } else {
                            tree.matches
                        },
                        if hidden_entry {
                            " · selection hidden by filter"
                        } else {
                            ""
                        }
                    ),
                ),
                text(
                    "problems-panel-switch",
                    self.report.as_ref().map_or_else(
                        || "Problems".into(),
                        |_| format!("Problems ({})", problems.total),
                    ),
                ),
                text("source-status", source_status),
                text("source-range", source_range),
                text("search-summary", search_summary),
                text(
                    "inspect-label",
                    if key.is_some() {
                        "Refresh"
                    } else {
                        "Open project"
                    },
                ),
                text("source-shape-summary", shape_summary),
                text("summary", summary),
                tone_text(
                    "workspace-summary",
                    workspace_summary,
                    if hidden_entry || entry.is_some_and(|e| e.content_status == "rust_unavailable")
                    {
                        Tone::Warning
                    } else {
                        Tone::Neutral
                    },
                ),
                text(
                    "selection-title",
                    entry
                        .map(|e| self.entry_name(e))
                        .unwrap_or_else(|| "Project overview".into()),
                ),
                text(
                    "selection-context",
                    if connected {
                        format!("{} / {}", self.node, self.project)
                    } else {
                        "Not connected".into()
                    },
                ),
                text("file-filter-summary", file_summary),
                text("symbol-filter-summary", symbol_summary.clone()),
                text("declarations-summary", symbol_summary),
                text("problems-summary", problems_summary),
            ],
            choices: vec![
                SelectBinding {
                    id: "node",
                    value: self.node.clone(),
                    disabled: !connected,
                    options: nodes,
                },
                SelectBinding {
                    id: "project",
                    value: self.project.clone(),
                    disabled: !connected,
                    options: projects,
                },
            ],
            inputs: vec![
                InputBinding {
                    id: "project-query",
                    value: if self.explorer_filter {
                        self.file_filter.as_str().to_owned()
                    } else {
                        self.project_query.as_str().to_owned()
                    },
                    disabled: key.is_none(),
                    max_bytes: MAX_FILTER_BYTES,
                    action: key.map(|k| FilterAction::SetExplorerQuery {
                        report: k.clone(),
                        entry_names: self.explorer_filter,
                    }),
                },
                InputBinding {
                    id: "symbol-filter",
                    value: self.symbol_filter.as_str().to_owned(),
                    disabled: entry.is_none(),
                    max_bytes: MAX_FILTER_BYTES,
                    action: key.zip(entry).map(|(k, e)| FilterAction::SetSymbolFilter {
                        report: k.clone(),
                        entry: e.id,
                    }),
                },
            ],
            buttons: vec![
                ButtonBinding {
                    id: "explorer-filter-mode",
                    disabled: key.is_none(),
                    pressed: Some(self.explorer_filter),
                    action: key.map(|report| RowAction::ToggleExplorerFilter {
                        report: report.clone(),
                    }),
                },
                button("workspace-panel-switch", !file_open, None),
                button("pair", self.pairing.is_some() || connected, None),
                button(
                    "inspect",
                    !connected || loading || self.project.is_empty(),
                    None,
                ),
                button("cancel", !can_cancel, None),
                button("refresh-inspection", self.pending.is_none(), None),
                button(
                    "search-more",
                    !search_more,
                    key.map(|k| RowAction::MoreSearch { report: k.clone() }),
                ),
                button(
                    "search-previous",
                    self.search_window.history.is_empty(),
                    key.map(|k| RowAction::PreviousSearch { report: k.clone() }),
                ),
                button(
                    "source-more",
                    !self.source.as_ref().is_some_and(|s| s.has_next()),
                    key.zip(entry).map(|(k, e)| RowAction::MoreSource {
                        report: k.clone(),
                        entry: e.id,
                    }),
                ),
                button(
                    "source-previous",
                    !self.source.as_ref().is_some_and(|s| s.has_previous()),
                    key.zip(entry).map(|(k, e)| RowAction::PreviousSource {
                        report: k.clone(),
                        entry: e.id,
                    }),
                ),
                button(
                    "shape-more",
                    !shape_more,
                    key.map(|k| RowAction::MoreShape { report: k.clone() }),
                ),
                button(
                    "shape-previous",
                    self.shape_window.history.is_empty(),
                    key.map(|k| RowAction::PreviousShape { report: k.clone() }),
                ),
                button(
                    "tree-more",
                    !tree_more,
                    key.map(|k| RowAction::MoreTree { report: k.clone() }),
                ),
                button(
                    "outline-more",
                    !outline_more,
                    key.zip(entry).map(|(k, e)| RowAction::MoreOutline {
                        report: k.clone(),
                        entry: e.id,
                    }),
                ),
                button(
                    "problems-more",
                    !problems_more,
                    key.map(|k| RowAction::MoreProblems { report: k.clone() }),
                ),
                button(
                    "tree-previous",
                    self.tree_window.history.is_empty(),
                    key.map(|k| RowAction::PreviousTree { report: k.clone() }),
                ),
                button(
                    "outline-previous",
                    self.outline_window.history.is_empty(),
                    key.zip(entry).map(|(k, e)| RowAction::PreviousOutline {
                        report: k.clone(),
                        entry: e.id,
                    }),
                ),
                button(
                    "problems-previous",
                    self.problems_window.history.is_empty(),
                    key.map(|k| RowAction::PreviousProblems { report: k.clone() }),
                ),
            ],
            lists: vec![
                ListBinding {
                    id: "files",
                    context: None,
                    rows: tree.rows,
                    empty_message: if self.report.is_some() {
                        "No entry names match this filter in the accepted report."
                    } else {
                        "Inspect a project to browse its structure."
                    }
                    .into(),
                },
                ListBinding {
                    id: "outline",
                    context: None,
                    rows: outline.rows,
                    empty_message: outline_empty_message,
                },
                ListBinding {
                    id: "declarations",
                    context: None,
                    rows: vec![],
                    empty_message: "Use Outline or Find to navigate declarations in this file."
                        .into(),
                },
                ListBinding {
                    id: "problems",
                    context: None,
                    rows: problems.rows,
                    empty_message: match &self.report {
                        None => "Inspect a project to see problems",
                        Some(r) if !r.complete => {
                            "No supplied diagnostics; other content is unknown."
                        }
                        Some(_) => "No problems detected in this inspection.",
                    }
                    .into(),
                },
                ListBinding {
                    id: "source-shape",
                    context: None,
                    rows: shape.rows,
                    empty_message: "No source shape is available in the accepted report.".into(),
                },
                ListBinding {
                    id: "search-results",
                    context: None,
                    rows: search.rows,
                    empty_message: "No matching file or Rust symbol names in this inspection."
                        .into(),
                },
            ],
            tables: vec![
                TableBinding {
                    id: "details",
                    rows: details,
                },
                TableBinding {
                    id: "declaration-details",
                    rows: declaration_details,
                },
                TableBinding {
                    id: "source-shape-details",
                    rows: shape_details,
                },
            ],
            visibility: vec![
                visible("workbench-context", workbench_node.is_some()),
                visible("ide-header-actions", connected),
                visible("workbench-header-actions", connected && self.workbench),
                visible("selection-title", file_open),
                visible("file-empty", !file_open),
                visible(
                    "workspace-summary",
                    hidden_entry
                        || entry.is_some_and(|entry| entry.content_status == "rust_unavailable"),
                ),
                visible(
                    "symbol-filter-summary",
                    outline_has_rows || !self.symbol_filter.is_empty(),
                ),
                visible(
                    "symbol-filter",
                    file_open && (outline_has_rows || !self.symbol_filter.is_empty()),
                ),
                visible("problems-summary", problems_have_rows),
                visible("inspection-actions", can_cancel || can_reload),
                visible("cancel", can_cancel),
                visible("refresh-inspection", self.pending.is_some()),
                visible("reload-session", can_reload),
                visible("search-panel", searching),
                visible("files-panel", !searching),
                visible("source-panel", file_open),
                visible(
                    "status",
                    !connected
                        || self.workbench
                            && (can_cancel
                                || can_reload
                                || no_project
                                || matches!(self.phase, Phase::Partial | Phase::Cancelled)),
                ),
                visible("connection", !connected),
                visible(
                    "pair-panel",
                    !connected && self.pairing_required && self.pairing.is_none(),
                ),
                visible("workbench", connected && self.workbench),
                visible("workspace", connected),
                visible(
                    "declaration-details-panel",
                    self.selected_declaration.is_some(),
                ),
                visible("file-metadata-panel", entry.is_some()),
                visible("file-declarations-panel", file_open),
                visible("ide-navigation", connected),
                visible("workbench-source-content", self.editor.is_none()),
            ],
            transcripts: vec![],
            badges: vec![],
            metric_cards: vec![],
            timelines: vec![],
            flow_diagrams: vec![],
        };
        view.buttons.push(ButtonBinding {
            id: "open-workbench",
            disabled: !connected || self.workbench,
            pressed: Some(connected && self.workbench),
            action: None,
        });
        self.project_write(&mut view);
        self.project_editor(&mut view);
        self.agents.project(
            &mut view,
            connected,
            self.catalog.as_ref().is_some_and(|c| c.work_enabled),
            self.catalog.as_ref().is_some_and(|c| c.usage_enabled),
        );
        view
    }
}
