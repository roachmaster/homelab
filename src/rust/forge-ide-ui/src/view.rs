//! Portal IDE presentation bindings and action payloads.
//! Generic binding primitives live in [`forge_ui::view`] and are re-exported
//! or specialized here so all existing `forge_ide_ui::view::*` paths stay stable.

use crate::protocol::{
    ChatRole, RequestToken, WorkCicdStageView, WorkPlanDecision, WorkReviewDecision,
};
use serde::Serialize;

pub use forge_ui::view::{
    BadgeBinding, BadgeTone, BadgeView, FlowBranch, FlowBranchKind, FlowStageState, FlowTraceHop,
    MarkdownPreview, MetricProperty, MetricView, OptionView, Property, QuotaView, RowIcon,
    RowSummary, SelectBinding, TableBinding, TextBinding, TimeView, Tone, TranscriptRole,
    ViewModelBindings, VisibilityBinding,
};

pub type ViewModel =
    forge_ui::view::ViewModel<RowAction, FilterAction, SelectionContext, ChatRole>;
pub type FlowDiagramBinding = forge_ui::view::FlowDiagramBinding<RowAction>;
pub type FlowStageNode = forge_ui::view::FlowStageNode<RowAction>;
pub type TimelineBinding = forge_ui::view::TimelineBinding<RowAction>;
pub type TimelineRow = forge_ui::view::TimelineRow<RowAction>;
pub type TranscriptBinding = forge_ui::view::TranscriptBinding<ChatRole>;
pub type TranscriptMessage = forge_ui::view::TranscriptMessage<ChatRole>;
pub type SourceBinding = forge_ui::view::SourceBinding<SelectionContext>;
pub type PaneBinding = forge_ui::view::PaneBinding<SelectionContext>;
pub type ButtonBinding = forge_ui::view::ButtonBinding<RowAction>;
pub type InputBinding = forge_ui::view::InputBinding<FilterAction>;
pub type CheckboxBinding = forge_ui::view::CheckboxBinding<FilterAction>;
pub type ListBinding = forge_ui::view::ListBinding<RowAction>;
pub type RowView = forge_ui::view::RowView<RowAction>;
pub type MetricCardsBinding = forge_ui::view::MetricCardsBinding<RowAction>;
pub type MetricCard = forge_ui::view::MetricCard<RowAction>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SelectionContext {
    pub report: Option<RequestToken>,
    pub entry: Option<u32>,
    pub declaration: Option<u32>,
}

pub const AGENT_FINDING_CHECKBOX_IDS: [&str; 32] = [
    "agent-finding-0",
    "agent-finding-1",
    "agent-finding-2",
    "agent-finding-3",
    "agent-finding-4",
    "agent-finding-5",
    "agent-finding-6",
    "agent-finding-7",
    "agent-finding-8",
    "agent-finding-9",
    "agent-finding-10",
    "agent-finding-11",
    "agent-finding-12",
    "agent-finding-13",
    "agent-finding-14",
    "agent-finding-15",
    "agent-finding-16",
    "agent-finding-17",
    "agent-finding-18",
    "agent-finding-19",
    "agent-finding-20",
    "agent-finding-21",
    "agent-finding-22",
    "agent-finding-23",
    "agent-finding-24",
    "agent-finding-25",
    "agent-finding-26",
    "agent-finding-27",
    "agent-finding-28",
    "agent-finding-29",
    "agent-finding-30",
    "agent-finding-31",
];

/// The generic input primitive attaches the entered `value`; context is supplied
/// by the accepted model view, not inferred from a mutable DOM selection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FilterAction {
    SetExplorerQuery {
        report: RequestToken,
        entry_names: bool,
    },
    SetDocument {
        editor_id: String,
    },
    SetAgentPrompt {},
    SetAgentCriteria {},
    SetAgentReviewNote {},
    SetAgentAutoRepair {
        task_id: Option<String>,
        expected_revision: Option<u64>,
    },
    SetAgentFindingVerified {
        task_id: String,
        expected_revision: u64,
        review_id: String,
        candidate_commit: String,
        finding_id: String,
    },
    SetFileFilter {
        report: RequestToken,
    },
    SetProjectQuery {
        report: RequestToken,
    },
    SetSymbolFilter {
        report: RequestToken,
        entry: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RowAction {
    SelectAgentTaskKind {
        value: String,
    },
    SelectAgentTaskScope {
        value: String,
    },
    AgentHistoryFirst {
        task_id: String,
        correlation_id: String,
        after_sequence: u64,
    },
    AgentHistoryPrevious {
        task_id: String,
        correlation_id: String,
        after_sequence: u64,
    },
    AgentHistoryNext {
        task_id: String,
        correlation_id: String,
        after_sequence: u64,
    },
    DecideAgentReview {
        task_id: String,
        expected_revision: u64,
        review_id: String,
        candidate_commit: Option<String>,
        decision: WorkReviewDecision,
    },
    RepairAgentTask {
        task_id: String,
        expected_revision: u64,
        candidate_commit: String,
    },
    RetryAgentPublication {
        task_id: String,
        expected_revision: u64,
        publication_id: String,
        candidate_commit: String,
    },
    DecideAgentPlan {
        task_id: String,
        expected_revision: u64,
        plan_attempt_id: String,
        plan_sha256: String,
        decision: WorkPlanDecision,
    },
    RefreshAgentProfile {
        agent_profile: String,
        project_alias: String,
    },
    OpenAgentTask {
        task_id: String,
    },
    SelectAgentUsage {
        agent_profile: String,
    },
    SelectCicdRun {
        task_id: String,
        correlation_id: String,
        run_id: String,
    },
    SelectCicdStage {
        task_id: String,
        correlation_id: String,
        run_id: String,
        stage_id: String,
    },
    SelectCicdStageView {
        task_id: String,
        correlation_id: String,
        run_id: String,
        stage_id: String,
        view: WorkCicdStageView,
    },
    CicdStageLogPage {
        task_id: String,
        correlation_id: String,
        run_id: String,
        stage_id: String,
        view: WorkCicdStageView,
        cursor: Option<String>,
    },
    ToggleExplorerFilter {
        report: RequestToken,
    },
    OpenDocument {
        report: RequestToken,
        entry: u32,
    },
    SaveDocument {
        editor_id: String,
    },
    CloseDocument {
        editor_id: String,
    },
    UndoEdit {
        applied_operation: String,
    },
    SelectSearchResult {
        report: RequestToken,
        entry: u32,
        declaration: Option<u32>,
    },
    MoreSearch {
        report: RequestToken,
    },
    PreviousSearch {
        report: RequestToken,
    },
    MoreSource {
        report: RequestToken,
        entry: u32,
    },
    PreviousSource {
        report: RequestToken,
        entry: u32,
    },
    SelectEntry {
        report: RequestToken,
        value: u32,
    },
    ToggleEntry {
        report: RequestToken,
        value: u32,
    },
    SelectDeclaration {
        report: RequestToken,
        entry: u32,
        value: u32,
    },
    SelectProblem {
        report: RequestToken,
        entry: u32,
        value: u16,
    },
    MoreTree {
        report: RequestToken,
    },
    MoreOutline {
        report: RequestToken,
        entry: u32,
    },
    MoreShape {
        report: RequestToken,
    },
    PreviousShape {
        report: RequestToken,
    },
    MoreProblems {
        report: RequestToken,
    },
    PreviousTree {
        report: RequestToken,
    },
    PreviousOutline {
        report: RequestToken,
        entry: u32,
    },
    PreviousProblems {
        report: RequestToken,
    },
}
