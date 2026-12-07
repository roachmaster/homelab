//! Core Agents pane state and view-binding helpers.

use super::{cicd, history, stage_diagram};
use crate::{
    protocol::{
        ProviderUsage, UsageRequest, WorkCatalog, WorkListScope, WorkLogEvent, WorkMode,
        WorkRequest, WorkScopeCounts, WorkTaskDetail, WorkTaskKind, WorkTaskSummary,
    },
    view::{TextBinding, Tone, VisibilityBinding},
};
use std::collections::BTreeSet;

pub(in crate::model) const USAGE_PAGE: usize = 6;

pub(in crate::model) fn visible(id: &'static str, visible: bool) -> VisibilityBinding {
    VisibilityBinding { id, visible }
}
pub(in crate::model) fn text(id: &'static str, text: impl Into<String>) -> TextBinding {
    TextBinding {
        id,
        text: text.into(),
        tone: Tone::Neutral,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::model) enum Pane {
    #[default]
    List,
    Compose,
    Reader,
}
#[derive(Clone, Copy, Debug, Default)]
pub(in crate::model) enum Direction {
    #[default]
    Current,
    Next,
    Previous,
}

#[derive(Debug, Default)]
pub(in crate::model) struct Agents {
    pub active: bool,
    pub(super) usage_enabled: bool,
    pub(super) pane: Pane,
    pub(super) catalog: Option<WorkCatalog>,
    pub(super) project: String,
    pub(super) profile: String,
    pub(super) mode: Option<WorkMode>,
    pub(super) prompt: String,
    pub(super) criteria: String,
    pub(super) review_note: String,
    pub(super) auto_repair: bool,
    pub(super) verified_finding_ids: BTreeSet<String>,
    pub(super) tasks: Vec<WorkTaskSummary>,
    pub(super) list_loaded: bool,
    pub(super) list_selected: Option<String>,
    pub(super) task_scope: WorkListScope,
    pub(super) task_kind_filter: Option<WorkTaskKind>,
    pub(super) scope_counts: Option<WorkScopeCounts>,
    pub(super) list_cursor: Option<String>,
    pub(super) list_history: Vec<Option<String>>,
    pub(super) list_next: Option<String>,
    pub(super) direction: Direction,
    pub(super) selected: Option<String>,
    pub(super) task: Option<WorkTaskDetail>,
    pub(super) event_sequence: u64,
    pub(super) events_loaded: bool,
    pub(super) events_more: bool,
    pub(super) progress: Vec<WorkLogEvent>,
    pub(super) history: Vec<WorkLogEvent>,
    pub(super) history_task: Option<String>,
    pub(super) history_correlation: Option<String>,
    pub(super) history_cursor: u64,
    pub(super) history_bookmarks: Vec<u64>,
    pub(super) history_next: Option<u64>,
    pub(super) history_loaded: bool,
    pub(super) history_request: Option<history::HistoryRequest>,
    pub(super) stage_trace: stage_diagram::StageTrace,
    pub(super) cicd: cicd::CicdState,
    pub(super) result: String,
    pub(super) result_digest: Option<String>,
    pub(super) result_attempt: Option<String>,
    pub(super) result_cursor: Option<String>,
    pub(super) result_history: Vec<Option<String>>,
    pub(super) result_next: Option<String>,
    pub(super) result_offset: u64,
    pub(super) result_total: u64,
    pub(super) result_complete: bool,
    pub(super) pending: Option<WorkRequest>,
    pub(super) retry: Option<WorkRequest>,
    pub(super) pending_usage: Option<UsageRequest>,
    pub(super) providers: Vec<ProviderUsage>,
    pub(super) selected_usage: Option<String>,
    pub(super) usage_waiting: bool,
    pub(super) usage_page: usize,
    pub(super) clock_watch: Option<String>,
    pub(super) presence_refresh_id: Option<String>,
    pub(super) presence_refresh_ms: u64,
    pub(in crate::model) now_ms: u64,
    pub(super) watch: Option<String>,
    pub(super) status: String,
    pub(super) usage_status: String,
    pub(super) warning: bool,
}
