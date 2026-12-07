use super::cards::json_text_size;
use super::state::Agents;
use crate::protocol::*;
use crate::view::RowAction;

impl Agents {
    pub(super) fn clear_result(&mut self) {
        self.result.clear();
        self.result_digest = None;
        self.result_attempt = None;
        self.result_cursor = None;
        self.result_history.clear();
        self.result_next = None;
        self.result_offset = 0;
        self.result_total = 0;
        self.result_complete = false;
    }
    pub(super) fn profile(&self) -> Option<&WorkProfile> {
        self.catalog
            .as_ref()?
            .profiles
            .iter()
            .find(|p| p.alias == self.profile)
    }
    pub(super) fn base(&self) -> Option<&str> {
        self.catalog
            .as_ref()?
            .projects
            .iter()
            .find(|p| p.alias == self.project)?
            .base_revision
            .as_deref()
    }
    pub(super) fn choose_mode(&mut self) {
        // An uncertain admission must keep the exact saved form identity even
        // when the current catalog changes author roles or removes a profile.
        if let Some(WorkRequest::WorkSubmit {
            agent_profile,
            mode,
            auto_repair,
            ..
        }) = self.retry.as_ref().or(self.pending.as_ref())
        {
            self.profile = agent_profile.clone();
            self.mode = Some(*mode);
            self.auto_repair = *auto_repair;
            return;
        }
        if let Some(policy) = self.workflow_policy() {
            self.profile = policy.author_profile.clone();
            self.mode = Some(WorkMode::Plan);
            self.auto_repair = false;
            return;
        }
        let modes = self.profile().map(|p| p.modes.clone()).unwrap_or_default();
        if self.mode.is_none_or(|m| !modes.contains(&m)) {
            self.mode = modes.first().copied();
        }
    }
    pub(super) fn assignment_catalog_ready(&self) -> bool {
        self.catalog.is_some() && !matches!(self.pending, Some(WorkRequest::WorkCatalog { .. }))
    }
    pub(super) fn can_submit(&self) -> bool {
        self.workflow_submission_ready()
            && self.base().is_some()
            && self.profile().is_some()
            && self.mode.is_some()
            && valid_chat_text(&self.prompt, MAX_WORK_PROMPT_BYTES)
            && valid_chat_text(&self.criteria, MAX_WORK_CRITERIA_BYTES)
            && self.request_size() <= 16384
    }
    pub(super) fn request_size(&self) -> usize {
        512 + self.project.len()
            + self.profile.len()
            + json_text_size(&self.prompt)
            + json_text_size(&self.criteria)
    }
    pub(super) fn publication_processing(&self) -> bool {
        self.task
            .as_ref()
            .and_then(|t| t.publication.as_ref())
            .is_some_and(|p| p.status.is_processing())
    }
    pub(super) fn review_processing(&self) -> bool {
        self.task.as_ref().is_some_and(|task| {
            task.review.as_ref().is_some_and(|review| {
                !(task.status == WorkStatus::Completed && review.repair_task_id.is_some())
                    && review.is_processing()
            })
        })
    }
    pub(super) fn implementation_enabled(&self) -> bool {
        self.task.as_ref().is_some_and(|task| {
            self.catalog.as_ref().is_some_and(|catalog| {
                catalog.profiles.iter().any(|profile| {
                    profile.alias == task.agent_profile
                        && profile.modes.contains(&WorkMode::Implement)
                })
            })
        })
    }
    pub(super) fn can_decide_review(&self, decision: WorkReviewDecision) -> bool {
        if self.autonomous() {
            return false;
        }
        let Some(task) = self.task.as_ref().filter(|t| {
            t.mode == WorkMode::Implement
                && !t.status.is_processing()
                && !matches!(t.status, WorkStatus::Completed | WorkStatus::Cancelled)
        }) else {
            return false;
        };
        let Some(review) = task.review.as_ref().filter(|r| r.review_id.is_some()) else {
            return false;
        };
        if self.publication_processing() || self.review_processing() {
            return false;
        }
        match decision {
            WorkReviewDecision::Approve => {
                review.stage == "awaiting_decision"
                    && review.latest_check_status.as_deref() == Some("passed")
                    && review.candidate_commit.is_some()
                    && (review.open_findings == 0
                        || (!self.review_note.trim().is_empty()
                            && review
                                .findings
                                .iter()
                                .filter(|f| f.status == WorkFindingStatus::Open)
                                .count()
                                == review.open_findings as usize
                            && review
                                .findings
                                .iter()
                                .filter(|f| f.status == WorkFindingStatus::Open)
                                .all(|f| self.verified_finding_ids.contains(&f.finding_id))))
            }
            WorkReviewDecision::Repair => {
                review.can_repair
                    && self.implementation_enabled()
                    && !self.review_note.trim().is_empty()
            }
            WorkReviewDecision::RetryInfrastructure => review.can_retry,
            WorkReviewDecision::Escalate => {
                review.stage != "handoff" && !self.review_note.trim().is_empty()
            }
            WorkReviewDecision::Cancel => true,
        }
    }
    pub(super) fn review_action(&self, decision: WorkReviewDecision) -> Option<RowAction> {
        let task = self.task.as_ref()?;
        let review = task.review.as_ref()?;
        Some(RowAction::DecideAgentReview {
            task_id: task.task_id.clone(),
            expected_revision: task.revision,
            review_id: review.review_id.clone()?,
            candidate_commit: review.candidate_commit.clone(),
            decision,
        })
    }
    pub(super) fn can_start_repair(&self) -> bool {
        !self.autonomous()
            && !self.publication_processing()
            && self.implementation_enabled()
            && !self.review_note.trim().is_empty()
            && self.task.as_ref().is_some_and(|t| {
                t.status == WorkStatus::Completed
                    && t.review
                        .as_ref()
                        .is_some_and(|r| r.can_repair && r.candidate_commit.is_some())
            })
    }
    pub(super) fn can_retry_publication(&self) -> bool {
        !self.autonomous()
            && self.task.as_ref().is_some_and(|t| {
                t.publication.as_ref().is_some_and(|p| {
                    p.status == WorkPublicationStatus::Failed && p.publication_id.is_some()
                }) && t
                    .review
                    .as_ref()
                    .is_some_and(|r| r.can_retry && r.candidate_commit.is_some())
            })
    }
    pub(super) fn finished_plan(&self) -> bool {
        !self.autonomous()
            && self.task.as_ref().is_some_and(|t| {
                t.mode == WorkMode::Plan
                    && matches!(t.status, WorkStatus::AwaitingReview | WorkStatus::Completed)
                    && t.attempt
                        .as_ref()
                        .zip(t.result.as_ref())
                        .is_some_and(|(a, r)| {
                            a.phase == WorkAttemptPhase::Stopped && a.attempt_id == r.attempt_id
                        })
            })
    }
    pub(super) fn can_decide_plan(&self, decision: WorkPlanDecision) -> bool {
        self.finished_plan()
            && !self.publication_processing()
            && (decision == WorkPlanDecision::Cancel
                || self.task.as_ref().is_some_and(|t| {
                    self.catalog.as_ref().is_some_and(|c| {
                        c.profiles.iter().any(|p| {
                            p.alias == t.agent_profile && p.modes.contains(&decision.mode())
                        })
                    })
                }))
            && (decision != WorkPlanDecision::Revise || !self.review_note.trim().is_empty())
    }
    pub(super) fn plan_action(&self, decision: WorkPlanDecision) -> Option<RowAction> {
        let t = self.task.as_ref().filter(|_| self.finished_plan())?;
        let result = t.result.as_ref()?;
        Some(RowAction::DecideAgentPlan {
            task_id: t.task_id.clone(),
            expected_revision: t.revision,
            plan_attempt_id: result.attempt_id.clone(),
            plan_sha256: result.sha256.clone(),
            decision,
        })
    }
    pub(super) fn can_accept(&self) -> bool {
        !self.autonomous()
            && !self.finished_plan()
            && !self.publication_processing()
            && self.task.as_ref().is_some_and(|t| {
                t.status == WorkStatus::AwaitingReview
                    && (t.mode != WorkMode::Implement
                        || (t.review_required == Some(false) && t.review.is_none())
                        || t.review.as_ref().is_some_and(|r| {
                            r.can_accept && r.required_hosted_green && r.open_findings == 0
                        }))
                    && t.result.is_some()
                    && t.attempt
                        .as_ref()
                        .is_some_and(|a| a.phase == WorkAttemptPhase::Stopped)
            })
    }
    pub(super) fn can_resume(&self) -> bool {
        !self.autonomous()
            && !self.finished_plan()
            && !self.publication_processing()
            && self.task.as_ref().is_some_and(|t| {
                t.reconciliation_receipt_id.is_some()
                    && (t.mode != WorkMode::Implement
                        || t.review.as_ref().is_none_or(|r| r.review_id.is_none()))
                    && !t.status.is_processing()
                    && !matches!(t.status, WorkStatus::Completed | WorkStatus::Cancelled)
            })
    }
}
