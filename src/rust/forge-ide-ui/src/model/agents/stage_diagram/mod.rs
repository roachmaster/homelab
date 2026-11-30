//! Bounded monotonic event-stream stage trace and visual diagram projection.
//! Authoritative current state comes from `WorkTaskDetail`; visited stages,
//! loops and timestamps come strictly from provenance-verified `WorkLogEvent`s.
use super::*;
use std::collections::BTreeMap;

pub(super) const MAX_STAGE_HOPS: usize = 32;
pub(super) const MAX_STAGE_NODES: usize = 16;
pub(super) const MAX_STAGE_BRANCHES: usize = 6;
pub(super) const MAX_HOP_DETAIL_CHARS: usize = 160;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum StageKey {
    WorkflowPlan,
    WorkflowPlanReview,
    WorkflowPlanRevision,
    WorkflowImplement,
    WorkflowChecks,
    WorkflowCodeReview,
    WorkflowRepair,
    WorkflowPublishing,
    WorkflowHosted,
    WorkflowMerging,
    WorkflowCompleted,
    Queued,
    Running,
    ReviewAndChecks,
    Publish,
    ReadyForReview,
    Accepted,
    DeliveryVerify,
    DeliveryRepair,
    DeliveryDeploy,
    Resumed,
    NeedsReconcile,
    CancelRequested,
    Cancelled,
    Escalated,
    Failed,
    QuotaBlocked,
    BlockedAuth,
    BlockedPermission,
}

impl StageKey {
    fn id(self) -> &'static str {
        match self {
            Self::WorkflowPlan => "plan",
            Self::WorkflowPlanReview => "plan_review",
            Self::WorkflowPlanRevision => "plan_revision",
            Self::WorkflowImplement => "implement",
            Self::WorkflowChecks => "checks",
            Self::WorkflowCodeReview => "code_review",
            Self::WorkflowRepair => "repair",
            Self::WorkflowPublishing => "publish",
            Self::WorkflowHosted => "hosted",
            Self::WorkflowMerging => "merge",
            Self::WorkflowCompleted => "merged",
            Self::Queued => "queued",
            Self::Running => "running",
            Self::ReviewAndChecks => "review_checks",
            Self::Publish => "standalone_publish",
            Self::ReadyForReview => "ready_for_review",
            Self::Accepted => "accepted",
            Self::DeliveryVerify => "delivery_verify",
            Self::DeliveryRepair => "delivery_repair",
            Self::DeliveryDeploy => "delivery_deploy",
            Self::Resumed => "resumed",
            Self::NeedsReconcile => "needs_reconcile",
            Self::CancelRequested => "cancel_requested",
            Self::Cancelled => "cancelled",
            Self::Escalated => "escalated",
            Self::Failed => "failed",
            Self::QuotaBlocked => "quota_blocked",
            Self::BlockedAuth => "blocked_auth",
            Self::BlockedPermission => "blocked_permission",
        }
    }

    fn is_primary_workflow(self) -> bool {
        matches!(
            self,
            Self::WorkflowPlan
                | Self::WorkflowPlanReview
                | Self::WorkflowImplement
                | Self::WorkflowChecks
                | Self::WorkflowCodeReview
                | Self::WorkflowPublishing
                | Self::WorkflowHosted
                | Self::WorkflowMerging
                | Self::WorkflowCompleted
        )
    }

    fn is_primary_standalone(self) -> bool {
        matches!(
            self,
            Self::Queued
                | Self::Running
                | Self::ReviewAndChecks
                | Self::Publish
                | Self::ReadyForReview
                | Self::Accepted
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct StageStats {
    visits: u32,
    checkpoint_count: u32,
    first_sequence: u64,
    last_sequence: u64,
    first_at: String,
    last_at: String,
}

impl StageStats {
    pub(super) fn record(&mut self, seq: u64, at: &str, is_new_visit: bool, is_checkpoint: bool) {
        if self.first_sequence == 0 {
            self.first_sequence = seq;
            self.first_at = at.into();
        }
        self.last_sequence = seq;
        self.last_at = at.into();
        if is_new_visit || self.visits == 0 {
            self.visits = self.visits.saturating_add(1);
        }
        if is_checkpoint {
            self.checkpoint_count = self.checkpoint_count.saturating_add(1);
        }
    }

    pub(super) fn sequence_range(&self) -> String {
        if self.first_sequence == self.last_sequence {
            format!("#{}", self.first_sequence)
        } else {
            format!("#{}–#{}", self.first_sequence, self.last_sequence)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TraceHop {
    stage: StageKey,
    badge: BadgeView,
    first_sequence: u64,
    last_sequence: u64,
    first_at: String,
    last_at: String,
    event_count: u32,
    note: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct StageTrace {
    first_sequence: u64,
    last_sequence: u64,
    observed_events: u32,
    omitted_hops: u32,
    stats: BTreeMap<StageKey, StageStats>,
    hops: Vec<TraceHop>,
    last_workflow_stage: Option<StageKey>,
    last_standalone_stage: Option<StageKey>,
    last_hop_stage: Option<StageKey>,
}

impl StageTrace {
    pub(super) fn clear(&mut self) {
        self.first_sequence = 0;
        self.last_sequence = 0;
        self.observed_events = 0;
        self.omitted_hops = 0;
        self.stats.clear();
        self.hops.clear();
        self.last_workflow_stage = None;
        self.last_standalone_stage = None;
        self.last_hop_stage = None;
    }

    pub(super) fn last_sequence(&self) -> u64 {
        self.last_sequence
    }

    pub(super) fn fold(&mut self, task: &WorkTaskDetail, events: &[WorkLogEvent]) {
        for event in events {
            if event.sequence <= self.last_sequence || event.correlation_id != task.correlation_id {
                continue;
            }
            if self.first_sequence == 0 {
                self.first_sequence = event.sequence;
            }
            self.last_sequence = event.sequence;
            self.observed_events = self.observed_events.saturating_add(1);

            let Some((stage, hop_badge, is_checkpoint, note)) = self.classify_event(task, event)
            else {
                continue;
            };

            let same_as_active = self.last_hop_stage == Some(stage);
            let is_new_visit = !same_as_active;
            self.stats.entry(stage).or_default().record(
                event.sequence,
                &event.created_at,
                is_new_visit,
                is_checkpoint,
            );

            if stage.is_primary_workflow() {
                self.last_workflow_stage = Some(stage);
            }
            if stage.is_primary_standalone() {
                self.last_standalone_stage = Some(stage);
            }

            if same_as_active {
                if let Some(active) = self.hops.last_mut() {
                    active.last_sequence = event.sequence;
                    active.last_at = event.created_at.clone();
                    active.event_count = active.event_count.saturating_add(1);
                    if !note.is_empty() {
                        active.note = note;
                    }
                }
            } else {
                if self.hops.len() == MAX_STAGE_HOPS {
                    // Preserve the first hop plus the latest MAX_STAGE_HOPS - 1 hops.
                    self.hops.remove(1);
                    self.omitted_hops = self.omitted_hops.saturating_add(1);
                }
                self.hops.push(TraceHop {
                    stage,
                    badge: hop_badge,
                    first_sequence: event.sequence,
                    last_sequence: event.sequence,
                    first_at: event.created_at.clone(),
                    last_at: event.created_at.clone(),
                    event_count: 1,
                    note,
                });
                self.last_hop_stage = Some(stage);
            }
        }
    }

    fn classify_event(
        &self,
        task: &WorkTaskDetail,
        event: &WorkLogEvent,
    ) -> Option<(StageKey, BadgeView, bool, String)> {
        // Strict provenance checks matching history.rs. Linked workflow tasks
        // (reviewer / repair child tasks) follow their own task lifecycle rather
        // than the parent workflow's phase track.
        if let Some(p) = event.workflow_progress.as_ref() {
            if is_workflow_root_task(task)
                && task
                    .workflow
                    .as_ref()
                    .is_some_and(|w| w.workflow_id == p.workflow_id)
            {
                let stage = workflow_phase_key(p.phase);
                let hop_badge = workflow_phase_badge(p.phase);
                return Some((stage, hop_badge, false, compact_note(&p.summary)));
            }
            if event.kind == WorkEventKind::Checkpoint
                && event.progress.is_none()
                && event.external_progress.is_none()
            {
                return None;
            }
        }

        let verified_external = event.external_progress.as_ref().filter(|p| {
            task.external_result
                .as_ref()
                .is_none_or(|r| r.assignment_id == p.assignment_id)
        });
        let verified_native = event.progress.as_ref().filter(|p| {
            event.progress_verified
                || task
                    .attempt
                    .as_ref()
                    .is_some_and(|a| a.attempt_id == p.attempt_id)
        });

        if event.kind == WorkEventKind::Checkpoint {
            let has_unverified_payload = (event.workflow_progress.is_some()
                || event.external_progress.is_some()
                || event.progress.is_some())
                && verified_external.is_none()
                && verified_native.is_none();
            if has_unverified_payload {
                return None;
            }
            let note = verified_external
                .map(|p| compact_note(&p.summary))
                .or_else(|| verified_native.map(|p| compact_note(&p.summary)))
                .unwrap_or_default();
            if is_workflow_root_task(task) && task.workflow.is_some() {
                let stage = match self.last_hop_stage {
                    Some(StageKey::WorkflowPlanRevision) => StageKey::WorkflowPlanRevision,
                    Some(StageKey::WorkflowRepair) => StageKey::WorkflowRepair,
                    _ => self.last_workflow_stage.unwrap_or(match task.mode {
                        WorkMode::Plan => StageKey::WorkflowPlan,
                        WorkMode::Implement => StageKey::WorkflowImplement,
                        WorkMode::Review => StageKey::WorkflowCodeReview,
                    }),
                };
                let hop_badge = workflow_stage_badge(stage);
                return Some((stage, hop_badge, true, note));
            }
            let hop_badge = if let Some(p) = verified_native {
                if p.stage == WorkProgressStage::Plan {
                    badge("Plan saved", BadgeTone::Accent)
                } else {
                    badge("Progress", BadgeTone::Neutral)
                }
            } else if verified_external.is_some() {
                badge("External progress", BadgeTone::Accent)
            } else {
                badge("Progress", BadgeTone::Neutral)
            };
            return Some((StageKey::Running, hop_badge, true, note));
        }

        let note = verified_external
            .map(|p| compact_note(&p.summary))
            .or_else(|| verified_native.map(|p| compact_note(&p.summary)))
            .unwrap_or_default();
        let stage = match event.kind {
            WorkEventKind::Queued => StageKey::Queued,
            WorkEventKind::Started => StageKey::Running,
            WorkEventKind::Checkpoint => unreachable!(),
            WorkEventKind::CancelRequested => StageKey::CancelRequested,
            WorkEventKind::Cancelled => StageKey::Cancelled,
            WorkEventKind::AwaitingReview => StageKey::ReadyForReview,
            WorkEventKind::Completed => StageKey::Accepted,
            WorkEventKind::Failed => StageKey::Failed,
            WorkEventKind::QuotaBlocked => StageKey::QuotaBlocked,
            WorkEventKind::BlockedAuth => StageKey::BlockedAuth,
            WorkEventKind::BlockedPermission => StageKey::BlockedPermission,
            WorkEventKind::NeedsReconcile => StageKey::NeedsReconcile,
            WorkEventKind::Resumed => StageKey::Resumed,
        };
        Some((stage, raw_event_badge(event.kind), false, note))
    }

    pub(super) fn stats(&self, key: StageKey) -> Option<&StageStats> {
        self.stats.get(&key)
    }

    pub(super) fn has(&self, key: StageKey) -> bool {
        self.stats.contains_key(&key)
    }
}

impl Agents {
    pub(super) fn clear_stage_trace(&mut self) {
        self.stage_trace.clear();
    }

    pub(super) fn fold_stage_events(&mut self, events: &[WorkLogEvent]) {
        if let Some(task) = self.task.as_ref() {
            self.stage_trace.fold(task, events);
        }
    }

    pub(super) fn project_stage_diagram(&self, view: &mut ViewModel, visible_now: bool) {
        let show = visible_now && self.task.is_some();
        view.visibility.push(visible("agents-stage-panel", show));
        let Some(task) = self.task.as_ref().filter(|_| show) else {
            view.texts
                .push(text("agents-current-stage", "Current stage unavailable"));
            view.flow_diagrams.push(FlowDiagramBinding {
                id: "agents-stage-diagram",
                track_label: String::new(),
                current_badge: badge("No task selected", BadgeTone::Neutral),
                summary: String::new(),
                nodes: Vec::new(),
                branches: Vec::new(),
                trace_label: "Observed event path".into(),
                trace_hops: Vec::new(),
                empty_message: "Open a task to view its event-stream path.".into(),
            });
            return;
        };

        let diagram = build_diagram(
            task,
            &self.stage_trace,
            self.events_loaded,
            self.events_more,
            self.now_ms,
        );
        let current_stage = if self.warning {
            "Update unavailable · stage evidence is the last accepted snapshot".into()
        } else {
            diagram.nodes.iter().find(|node| node.current).map_or_else(
                || "No current stage reported".into(),
                |node| node.label.clone(),
            )
        };
        view.texts.push(text("agents-current-stage", current_stage));
        view.flow_diagrams.push(diagram);
    }
}

/// Linked workflow reviewer tasks carry the shared parent `workflow` projection
/// from the backend (`workflow_id` / `forge_external_workflow.tasks`), but own
/// their own `Queued -> Running -> Ready for review -> Accepted/Review complete`
/// lifecycle rather than the parent workflow's phase track.
pub(super) fn is_linked_reviewer_task(task: &WorkTaskDetail) -> bool {
    (task.workflow.is_some() || task.workflow_required)
        && (task.mode == WorkMode::Review
            || task.workflow.as_ref().is_some_and(|w| {
                w.reviewer_task_id.as_deref() == Some(task.task_id.as_str())
                    || task.agent_profile == w.reviewer_profile
            }))
}

pub(super) fn is_linked_repair_task(task: &WorkTaskDetail) -> bool {
    task.review
        .as_ref()
        .and_then(|r| r.parent_task_id.as_ref())
        .is_some()
}

pub(super) fn is_workflow_root_task(task: &WorkTaskDetail) -> bool {
    !is_linked_reviewer_task(task) && !is_linked_repair_task(task)
}

pub(super) fn build_diagram(
    task: &WorkTaskDetail,
    trace: &StageTrace,
    events_loaded: bool,
    events_more: bool,
    now_ms: u64,
) -> FlowDiagramBinding {
    let mut binding = if is_linked_reviewer_task(task) {
        build_standalone_simple_diagram(task, trace, events_loaded, events_more, now_ms)
    } else if is_linked_repair_task(task) {
        build_standalone_implement_diagram(task, trace, events_loaded, events_more, now_ms)
    } else if let Some(workflow) = task.workflow.as_ref() {
        build_workflow_diagram(task, workflow, trace, events_loaded, events_more, now_ms)
    } else if task.workflow_required {
        build_degraded_workflow_diagram(task, trace, events_loaded, events_more, now_ms)
    } else if task.mode == WorkMode::Implement
        || task.review.is_some()
        || task.publication.is_some()
    {
        build_standalone_implement_diagram(task, trace, events_loaded, events_more, now_ms)
    } else {
        build_standalone_simple_diagram(task, trace, events_loaded, events_more, now_ms)
    };

    // Append post-merge delivery continuation whenever present on a completed/merged
    // root task (never attach parent delivery stages onto a linked child task).
    let delivery_active = task.delivery.as_ref().filter(|_| {
        is_workflow_root_task(task)
            && task.workflow.as_ref().map_or(
                !task.workflow_required && task.status == WorkStatus::Completed,
                |workflow| workflow.phase == WorkWorkflowPhase::Completed,
            )
    });
    if let Some(delivery) = delivery_active {
        append_delivery_stages(&mut binding, delivery, now_ms);
    }

    // Enforce strict output bounds.
    binding.nodes.truncate(MAX_STAGE_NODES);
    binding.branches.truncate(MAX_STAGE_BRANCHES);

    let total = binding.nodes.len();
    let current_pos = binding
        .nodes
        .iter()
        .position(|n| n.current)
        .map(|idx| idx + 1);
    let stream_status = completeness_label(trace, events_loaded, events_more);
    binding.summary = if let Some(current_pos) = current_pos {
        format!(
            "Stage {current_pos} of {total} · {} · {stream_status}",
            binding.current_badge.label
        )
    } else {
        format!(
            "No current stage reported · {} · {stream_status}",
            binding.current_badge.label
        )
    };

    let (trace_label, trace_hops) = build_trace_hops(trace, events_loaded, now_ms);
    binding.trace_label = trace_label;
    binding.trace_hops = trace_hops;
    binding
}

mod helpers;
mod standalone;
mod workflow;

use helpers::*;
use standalone::*;
use workflow::*;
