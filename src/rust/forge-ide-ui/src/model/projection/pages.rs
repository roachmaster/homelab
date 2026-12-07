use super::format::*;
use super::paging::{included, page, RowPage};
use crate::{model::UiModel, protocol::*, view::*};

impl UiModel {
    pub(super) fn entry_name(&self, entry: &EntryView) -> String {
        if entry.parent.is_none() && matches!(&entry.name, NativeName::Utf8(name) if name == ".") {
            self.selected_node()
                .and_then(|node| {
                    node.projects
                        .iter()
                        .find(|project| project.alias == self.project)
                })
                .map(|project| project.label.clone())
                .unwrap_or_else(|| self.project.clone())
        } else {
            name_label(&entry.name)
        }
    }
    pub(super) fn file_matches(&self) -> (Vec<bool>, Vec<bool>) {
        let Some(report) = &self.report else {
            return (vec![], vec![]);
        };
        let matches: Vec<_> = report
            .entries
            .iter()
            .map(|e| self.file_filter.matches(&self.entry_name(e)))
            .collect();
        let keep = included(report.entries.iter().map(|e| e.parent), &matches);
        (matches, keep)
    }
    pub(super) fn symbol_matches(&self) -> (Vec<bool>, Vec<bool>) {
        let Some(entry) = self.current_entry() else {
            return (vec![], vec![]);
        };
        let matches: Vec<_> = entry
            .declarations
            .iter()
            .map(|d| self.symbol_filter.matches(&d.name))
            .collect();
        let keep = included(entry.declarations.iter().map(|d| d.parent), &matches);
        (matches, keep)
    }
    pub(in crate::model) fn tree_page(&self) -> RowPage {
        let (Some(report), Some(key)) = (&self.report, &self.accepted_report) else {
            return page([], 0, 0, &self.tree_window);
        };
        let (matches, keep) = self.file_matches();
        let filtering = !self.file_filter.is_empty();
        let mut visible = vec![false; report.entries.len()];
        let mut depths = vec![0; report.entries.len()];
        let mut rows = Vec::new();
        for e in &report.entries {
            let i = e.id as usize;
            let parent_visible = match e.parent {
                None => true,
                Some(parent) => {
                    depths[i] = depths[parent as usize] + 1;
                    // Filtering reveals all matching descendant paths regardless
                    // of saved expansion; clearing restores the user's expansions.
                    visible[parent as usize] && (filtering || self.expanded.contains(&parent))
                }
            };
            visible[i] = keep[i] && parent_visible;
            if !visible[i] {
                continue;
            }
            let directory = e.kind == EntryKind::Directory;
            rows.push(RowView {
                summary: None,
                id: format!("entry-{}", e.id),
                parent: e.parent.map(|p| format!("entry-{p}")),
                label: self.entry_name(e),
                glyph: entry_glyph(e.kind).into(),
                icon: match e.kind {
                    EntryKind::Directory => RowIcon::Folder,
                    EntryKind::File => RowIcon::Document,
                    _ => RowIcon::Symbol,
                },
                kind_label: entry_label(e.kind),
                secondary: entry_secondary(e),
                depth: depths[i],
                selected: self.selected_entry == Some(e.id),
                expanded: directory.then(|| filtering || self.expanded.contains(&e.id)),
                action: RowAction::SelectEntry {
                    report: key.clone(),
                    value: e.id,
                },
                // During a name filter ancestor paths are deliberately revealed.
                // No misleading collapse action that cannot hide a matching child.
                toggle: (directory && !filtering).then(|| RowAction::ToggleEntry {
                    report: key.clone(),
                    value: e.id,
                }),
            });
        }
        let total = rows.len();
        page(
            rows,
            total,
            matches.iter().filter(|&&m| m).count(),
            &self.tree_window,
        )
    }
    pub(in crate::model) fn search_page(&self) -> RowPage {
        let (Some(report), Some(key)) = (&self.report, &self.accepted_report) else {
            return page([], 0, 0, &self.search_window);
        };
        let query = self.project_query.as_str().trim().to_lowercase();
        if query.is_empty() {
            return page([], 0, 0, &self.search_window);
        }
        let mut matches = Vec::new();
        for e in &report.entries {
            if e.kind == EntryKind::File && entry_path(report, e).to_lowercase().contains(&query) {
                matches.push((e.id, None));
            }
            for d in &e.declarations {
                if d.name.to_lowercase().contains(&query) {
                    matches.push((e.id, Some(d.id)));
                }
            }
        }
        let total = matches.len();
        let rows = matches.into_iter().map(|(entry, declaration)| {
            let e = &report.entries[entry as usize];
            let d = declaration.map(|id| &e.declarations[id as usize]);
            let path = entry_path(report, e);
            // The selected details retain the complete path. An extreme path must
            // still fit a row and make pagination progress at every valid limit.
            let path = if path.len() > MAX_TEXT_BYTES {
                let mut at = path.len() - (MAX_TEXT_BYTES - 3);
                while !path.is_char_boundary(at) {
                    at += 1;
                }
                format!("…{}", &path[at..])
            } else {
                path
            };
            RowView {
                summary: None,
                id: format!(
                    "search-{entry}-{}",
                    declaration
                        .map(|d| d.to_string())
                        .unwrap_or_else(|| "file".into())
                ),
                label: d
                    .map(|d| d.name.clone())
                    .unwrap_or_else(|| self.entry_name(e)),
                glyph: d.map(|d| declaration_glyph(d.kind)).unwrap_or("≡").into(),
                icon: if d.is_some() {
                    RowIcon::Symbol
                } else {
                    RowIcon::Document
                },
                kind_label: d.map(|d| declaration_label(d.kind)).unwrap_or("file"),
                parent: None,
                secondary: d
                    .map(|d| format!("{path} · line {}", d.span.start.line))
                    .unwrap_or(path),
                depth: 0,
                selected: self.selected_entry == Some(entry)
                    && self.selected_declaration == declaration,
                expanded: None,
                action: RowAction::SelectSearchResult {
                    report: key.clone(),
                    entry,
                    declaration,
                },
                toggle: None,
            }
        });
        page(rows, total, total, &self.search_window)
    }
    pub(in crate::model) fn outline_page(&self) -> RowPage {
        let (Some(e), Some(key)) = (self.current_entry(), &self.accepted_report) else {
            return page([], 0, 0, &self.outline_window);
        };
        let (matches, keep) = self.symbol_matches();
        let mut depths = vec![0; e.declarations.len()];
        let mut rows = Vec::new();
        for d in &e.declarations {
            if let Some(parent) = d.parent {
                depths[d.id as usize] = depths[parent as usize] + 1;
            }
            if !keep[d.id as usize] {
                continue;
            }
            rows.push(RowView {
                summary: None,
                id: format!("declaration-{}-{}", e.id, d.id),
                parent: d.parent.map(|p| format!("declaration-{}-{p}", e.id)),
                label: d.name.clone(),
                glyph: declaration_glyph(d.kind).into(),
                icon: RowIcon::Symbol,
                kind_label: declaration_label(d.kind),
                secondary: format!(
                    "{} · {}:{}",
                    declaration_label(d.kind),
                    d.span.start.line,
                    d.span.start.column
                ),
                depth: depths[d.id as usize],
                selected: self.selected_declaration == Some(d.id),
                expanded: None,
                action: RowAction::SelectDeclaration {
                    report: key.clone(),
                    entry: e.id,
                    value: d.id,
                },
                toggle: None,
            });
        }
        let total = rows.len();
        page(
            rows,
            total,
            matches.iter().filter(|&&m| m).count(),
            &self.outline_window,
        )
    }
    pub(in crate::model) fn problems_page(&self) -> RowPage {
        let (Some(report), Some(key)) = (&self.report, &self.accepted_report) else {
            return page([], 0, 0, &self.problems_window);
        };
        let total = report.entries.iter().map(|e| e.diagnostics.len()).sum();
        let rows = report.entries.iter().flat_map(|e| {
            e.diagnostics
                .iter()
                .enumerate()
                .map(move |(index, text)| RowView {
                    summary: None,
                    id: format!("problem-{}-{index}", e.id),
                    parent: None,
                    label: text.clone(),
                    secondary: problem_context(report, e),
                    glyph: "!".into(),
                    icon: RowIcon::Symbol,
                    kind_label: "supplied diagnostic",
                    depth: 0,
                    selected: self.selected_problem == Some((e.id, index as u16)),
                    expanded: None,
                    action: RowAction::SelectProblem {
                        report: key.clone(),
                        entry: e.id,
                        value: index as u16,
                    },
                    toggle: None,
                })
        });
        page(rows, total, total, &self.problems_window)
    }
    pub(in crate::model) fn shape_page(&self) -> RowPage {
        let shape = self.source_shape();
        self.shape_page_from(shape.as_ref())
    }
    pub(super) fn source_shape(&self) -> Option<crate::shape::SourceShape> {
        self.report
            .as_ref()
            .and_then(|report| crate::shape::SourceShape::from_report(report).ok())
    }
    pub(super) fn shape_page_from(&self, shape: Option<&crate::shape::SourceShape>) -> RowPage {
        let (Some(report), Some(key), Some(shape)) = (&self.report, &self.accepted_report, shape)
        else {
            return page([], 0, 0, &self.shape_window);
        };
        let mut rows = Vec::new();
        for (index, group) in shape.groups.iter().enumerate() {
            if group.manifest.is_none() && group.entries.is_empty() {
                continue;
            }
            let group_id = format!("shape-group-{index}");
            let target = group
                .manifest
                .or_else(|| group.entries.first().copied())
                .unwrap_or(group.directory);
            let directory = &report.entries[group.directory as usize];
            let context = format!("Group entry {target}");
            rows.push(shape_row(
                group_id.clone(),
                None,
                0,
                if group.manifest.is_some() {
                    format!(
                        "{} · Cargo.toml directory (unverified)",
                        name_label(&directory.name)
                    )
                } else {
                    "Unassigned sources · no observed Cargo.toml ancestor".into()
                },
                format!("Entry {} · {}", target, shape_counts(&group.counts)),
                "group",
                target,
                key,
                self.selected_entry.filter(|_| group.manifest.is_some()),
            ));
            for t in &group.traits {
                let entry = &report.entries[t.location.entry as usize];
                let declaration = &entry.declarations[t.location.declaration as usize];
                let trait_id = format!("shape-trait-{}-{}", entry.id, declaration.id);
                rows.push(shape_row(trait_id.clone(), Some(group_id.clone()), 1,
                    declaration.name.clone(),
                    format!("{context} · {} tentative candidate structs · {} header-matching impl blocks · entry {} · {}:{}", t.candidate_structs.len(), t.impl_blocks, entry.id, declaration.span.start.line, declaration.span.start.column),
                    "trait", entry.id, key, None));
                for candidate in &t.candidate_structs {
                    let entry = &report.entries[candidate.entry as usize];
                    let declaration = &entry.declarations[candidate.declaration as usize];
                    rows.push(shape_row(
                        format!("{trait_id}-candidate-{}-{}", entry.id, declaration.id),
                        Some(trait_id.clone()),
                        2,
                        declaration.name.clone(),
                        format!(
                            "{context} · Tentative local header match · entry {} · {}:{}",
                            entry.id, declaration.span.start.line, declaration.span.start.column
                        ),
                        "candidate struct",
                        entry.id,
                        key,
                        None,
                    ));
                }
            }
            for &id in &group.entries {
                let entry = &report.entries[id as usize];
                rows.push(shape_row(
                    format!("shape-source-{id}"),
                    Some(group_id.clone()),
                    1,
                    name_label(&entry.name),
                    format!("{context} · Entry {id} · {}", content_label(entry)),
                    "source",
                    id,
                    key,
                    self.selected_entry,
                ));
            }
        }
        let total = rows.len();
        page(rows, total, total, &self.shape_window)
    }
    pub(super) fn shape_details(&self, shape: Option<&crate::shape::SourceShape>) -> Vec<Property> {
        let (Some(shape), Some(entry)) = (shape, self.selected_entry) else {
            return vec![];
        };
        let Some(group) = shape
            .entry_groups
            .get(entry as usize)
            .and_then(|&index| shape.groups.get(index))
        else {
            return vec![];
        };
        let c = &group.counts;
        let count = |wanted| {
            group
                .impls
                .iter()
                .filter(|item| {
                    matches!(
                        (&item.disposition, wanted),
                        (crate::shape::ImplDisposition::GenericOrComplex, 0)
                            | (crate::shape::ImplDisposition::QualifiedPath, 1)
                            | (crate::shape::ImplDisposition::Unresolved, 2)
                            | (
                                crate::shape::ImplDisposition::LocalHeaderCandidate { .. },
                                3
                            )
                    )
                })
                .count()
                .to_string()
        };
        vec![
            prop(
                "Selected source group",
                if group.manifest.is_some() {
                    format!(
                        "Cargo.toml directory · entry {} (unverified)",
                        group.directory
                    )
                } else {
                    "Unassigned sources".into()
                },
            ),
            prop("Observed Rust files", c.rust_files.to_string()),
            prop("Traits", c.traits.to_string()),
            prop("Structs", c.structs.to_string()),
            prop("Enums", c.enums.to_string()),
            prop("Free functions", c.free_functions.to_string()),
            prop("Methods", c.methods.to_string()),
            prop("Trait impl blocks", c.trait_impls.to_string()),
            prop("Inherent impl blocks", c.inherent_impls.to_string()),
            prop("Negative impl blocks", c.negative_impls.to_string()),
            prop(
                "Tentative candidate structs",
                c.candidate_structs.to_string(),
            ),
            prop("Tentative local header impl blocks", count(3)),
            prop("Generic or complex impl headers", count(0)),
            prop(
                "Qualified-path impl headers (local/external unknown)",
                count(1),
            ),
            prop("Unresolved impl headers", count(2)),
            prop(
                "Rust files with unavailable analysis",
                group.unavailable_rust.to_string(),
            ),
            prop("Opaque entries", group.opaque_entries.to_string()),
        ]
    }
}
