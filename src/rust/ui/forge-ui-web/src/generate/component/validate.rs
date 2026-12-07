//! Validation for declarative [`Document`] trees, IDs, routes, and pane geometry.

use super::{Component, Document, ListDetailNavigation, PanePosition, TextStyle};
use std::collections::BTreeSet;

pub(crate) fn key(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub(crate) fn is_valid_route(s: &str) -> bool {
    s.starts_with('/')
        && !s.starts_with("//")
        && s.len() <= 256
        && !s.contains("..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.'))
}

fn text(s: &str) -> bool {
    s.len() <= 512 && !s.contains('\0')
}

fn insert(ids: &mut BTreeSet<String>, id: &str) -> Result<(), &'static str> {
    if !key(id) || !ids.insert(id.into()) {
        Err("invalid or duplicate component id")
    } else {
        Ok(())
    }
}

#[derive(Default)]
struct NavigationReferences {
    trees: Vec<(String, ListDetailNavigation)>,
    containers: BTreeSet<String>,
    headings: BTreeSet<String>,
    has_active_editor: bool,
}

fn visit(
    c: &Component,
    depth: usize,
    count: &mut usize,
    ids: &mut BTreeSet<String>,
    parent: Option<&Component>,
    navigation: &mut NavigationReferences,
) -> Result<(), &'static str> {
    let in_layout = matches!(parent, Some(Component::PaneLayout { .. }));
    *count += 1;
    // Retain a fixed document budget and depth bound.
    if depth > 12 || *count > 512 {
        return Err("component declaration limit");
    }
    let (id, label, action) = match c {
        Component::Screen { id, title, .. }
        | Component::Navigation { id, title, .. }
        | Component::Panel { id, title, .. }
        | Component::Dialog { id, title, .. }
        | Component::Sheet { id, title, .. }
        | Component::Disclosure { id, title, .. }
        | Component::LeaveDialog { id, title, .. }
        | Component::Pane { id, title, .. } => (Some(id), Some(title), None),
        Component::Row(_)
        | Component::Toolbar(_)
        | Component::ReadingColumn(_)
        | Component::ReaderLayout(_)
        | Component::LayoutControls(_)
        | Component::PaneAction(_)
        | Component::SourceFormats { .. }
        | Component::Workspace(_) => (None, None, None),
        Component::HeaderActions { id, .. }
        | Component::PaneLayout { id, .. }
        | Component::Region { id, .. }
        | Component::PaneFooter { id, .. } => (Some(id), None, None),
        Component::Text { id, text, .. } => (Some(id), Some(text), None),
        Component::Select { id, label, action }
        | Component::Button {
            id, label, action, ..
        }
        | Component::IconButton {
            id, label, action, ..
        }
        | Component::TextField { id, label, action }
        | Component::Checkbox { id, label, action }
        | Component::TextArea {
            id, label, action, ..
        }
        | Component::DateInput { id, label, action }
        | Component::Filter {
            id, label, action, ..
        }
        | Component::PairForm { id, label, action } => (Some(id), Some(label), Some(action)),
        Component::Badge { id, label }
        | Component::MetricCards { id, label }
        | Component::Timeline { id, label }
        | Component::FlowDiagram { id, label }
        | Component::Transcript { id, label, .. }
        | Component::Tree { id, label, .. }
        | Component::Reload { id, label }
        | Component::CompactToolbar { id, label, .. }
        | Component::Diff { id, label }
        | Component::BrandLink { id, label, .. }
        | Component::NavigationLink { id, label, .. }
        | Component::DocumentLink { id, label, .. }
        | Component::Source { id, label } => (Some(id), Some(label), None),
        Component::SheetTrigger {
            id, label, target, ..
        }
        | Component::PaneLink { id, label, target }
        | Component::SourceWrap { id, label, target }
        | Component::PaneHeaderLink {
            id, label, target, ..
        } => (Some(id), Some(label), Some(target)),
        Component::Details { id } | Component::Facts { id } | Component::BrandContext { id } => {
            (Some(id), None, None)
        }
    };
    if let Some(id) = id {
        insert(ids, id)?;
        if matches!(
            c,
            Component::Screen { .. }
                | Component::Region { .. }
                | Component::Panel { .. }
                | Component::Pane { .. }
        ) {
            navigation.containers.insert(id.clone());
        }
        if matches!(
            c,
            Component::Text {
                style: TextStyle::Heading,
                ..
            }
        ) {
            navigation.headings.insert(id.clone());
        }
    }
    if label.is_some_and(|s| !text(s)) || action.is_some_and(|s| !key(s)) {
        return Err("invalid component label/action");
    }
    if let Component::BrandLink { document, .. }
    | Component::DocumentLink { document, .. }
    | Component::NavigationLink { document, .. } = c
    {
        if !is_valid_route(document.href()) {
            return Err("invalid site route");
        }
    }
    match c {
        Component::FlowDiagram { label, .. } if label.trim().is_empty() => {
            return Err("flow diagram requires a nonempty label");
        }
        Component::ReaderLayout(children)
            if children.len() != 2
                || children
                    .iter()
                    .any(|child| !matches!(child, Component::Region { .. })) =>
        {
            return Err("reader layout requires two regions");
        }
        Component::NavigationLink { label, .. }
            if !matches!(parent, Some(Component::Navigation { .. })) || label.trim().is_empty() =>
        {
            return Err("navigation link requires a navigation parent and nonempty label");
        }
        Component::Transcript {
            user_label,
            assistant_label,
            empty_message,
            ..
        } if ![user_label, assistant_label, empty_message]
            .into_iter()
            .all(|label| text(label)) =>
        {
            return Err("invalid transcript copy");
        }
        Component::TextArea {
            placeholder,
            active_editor,
            ..
        } => {
            if let Some(placeholder) = placeholder {
                if !text(placeholder) {
                    return Err("invalid input placeholder");
                }
            }
            if *active_editor {
                if navigation.has_active_editor {
                    return Err("document allows one active editor");
                }
                navigation.has_active_editor = true;
            }
        }
        Component::Filter {
            placeholder: Some(placeholder),
            ..
        } if !text(placeholder) => {
            return Err("invalid input placeholder");
        }
        Component::CompactToolbar { id, .. } => insert(ids, &format!("{id}-toggle"))?,
        Component::Button {
            check_input,
            controls,
            uuid_field,
            ..
        } if [check_input, controls, uuid_field]
            .into_iter()
            .flatten()
            .any(|id| !key(id)) =>
        {
            return Err("invalid button reference or UUID field");
        }
        Component::IconButton {
            check_input,
            uuid_field,
            ..
        } if [check_input, uuid_field]
            .into_iter()
            .flatten()
            .any(|id| !key(id)) =>
        {
            return Err("invalid button reference or UUID field");
        }
        Component::Dialog {
            id,
            close_action,
            initial_focus,
            ..
        } => {
            if !key(close_action) || !key(initial_focus) {
                return Err("invalid dialog action or focus reference");
            }
            insert(ids, &format!("{id}-title"))?;
        }
        Component::Sheet {
            id, initial_focus, ..
        } => {
            if !key(initial_focus) {
                return Err("invalid sheet focus reference");
            }
            for suffix in ["title", "close"] {
                insert(ids, &format!("{id}-{suffix}"))?;
            }
        }
        Component::LeaveDialog {
            id,
            title,
            description,
            stay_label,
            confirm_label,
        } => {
            if depth != 0 {
                return Err("leave dialog must be a document child");
            }
            if [title, description, stay_label, confirm_label]
                .into_iter()
                .any(|s| s.trim().is_empty() || !text(s))
            {
                return Err("invalid leave dialog copy");
            }
            for suffix in ["heading", "description", "stay", "confirm"] {
                insert(ids, &format!("{id}-{suffix}"))?;
            }
        }
        Component::SheetTrigger {
            glyph: Some(glyph),
            label,
            ..
        }
        | Component::IconButton { label, glyph, .. }
        | Component::PaneHeaderLink { label, glyph, .. }
            if label.trim().is_empty() || glyph.is_control() || glyph.is_whitespace() =>
        {
            return Err("icon button needs a nonempty label and visible glyph");
        }
        Component::HeaderActions { .. } if depth != 0 => {
            return Err("header actions must be a document child");
        }
        Component::BrandContext { .. } if depth != 0 => {
            return Err("brand context must be a document child");
        }
        Component::BrandLink { .. } if depth != 0 => {
            return Err("brand link must be a document child");
        }
        Component::PaneHeaderLink { .. }
            if !matches!(
                parent,
                Some(Component::Pane { .. } | Component::Region { .. })
            ) =>
        {
            return Err("pane header link requires a pane or region parent");
        }
        Component::SourceFormats {
            prefix,
            empty_message,
            unavailable_message,
            children,
        } => {
            if !text(empty_message) || !text(unavailable_message) {
                return Err("invalid source preview copy");
            }
            if !key(prefix)
                || children
                    .iter()
                    .filter(|child| matches!(child, Component::Source { .. }))
                    .count()
                    != 1
            {
                return Err("source formats require one direct source view");
            }
            for suffix in [
                "formats",
                "format",
                "raw",
                "raw-pane",
                "display",
                "preview",
                "preview-unavailable",
            ] {
                insert(ids, &format!("{prefix}-{suffix}"))?;
            }
        }
        Component::LayoutControls(_) if !in_layout => {
            return Err("layout controls must be a direct child of a pane layout");
        }
        Component::PaneAction(button)
            if !in_layout
                || !matches!(
                    button.as_ref(),
                    Component::Button { .. } | Component::IconButton { .. }
                ) =>
        {
            return Err("pane action requires a button directly in a pane layout");
        }
        Component::PaneAction(button) => {
            visit(button, depth + 1, count, ids, Some(c), navigation)?
        }
        Component::Workspace(_) => insert(ids, "workspace")?,
        Component::PairForm { id, .. } => {
            for suffix in ["form", "code"] {
                insert(ids, &format!("{id}-{suffix}"))?;
            }
        }
        Component::Tree {
            id,
            navigation: refs,
            ..
        } => {
            insert(ids, &format!("{id}-full-name"))?;
            if let Some(refs) = refs {
                if [&refs.detail, &refs.detail_focus, &refs.scroll_owner]
                    .into_iter()
                    .any(|reference| !key(reference) || reference == id)
                    || refs.detail == refs.detail_focus
                    || refs.detail == refs.scroll_owner
                    || refs.detail_focus == refs.scroll_owner
                {
                    return Err("invalid list detail navigation references");
                }
                navigation.trees.push((id.clone(), refs.clone()));
            }
        }
        Component::Pane {
            id,
            position,
            min,
            initial,
            max,
            children,
            ..
        } => {
            if !in_layout
                || !(120..=600).contains(min)
                || min > initial
                || initial > max
                || *max > 960
            {
                return Err("invalid pane placement/geometry");
            }
            if children
                .iter()
                .filter(|child| matches!(child, Component::PaneHeaderLink { .. }))
                .count()
                > 1
            {
                return Err("pane allows one header link");
            }
            insert(ids, &format!("{id}-heading"))?;
            insert(ids, &format!("{id}-switch"))?;
            if *position != PanePosition::Main {
                for suffix in ["toggle", "close", "separator"] {
                    insert(ids, &format!("{id}-{suffix}"))?;
                }
            }
        }
        Component::PaneLayout {
            id,
            children,
            header_options,
            ..
        } => {
            for suffix in ["options", "reset"] {
                insert(ids, &format!("{id}-{suffix}"))?;
            }
            if *header_options {
                for suffix in ["options-title", "options-close"] {
                    insert(ids, &format!("{id}-{suffix}"))?;
                }
            }
            let mut positions = BTreeSet::new();
            let mut has_controls = false;
            let mut has_action = false;
            for child in children {
                match child {
                    Component::Pane { position, .. } => {
                        if !positions.insert(position.key()) {
                            return Err("duplicate pane position");
                        }
                    }
                    Component::LayoutControls(_) if !has_controls => has_controls = true,
                    Component::PaneAction(_) if !has_action => has_action = true,
                    _ => {
                        return Err(
                            "pane layout requires panes and at most one controls group and action",
                        )
                    }
                }
            }
            if !positions.contains("main") {
                return Err("pane layout requires one main pane");
            }
        }
        _ => {}
    }
    let children = match c {
        Component::HeaderActions { children, .. }
        | Component::Navigation { children, .. }
        | Component::CompactToolbar { children, .. }
        | Component::Screen { children, .. }
        | Component::Panel { children, .. }
        | Component::Dialog { children, .. }
        | Component::Sheet { children, .. }
        | Component::Disclosure { children, .. }
        | Component::PaneLayout { children, .. }
        | Component::Region { children, .. }
        | Component::Pane { children, .. }
        | Component::PaneFooter { children, .. }
        | Component::SourceFormats { children, .. }
        | Component::Row(children)
        | Component::LayoutControls(children)
        | Component::ReadingColumn(children)
        | Component::ReaderLayout(children)
        | Component::Toolbar(children)
        | Component::Workspace(children) => Some(children),
        _ => None,
    };
    if let Some(children) = children {
        for child in children {
            visit(child, depth + 1, count, ids, Some(c), navigation)?;
        }
    }
    Ok(())
}

impl Document {
    /// Bound declarations, generated IDs, pane geometry and action names before rendering.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.title.is_empty() || !text(&self.title) || !text(&self.subtitle) {
            return Err("invalid document label");
        }
        let mut ids = BTreeSet::from([
            "runtime-recovery".into(),
            "runtime-message".into(),
            "runtime-reload".into(),
        ]);
        let mut count = 0;
        let mut navigation = NavigationReferences::default();
        let mut has_brand_link = false;
        let mut has_brand_context = false;
        let mut has_header_actions = false;
        let mut has_leave_dialog = false;
        for c in &self.children {
            if matches!(c, Component::HeaderActions { .. }) {
                if has_header_actions {
                    return Err("document allows one header actions group");
                }
                has_header_actions = true;
            }
            if matches!(c, Component::BrandLink { .. }) {
                if has_brand_link {
                    return Err("document allows one brand link");
                }
                has_brand_link = true;
            }
            if matches!(c, Component::BrandContext { .. }) {
                if has_brand_context {
                    return Err("document allows one brand context");
                }
                has_brand_context = true;
            }
            if matches!(c, Component::LeaveDialog { .. }) {
                if has_leave_dialog {
                    return Err("document allows one leave dialog");
                }
                has_leave_dialog = true;
            }
            visit(c, 0, &mut count, &mut ids, None, &mut navigation)?;
        }
        for (_, refs) in navigation.trees {
            if !navigation.containers.contains(&refs.detail)
                || !navigation.containers.contains(&refs.scroll_owner)
                || !navigation.headings.contains(&refs.detail_focus)
            {
                return Err("list detail navigation requires declared containers and heading");
            }
        }
        Ok(())
    }
}
