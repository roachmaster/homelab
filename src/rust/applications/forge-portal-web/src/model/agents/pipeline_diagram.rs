//! Jenkins pipeline diagram projection: snapshot pipeline stages onto the
//! shared flow-diagram binding. Rust owns all stage mapping; the renderer
//! only lays out the binding.
use crate::protocol::{
    PipelineAvailability, PipelinePhase, PipelineStageState, PipelineStageStatus, WorkReviewSummary,
};
use crate::view::{
    BadgeTone, BadgeView, FlowDiagramBinding, FlowStageNode, FlowStageState, ViewModel,
};

/// Maximum diagram nodes. The server projection caps stages at 16; the UI
/// enforces the same cap so a malformed snapshot cannot grow the diagram.
pub(super) const MAX_STAGE_NODES: usize = 16;

forge_macros::render_template!(
    "applications/forge-portal-web/resources/pipeline_diagram.yaml",
    "applications/forge-portal-web/templates/lookup_tables.tmpl",
    "applications/forge-portal-web/resources/lookup_tables.schema.yaml",
);

fn node(stage: &PipelineStageStatus) -> FlowStageNode {
    let (state, current, base_detail) = stage_base_state(stage.status);
    let mut detail = if stage.status == PipelineStageState::Failed {
        match (&stage.finding_id, &stage.finding_summary) {
            (Some(id), Some(summary)) => format!("{id} · {summary}"),
            (Some(id), None) => id.clone(),
            (None, Some(summary)) => summary.clone(),
            (None, None) => String::new(),
        }
    } else {
        base_detail.to_string()
    };
    // A server-supplied detail (e.g. "interrupted by cancellation") composes
    // with the mapping's detail (the finding reference) rather than
    // replacing it.
    if let Some(server) = stage.detail.as_deref().filter(|v| !v.is_empty()) {
        detail = if detail.is_empty() {
            server.to_string()
        } else {
            format!("{server} · {detail}")
        };
    }
    if detail.is_empty() && stage.status == PipelineStageState::Failed {
        detail = "Stage failed".to_string();
    }
    FlowStageNode {
        id: stage.id.clone(),
        label: stage.label.clone(),
        state,
        current,
        selected: false,
        action: None,
        metrics_label: None,
        count_label: None,
        detail,
        time: None,
    }
}

fn badge(review: &WorkReviewSummary) -> BadgeView {
    let running = review
        .pipeline_stages
        .iter()
        .find(|stage| stage.status == PipelineStageState::Running);
    if let Some(stage) = running {
        return BadgeView {
            label: format!("Running · {}", stage.label),
            tone: BadgeTone::Accent,
        };
    }
    match review.pipeline_availability {
        PipelineAvailability::NoRun => BadgeView {
            label: "No run yet".to_string(),
            tone: BadgeTone::Neutral,
        },
        PipelineAvailability::StageDataUnavailable => BadgeView {
            label: "Stage detail unavailable".to_string(),
            tone: BadgeTone::Neutral,
        },
        _ => match phase_badge_static(review.pipeline_phase) {
            Some(view) => view,
            None => {
                let failed = review
                    .pipeline_stages
                    .iter()
                    .filter(|stage| stage.status == PipelineStageState::Failed)
                    .count();
                if failed == 0 {
                    BadgeView {
                        label: "Complete · all stages passed".to_string(),
                        tone: BadgeTone::Success,
                    }
                } else {
                    BadgeView {
                        label: format!(
                            "Complete · {} failed",
                            if failed == 1 {
                                "1 stage".to_string()
                            } else {
                                format!("{failed} stages")
                            }
                        ),
                        tone: BadgeTone::Warning,
                    }
                }
            }
        },
    }
}

fn summary(review: &WorkReviewSummary) -> String {
    match review.pipeline_availability {
        PipelineAvailability::NoRun | PipelineAvailability::StageDataUnavailable => {
            empty_message(review.pipeline_availability).to_string()
        }
        _ => {
            let phase = phase_summary(review.pipeline_phase);
            let passed = review
                .pipeline_stages
                .iter()
                .filter(|stage| stage.status == PipelineStageState::Passed)
                .count();
            let total = review.pipeline_stages.len().min(MAX_STAGE_NODES);
            if total == 0 {
                phase.to_string()
            } else {
                format!("{phase} {passed} of {total} stages passed.")
            }
        }
    }
}

/// Project the review's pipeline stages onto the flow-diagram binding.
/// Always pushes exactly one binding when a review exists, so the region
/// renders its no-run / unavailable message instead of disappearing.
pub(super) fn project_pipeline_diagram(view: &mut ViewModel, review: Option<&WorkReviewSummary>) {
    let Some(review) = review else {
        return;
    };
    view.flow_diagrams.push(FlowDiagramBinding {
        id: "agents-verification-pipeline-diagram",
        track_label: "Pipeline".to_string(),
        current_badge: badge(review),
        summary: summary(review),
        nodes: review
            .pipeline_stages
            .iter()
            .take(MAX_STAGE_NODES)
            .map(node)
            .collect(),
        branches: Vec::new(),
        trace_label: String::new(),
        trace_hops: Vec::new(),
        empty_message: empty_message(review.pipeline_availability).to_string(),
    });
}
