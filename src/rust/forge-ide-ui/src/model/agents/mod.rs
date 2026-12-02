//! Owned coding-task and usage UI state. Network/DOM work stays at typed ports.
use super::*;
use crate::markdown::render_markdown;
mod capabilities;
mod cards;
mod cicd;
mod delivery;
mod dispatch;
mod history;
mod lifecycle;
mod pipeline_diagram;
mod presentation;
mod project_detail;
mod project_header;
mod reducers;
mod stage_diagram;
mod triage;
mod workflow;
use cards::*;
use pipeline_diagram::project_pipeline_diagram;
use presentation::{compact_counter, group_counter, model_title, relative_time, short_time};
pub(super) const USAGE_PAGE: usize = 6;
use std::collections::BTreeSet;

pub(super) fn visible(id: &'static str, visible: bool) -> VisibilityBinding {
    VisibilityBinding { id, visible }
}
pub(super) fn text(id: &'static str, text: impl Into<String>) -> TextBinding {
    TextBinding {
        id,
        text: text.into(),
        tone: Tone::Neutral,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Pane {
    #[default]
    List,
    Compose,
    Reader,
}
#[derive(Clone, Copy, Debug, Default)]
pub(super) enum Direction {
    #[default]
    Current,
    Next,
    Previous,
}

#[derive(Debug, Default)]
pub(super) struct Agents {
    pub active: bool,
    usage_enabled: bool,
    pane: Pane,
    catalog: Option<WorkCatalog>,
    project: String,
    profile: String,
    mode: Option<WorkMode>,
    prompt: String,
    criteria: String,
    review_note: String,
    auto_repair: bool,
    verified_finding_ids: BTreeSet<String>,
    tasks: Vec<WorkTaskSummary>,
    list_loaded: bool,
    list_selected: Option<String>,
    task_scope: WorkListScope,
    task_kind_filter: Option<WorkTaskKind>,
    scope_counts: Option<WorkScopeCounts>,
    list_cursor: Option<String>,
    list_history: Vec<Option<String>>,
    list_next: Option<String>,
    direction: Direction,
    selected: Option<String>,
    task: Option<WorkTaskDetail>,
    event_sequence: u64,
    events_loaded: bool,
    events_more: bool,
    progress: Vec<WorkLogEvent>,
    history: Vec<WorkLogEvent>,
    history_task: Option<String>,
    history_correlation: Option<String>,
    history_cursor: u64,
    history_bookmarks: Vec<u64>,
    history_next: Option<u64>,
    history_loaded: bool,
    history_request: Option<history::HistoryRequest>,
    stage_trace: stage_diagram::StageTrace,
    cicd: cicd::CicdState,
    result: String,
    result_digest: Option<String>,
    result_attempt: Option<String>,
    result_cursor: Option<String>,
    result_history: Vec<Option<String>>,
    result_next: Option<String>,
    result_offset: u64,
    result_total: u64,
    result_complete: bool,
    pending: Option<WorkRequest>,
    retry: Option<WorkRequest>,
    pending_usage: Option<UsageRequest>,
    providers: Vec<ProviderUsage>,
    selected_usage: Option<String>,
    usage_waiting: bool,
    usage_page: usize,
    clock_watch: Option<String>,
    presence_refresh_id: Option<String>,
    presence_refresh_ms: u64,
    pub(super) now_ms: u64,
    watch: Option<String>,
    status: String,
    usage_status: String,
    warning: bool,
}

#[cfg(test)]
mod tests;
