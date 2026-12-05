use crate::{protocol::*, validate::*, view::*, UiError};
use serde::Serialize;
use std::collections::BTreeSet;

const PAGE_ROWS: usize = 256;
mod agents;
mod bookmark;
mod dispatch;
mod edit;
mod projection;
mod source;
pub use projection::name_label;
const MAX_JS_INTEGER: u64 = 9_007_199_254_740_991;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Unpaired,
    Pairing,
    Idle,
    Loading,
    Ready,
    Partial,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Output {
    pub protocol_version: u16,
    pub view: ViewModel,
    pub effects: Vec<UiEffect>,
    pub error: Option<String>,
    pub workspace: Option<WorkspaceSnapshot>,
    pub has_workspace_work: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mail_navigation: Option<MailNavigationSnapshot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agents_navigation: Option<AgentsNavigationSnapshot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agents_navigation_locked: Option<bool>,
}

/// Instance-local UI semantics. This is not an authentication authority or an
/// idempotency store. The host independently authorizes every request.
#[derive(Debug)]
pub struct UiModel {
    dormant_chat: Option<ChatSnapshot>,
    catalog: Option<Catalog>,
    workbench: bool,
    editor: Option<edit::Editor>,
    write: edit::WriteState,
    legacy_mail_navigation: Option<MailNavigationSnapshot>,
    agents: agents::Agents,
    workbench_seen: bool,
    workspace_restored: bool,
    workbench_recovery: Option<WorkbenchBookmark>,
    node: String,
    project: String,
    phase: Phase,
    message: String,
    pairing: Option<String>,
    pairing_required: bool,
    pending: Option<PreparedInspection>,
    pending_source: Option<PreparedSource>,
    source: Option<source::SourceState>,
    source_message: String,
    navigation_revision: u64,
    revision: u64,
    sequence: u64,
    report: Option<ReportView>,
    accepted_report: Option<RequestToken>,
    file_filter: BoundedQuery,
    symbol_filter: BoundedQuery,
    project_query: BoundedQuery,
    explorer_filter: bool,
    search_window: RowWindow,
    selected_problem: Option<(u32, u16)>,
    selected_entry: Option<u32>,
    selected_declaration: Option<u32>,
    expanded: BTreeSet<u32>,
    tree_window: RowWindow,
    outline_window: RowWindow,
    problems_window: RowWindow,
    shape_window: RowWindow,
}
impl Default for UiModel {
    fn default() -> Self {
        Self {
            dormant_chat: None,
            catalog: None,
            workbench: false,
            editor: None,
            write: edit::WriteState::default(),
            legacy_mail_navigation: None,
            agents: agents::Agents::default(),
            workbench_seen: false,
            workspace_restored: false,
            workbench_recovery: None,
            node: String::new(),
            project: String::new(),
            phase: Phase::Unpaired,
            message: "Checking the Forge session…".into(),
            pairing: None,
            pairing_required: false,
            pending: None,
            pending_source: None,
            source: None,
            source_message: String::new(),
            navigation_revision: 0,
            revision: 0,
            sequence: 0,
            report: None,
            accepted_report: None,
            file_filter: BoundedQuery::default(),
            symbol_filter: BoundedQuery::default(),
            project_query: BoundedQuery::default(),
            explorer_filter: false,
            search_window: RowWindow::default(),
            selected_problem: None,
            selected_entry: None,
            selected_declaration: None,
            expanded: BTreeSet::new(),
            tree_window: RowWindow::default(),
            outline_window: RowWindow::default(),
            problems_window: RowWindow::default(),
            shape_window: RowWindow::default(),
        }
    }
}
impl UiModel {
    pub fn phase(&self) -> Phase {
        self.phase
    }
    pub fn pending(&self) -> Option<&PreparedInspection> {
        self.pending.as_ref()
    }
    pub fn view(&self) -> ViewModel {
        self.render()
    }
    pub fn output(&self, error: Option<String>) -> Output {
        let mut view = self.render();
        if let Some(message) = &error {
            if let Some(status) = view.texts.iter_mut().find(|binding| binding.id == "status") {
                status.text = if message.len() <= MAX_TEXT_BYTES {
                    format!("Input rejected: {message}. The current state is unchanged.")
                } else {
                    "Input rejected. The current state is unchanged.".into()
                };
                status.tone = Tone::Warning;
            }
            if let Some(status) = view
                .visibility
                .iter_mut()
                .find(|binding| binding.id == "status")
            {
                status.visible = true;
            }
        }
        Output {
            protocol_version: PROTOCOL_VERSION,
            view,
            effects: vec![],
            error,
            workspace: self.workspace_snapshot(),
            has_workspace_work: self.has_workspace_work(),
            mail_navigation: self.legacy_mail_navigation.clone(),
            agents_navigation: self.agents.snapshot(),
            agents_navigation_locked: self.agents.locked().then_some(true),
        }
    }
    fn next_id(&mut self, now: u64) -> Result<String, UiError> {
        let n = self.sequence.checked_add(1).ok_or(UiError::Limit)?;
        self.sequence = n;
        Ok(format!("ui-{now}-{n}"))
    }
    fn invalidate(&mut self, effects: &mut Vec<UiEffect>) -> Result<(), UiError> {
        self.revision = self.revision.checked_add(1).ok_or(UiError::Limit)?;
        if let Some(p) = self.pending.take() {
            effects.push(UiEffect::Abort { token: p.token });
        }
        self.clear_source(effects);
        self.workbench_recovery = None;
        self.report = None;
        self.accepted_report = None;
        self.file_filter = BoundedQuery::default();
        self.symbol_filter = BoundedQuery::default();
        self.project_query = BoundedQuery::default();
        self.explorer_filter = false;
        self.search_window = RowWindow::default();
        self.selected_problem = None;
        self.selected_entry = None;
        self.selected_declaration = None;
        self.expanded.clear();
        self.tree_window = RowWindow::default();
        self.outline_window = RowWindow::default();
        self.problems_window = RowWindow::default();
        self.shape_window = RowWindow::default();
        Ok(())
    }
    fn begin_inspection(&mut self, now: u64, effects: &mut Vec<UiEffect>) -> Result<(), UiError> {
        if self.pending.is_some() {
            return Err(UiError::Busy);
        }
        self.issue_inspection(now, effects)
    }

    fn issue_inspection(&mut self, now: u64, effects: &mut Vec<UiEffect>) -> Result<(), UiError> {
        let c = self.catalog.as_ref().ok_or(UiError::NotConnected)?;
        let n = self.selected_node().ok_or(UiError::InvalidSelection)?;
        if !n.projects.iter().any(|p| p.alias == self.project) {
            return Err(UiError::InvalidSelection);
        }
        let expires = now
            .checked_add(c.timeout_ms)
            .filter(|v| *v <= MAX_JS_INTEGER)
            .ok_or(UiError::InvalidClock)?;
        let epoch = c.session_epoch.clone();
        let target_node = n.node.clone();
        let target_incarnation = n.incarnation.clone();
        let recovery = self.workbench_recovery.take();
        self.invalidate(effects)?;
        self.workbench_recovery = recovery;
        let request_id = self.next_id(now)?;
        let request = PreparedInspection {
            token: RequestToken {
                session_epoch: epoch,
                revision: self.revision,
                request_id,
            },
            node_key: self.node.clone(),
            target_node,
            target_incarnation,
            project: self.project.clone(),
            destination: "ide.inspect".into(),
            contract_version: 1,
            expires_unix_ms: expires,
        };
        self.pending = Some(request.clone());
        self.phase = Phase::Loading;
        self.message = "Inspecting… Cancel stops waiting locally, not remote work.".into();
        effects.push(UiEffect::Inspect { request });
        Ok(())
    }
    fn selected_node(&self) -> Option<&NodeChoice> {
        self.catalog
            .as_ref()?
            .nodes
            .iter()
            .find(|n| n.key == self.node)
    }
    fn current_entry(&self) -> Option<&EntryView> {
        self.report
            .as_ref()?
            .entries
            .get(self.selected_entry? as usize)
    }
    fn matches_report(&self, report: &RequestToken) -> bool {
        self.accepted_report.as_ref() == Some(report) && self.report.is_some()
    }
    fn matches_entry(&self, report: &RequestToken, entry: u32) -> bool {
        self.matches_report(report) && self.selected_entry == Some(entry)
    }
    fn select_entry(&mut self, value: u32) -> Result<(), UiError> {
        if self
            .report
            .as_ref()
            .and_then(|r| r.entries.get(value as usize))
            .is_none()
        {
            return Err(UiError::InvalidAction);
        }
        self.selected_entry = Some(value);
        self.selected_declaration = None;
        self.selected_problem = None;
        self.symbol_filter = BoundedQuery::default();
        self.outline_window = RowWindow::default();
        Ok(())
    }
}

/// Literal case-sensitive search of the displayed name, bounded by UTF-8 bytes.
#[derive(Debug, Default)]
struct BoundedQuery(String);
impl BoundedQuery {
    fn new(value: String) -> Result<Self, UiError> {
        if value.len() > MAX_FILTER_BYTES {
            Err(UiError::Limit)
        } else {
            Ok(Self(value))
        }
    }
    fn matches(&self, name: &str) -> bool {
        name.contains(&self.0)
    }
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Bounded local pages retain cursor history; no pagination backend exists.
#[derive(Debug, Default)]
struct RowWindow {
    offset: usize,
    history: Vec<usize>,
}
impl RowWindow {
    fn more(&mut self, page: &projection::RowPage, maximum: usize) {
        if !page.more() || page.rows.is_empty() {
            return;
        }
        self.history.push(self.offset);
        self.offset = (self.offset + page.rows.len()).min(maximum);
    }
    fn previous(&mut self) {
        if let Some(offset) = self.history.pop() {
            self.offset = offset;
        }
    }
}
fn failure_label(kind: FailureKind) -> &'static str {
    match kind {
        FailureKind::Denied => "Access denied",
        FailureKind::Unavailable => "Unavailable",
        FailureKind::Timeout => "Deadline expired (remote completion unknown)",
        FailureKind::InvalidResponse => "Invalid response",
        FailureKind::Limit => "Limit exceeded",
        FailureKind::Cancelled => "Stopped locally",
    }
}
