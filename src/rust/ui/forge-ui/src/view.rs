//! Typed, IDE-agnostic presentation bindings for generated reusable DOM primitives.

use serde::{Deserialize, Serialize};

fn is_false(value: &bool) -> bool {
    !*value
}

/// One-based line and column coordinate within a text source view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Position {
    pub line: u32,
    pub column: u32,
}

/// Inclusive line/column span highlighted inside a [`SourceBinding`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceSpan {
    pub start: Position,
    pub end: Position,
}

/// Default speaker role for generic [`TranscriptMessage`] items.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptRole {
    User,
    Assistant,
}

/// Generic presentation bindings projected from a Rust model to generated DOM
/// primitives. Action (`A`), input/filter (`F`), pane/source context (`C`), and
/// transcript role (`R`) types are supplied by the consuming application.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ViewModel<A = (), F = (), C = (), R = TranscriptRole> {
    pub document_dirty: bool,
    pub texts: Vec<TextBinding>,
    pub choices: Vec<SelectBinding>,
    pub buttons: Vec<ButtonBinding<A>>,
    pub inputs: Vec<InputBinding<F>>,
    pub checks: Vec<CheckboxBinding<F>>,
    pub lists: Vec<ListBinding<A>>,
    pub tables: Vec<TableBinding>,
    pub visibility: Vec<VisibilityBinding>,
    pub panes: Vec<PaneBinding<C>>,
    pub sources: Vec<SourceBinding<C>>,
    pub transcripts: Vec<TranscriptBinding<R>>,
    pub badges: Vec<BadgeBinding>,
    pub metric_cards: Vec<MetricCardsBinding<A>>,
    pub timelines: Vec<TimelineBinding<A>>,
    pub flow_diagrams: Vec<FlowDiagramBinding<A>>,
}

impl<A, F, C, R> Default for ViewModel<A, F, C, R> {
    fn default() -> Self {
        Self {
            document_dirty: false,
            texts: Vec::new(),
            choices: Vec::new(),
            buttons: Vec::new(),
            inputs: Vec::new(),
            checks: Vec::new(),
            lists: Vec::new(),
            tables: Vec::new(),
            visibility: Vec::new(),
            panes: Vec::new(),
            sources: Vec::new(),
            transcripts: Vec::new(),
            badges: Vec::new(),
            metric_cards: Vec::new(),
            timelines: Vec::new(),
            flow_diagrams: Vec::new(),
        }
    }
}

impl<A, F, C, R> ViewModel<A, F, C, R> {
    /// Updates an existing text binding by `id` or appends a new one.
    pub fn set_text(&mut self, id: &'static str, text: impl Into<String>, tone: Tone) {
        let text = text.into();
        if let Some(binding) = self.texts.iter_mut().find(|item| item.id == id) {
            binding.text = text;
            binding.tone = tone;
        } else {
            self.texts.push(TextBinding { id, text, tone });
        }
    }

    /// Updates an existing visibility binding by `id` or appends a new one.
    pub fn set_visible(&mut self, id: &'static str, visible: bool) {
        if let Some(binding) = self.visibility.iter_mut().find(|item| item.id == id) {
            binding.visible = visible;
        } else {
            self.visibility.push(VisibilityBinding { id, visible });
        }
    }
}

/// Common read/write access to the IDE-agnostic binding collections shared by
/// every [`ViewModel`] projection regardless of its action/context parameters.
pub trait ViewModelBindings {
    fn texts(&self) -> &[TextBinding];
    fn texts_mut(&mut self) -> &mut Vec<TextBinding>;
    fn visibility(&self) -> &[VisibilityBinding];
    fn visibility_mut(&mut self) -> &mut Vec<VisibilityBinding>;
    fn choices(&self) -> &[SelectBinding];
    fn choices_mut(&mut self) -> &mut Vec<SelectBinding>;
    fn tables(&self) -> &[TableBinding];
    fn tables_mut(&mut self) -> &mut Vec<TableBinding>;
    fn badges(&self) -> &[BadgeBinding];
    fn badges_mut(&mut self) -> &mut Vec<BadgeBinding>;
}

impl<A, F, C, R> ViewModelBindings for ViewModel<A, F, C, R> {
    fn texts(&self) -> &[TextBinding] {
        &self.texts
    }

    fn texts_mut(&mut self) -> &mut Vec<TextBinding> {
        &mut self.texts
    }

    fn visibility(&self) -> &[VisibilityBinding] {
        &self.visibility
    }

    fn visibility_mut(&mut self) -> &mut Vec<VisibilityBinding> {
        &mut self.visibility
    }

    fn choices(&self) -> &[SelectBinding] {
        &self.choices
    }

    fn choices_mut(&mut self) -> &mut Vec<SelectBinding> {
        &mut self.choices
    }

    fn tables(&self) -> &[TableBinding] {
        &self.tables
    }

    fn tables_mut(&mut self) -> &mut Vec<TableBinding> {
        &mut self.tables
    }

    fn badges(&self) -> &[BadgeBinding] {
        &self.badges
    }

    fn badges_mut(&mut self) -> &mut Vec<BadgeBinding> {
        &mut self.badges
    }
}

/// Bounded, presentation-only flow diagram. Rust owns all stage mapping,
/// provenance filtering, and timestamp formatting.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FlowDiagramBinding<A = ()> {
    pub id: &'static str,
    pub track_label: String,
    pub current_badge: BadgeView,
    pub summary: String,
    pub nodes: Vec<FlowStageNode<A>>,
    pub branches: Vec<FlowBranch>,
    pub trace_label: String,
    pub trace_hops: Vec<FlowTraceHop>,
    pub empty_message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FlowStageState {
    Completed,
    Current,
    Upcoming,
    Skipped,
    Warning,
    Error,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FlowStageNode<A = ()> {
    pub id: String,
    pub label: String,
    pub state: FlowStageState,
    pub current: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub selected: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<A>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metrics_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count_label: Option<String>,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time: Option<TimeView>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FlowBranchKind {
    Loop,
    Exception,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FlowBranch {
    pub id: String,
    pub kind: FlowBranchKind,
    pub from_stage_label: String,
    pub label: String,
    pub state: FlowStageState,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time: Option<TimeView>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FlowTraceHop {
    pub id: String,
    pub sequence_label: String,
    pub badge: BadgeView,
    pub time: TimeView,
    pub detail: String,
}

/// Keyed, presentation-only event rows. Rust owns identity, state, and paging.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TimelineBinding<A = ()> {
    pub id: &'static str,
    pub rows: Vec<TimelineRow<A>>,
    pub empty_message: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TimelineRow<A = ()> {
    pub event_id: String,
    pub badge: BadgeView,
    pub time: TimeView,
    pub summary: String,
    pub details: Vec<Property>,
    pub related_action: Option<A>,
    pub related_disabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TranscriptBinding<R = TranscriptRole> {
    pub id: &'static str,
    pub conversation: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assistant_label: Option<&'static str>,
    pub messages: Vec<TranscriptMessage<R>>,
}

/// Plain transcript content with an optional sanitized assistant presentation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TranscriptMessage<R = TranscriptRole> {
    pub role: R,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rendered_html: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
}

/// Exact, bounded UTF-8 window of an accepted read-only source document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SourceBinding<C = ()> {
    pub id: &'static str,
    pub context: C,
    pub text: String,
    pub first_line: u32,
    /// Zero-based Unicode character column when a very long line continues.
    pub first_column: u32,
    pub total_lines: u32,
    pub target_span: Option<SourceSpan>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub markdown: Option<MarkdownPreview>,
}

/// Sanitized HTML from a verified document. `None` means Raw remains available
/// while the Markdown rendering exceeds its limits.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MarkdownPreview {
    pub rendered_html: Option<String>,
}

/// Opaque, model-owned presentation identity. The renderer compares it but does
/// not infer selection semantics from rows or retain it as domain state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PaneBinding<C = ()> {
    pub id: &'static str,
    pub context: C,
    /// A model-issued navigation revision; comparing it is presentation only.
    pub reveal: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TextBinding {
    pub id: &'static str,
    pub text: String,
    /// Additive ABI 2 presentation metadata. Older renderers ignore this field.
    pub tone: Tone,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    #[default]
    Neutral,
    Accent,
    Warning,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct OptionView {
    pub value: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SelectBinding {
    pub id: &'static str,
    pub value: String,
    pub disabled: bool,
    pub options: Vec<OptionView>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ButtonBinding<A = ()> {
    pub action: Option<A>,
    pub id: &'static str,
    pub disabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pressed: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct InputBinding<F = ()> {
    pub id: &'static str,
    pub value: String,
    pub disabled: bool,
    pub max_bytes: usize,
    pub action: Option<F>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CheckboxBinding<F = ()> {
    pub visible: bool,
    pub id: &'static str,
    pub checked: bool,
    pub disabled: bool,
    pub action: Option<F>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct VisibilityBinding {
    pub id: &'static str,
    pub visible: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ListBinding<A = ()> {
    pub id: &'static str,
    /// Opaque accepted list context for presentation-only focus/scroll retention.
    /// Renderers compare it for equality; they do not interpret or persist it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    pub rows: Vec<RowView<A>>,
    pub empty_message: String,
}

/// Reusable presentation icon, independent of application domain kind labels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RowIcon {
    #[default]
    Symbol,
    Document,
    Folder,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RowView<A = ()> {
    pub id: String,
    pub label: String,
    pub glyph: String,
    /// Additive ABI 2 presentation metadata; older renderers ignore it.
    pub icon: RowIcon,
    pub kind_label: &'static str,
    pub parent: Option<String>,
    pub secondary: String,
    pub depth: u16,
    pub selected: bool,
    pub expanded: Option<bool>,
    pub action: A,
    pub toggle: Option<A>,
    /// Model-formatted summary; the host performs no date or state inference.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<RowSummary>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BadgeTone {
    Neutral,
    Success,
    Accent,
    Warning,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BadgeView {
    pub label: String,
    pub tone: BadgeTone,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BadgeBinding {
    pub id: &'static str,
    pub badge: BadgeView,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TimeView {
    pub label: String,
    pub exact: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RowSummary {
    pub badge: BadgeView,
    pub tag: String,
    pub time: TimeView,
}

/// Reusable presentation-only metric cards. Rust owns all formatting, scopes,
/// selected identity, and admitted actions; the renderer retains native focus
/// and disclosure state in keyed DOM nodes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MetricCardsBinding<A = ()> {
    pub id: &'static str,
    pub cards: Vec<MetricCard<A>>,
    pub empty_message: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MetricCard<A = ()> {
    pub id: String,
    pub title: String,
    pub slug: String,
    pub selected: bool,
    pub state: BadgeView,
    pub observation: BadgeView,
    pub observed: TimeView,
    pub quota_state: Option<BadgeView>,
    pub quota_message: String,
    pub quotas: Vec<QuotaView>,
    pub select_label: String,
    pub refresh_label: String,
    pub details_label: String,
    pub scope_label: String,
    pub metrics: Vec<MetricView>,
    pub details: Vec<MetricProperty>,
    pub select: A,
    pub refresh: A,
    pub refresh_disabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MetricView {
    pub label: String,
    pub value: String,
    pub exact: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct QuotaView {
    pub label: String,
    pub accessible_label: String,
    /// Validated finite percentage formatted in Rust, never a JS token count.
    pub percent: Option<String>,
    pub used_label: String,
    pub reset: TimeView,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MetricProperty {
    pub label: String,
    pub value: String,
    pub code: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TableBinding {
    pub id: &'static str,
    pub rows: Vec<Property>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Property {
    pub label: String,
    pub value: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    enum CustomAction {
        Refresh {},
    }

    #[test]
    fn generic_view_model_defaults_without_requiring_default_on_parameters() {
        let mut view: ViewModel<CustomAction, CustomAction, u64> = ViewModel::default();
        view.set_text("status", "Ready", Tone::Accent);
        view.set_text("status", "Updated", Tone::Neutral);
        view.set_visible("panel", true);
        view.buttons.push(ButtonBinding {
            id: "refresh",
            disabled: false,
            pressed: None,
            action: Some(CustomAction::Refresh {}),
        });

        assert_eq!(view.texts().len(), 1);
        assert_eq!(view.texts()[0].text, "Updated");
        assert_eq!(view.visibility().len(), 1);
        assert!(view.visibility()[0].visible);
        let json = serde_json::to_string(&view).unwrap();
        assert!(json.contains(r#""kind":"refresh""#));
    }
}
