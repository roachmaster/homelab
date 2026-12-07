use super::cards::{badge, review_stage};
use super::cicd;
use super::pipeline_diagram::project_pipeline_diagram;
use super::presentation::relative_time;
use super::state::{text, visible, Agents, Pane, USAGE_PAGE};
use crate::{markdown::render_markdown, protocol::*, view::*};

impl Agents {
    pub fn project(&self, view: &mut ViewModel, connected: bool, work: bool, usage: bool) {
        let active = connected && self.active;
        view.visibility.push(visible("open-agents", connected));
        view.buttons.push(ButtonBinding {
            id: "open-agents",
            disabled: !connected || (active && self.locked()),
            pressed: Some(active),
            action: None,
        });
        if !active {
            view.visibility.push(visible("agents", false));
            return;
        }
        // Keep the retained workbench in Rust, without re-sending its large
        // catalog/report/source projections while reading a task.
        view.choices.clear();
        view.lists.clear();
        view.tables.clear();
        view.sources.clear();
        view.badges.clear();
        view.metric_cards.clear();
        view.transcripts.clear();
        view.timelines.clear();
        view.flow_diagrams.clear();
        let compose = self.pane == Pane::Compose;
        let reader = self.pane == Pane::Reader;
        let locked = self.locked();
        let pending = self.pending.is_some();
        view.badges.push(BadgeBinding {
            id: "agents-muse-db-state",
            badge: if self.catalog.as_ref().is_some_and(|c| {
                c.profiles.iter().any(|p| {
                    p.backend == WorkBackend::Muse && p.transport == Some(WorkTransport::ExternalDb)
                })
            }) {
                badge("Runner available", BadgeTone::Success)
            } else {
                badge("No runner heartbeat", BadgeTone::Neutral)
            },
        });
        if active {
            for binding in &mut view.visibility {
                if matches!(
                    binding.id,
                    "workbench" | "workbench-header-actions" | "status"
                ) {
                    binding.visible = false;
                }
            }
            for button in &mut view.buttons {
                if button.id == "open-workbench" {
                    button.disabled = locked;
                    button.pressed = Some(false);
                }
            }
        }
        view.visibility.extend([
            visible("agents", active),
            visible(
                "agents-status",
                self.warning
                    || pending && !reader
                    || self.retry.is_some()
                    || !reader
                        && self
                            .task
                            .as_ref()
                            .is_some_and(|t| t.status == WorkStatus::CancelRequested),
            ),
            visible(
                "agents-usage-status",
                self.pending_usage.is_some() || self.usage_waiting || !self.usage_status.is_empty(),
            ),
            visible("agents-usage-pagination", self.providers.len() > USAGE_PAGE),
            visible("agents-compose", active && work && compose),
            visible(
                "agents-compose-repair-policy",
                active && compose && self.mode == Some(WorkMode::Implement),
            ),
            visible(
                "agents-compose-limit",
                active && compose && self.request_size() > 16384,
            ),
            visible("agents-overview", active && !compose && !reader),
            visible("agents-reader", active && work && reader),
            visible(
                "agents-verification",
                active && reader && self.task.as_ref().is_some_and(|t| t.review.is_some()),
            ),
            visible(
                "agents-verification-pipeline",
                active && reader && self.task.as_ref().is_some_and(|t| t.review.is_some()),
            ),
            visible(
                "agents-progress-panel",
                active && reader && self.task.as_ref().is_some_and(|t| t.attempt.is_some()),
            ),
            visible("agents-back", active && (compose || reader)),
            visible("agents-new", active && work && !compose),
            visible("agents-retry", active && self.retry.is_some()),
            visible(
                "agents-cancel",
                active
                    && reader
                    && self.task.as_ref().is_some_and(|t| {
                        matches!(t.status, WorkStatus::Queued | WorkStatus::Running)
                    }),
            ),
            visible(
                "agents-plan-actions",
                active && reader && self.finished_plan(),
            ),
            visible(
                "agents-plan-unavailable",
                active
                    && reader
                    && self.finished_plan()
                    && !self.can_decide_plan(WorkPlanDecision::Resume),
            ),
            visible(
                "agents-publication",
                active && reader && self.task.as_ref().is_some_and(|t| t.publication.is_some()),
            ),
            visible(
                "agents-publication-link",
                active
                    && reader
                    && self
                        .task
                        .as_ref()
                        .and_then(|t| t.publication.as_ref())
                        .is_some_and(|p| p.pr_url.is_some()),
            ),
            visible("agents-accept-help", active && reader && self.can_accept()),
            visible("agents-accept", active && reader && self.can_accept()),
            visible("agents-resume", active && reader && self.can_resume()),
            visible(
                "agents-verification-actions",
                active && reader && self.task.as_ref().is_some_and(|t| t.review.is_some()),
            ),
            visible(
                "agents-review-approve",
                active
                    && reader
                    && self
                        .task
                        .as_ref()
                        .and_then(|t| t.review.as_ref())
                        .is_some_and(|r| r.stage == "awaiting_decision"),
            ),
            visible(
                "agents-review-repair",
                active
                    && reader
                    && self.task.as_ref().is_some_and(|t| {
                        t.status != WorkStatus::Completed
                            && t.review.as_ref().is_some_and(|r| r.can_repair)
                    }),
            ),
            visible(
                "agents-review-escalate",
                active
                    && reader
                    && self.task.as_ref().is_some_and(|t| {
                        !matches!(t.status, WorkStatus::Completed | WorkStatus::Cancelled)
                            && t.review
                                .as_ref()
                                .is_some_and(|r| r.review_id.is_some() && r.stage != "handoff")
                    }),
            ),
            visible(
                "agents-review-retry",
                active
                    && reader
                    && self.task.as_ref().is_some_and(|t| {
                        t.publication
                            .as_ref()
                            .is_none_or(|p| p.status != WorkPublicationStatus::Failed)
                            && t.review.as_ref().is_some_and(|r| r.can_retry)
                    }),
            ),
            visible(
                "agents-completed-repair",
                active
                    && reader
                    && self.task.as_ref().is_some_and(|t| {
                        t.status == WorkStatus::Completed
                            && t.review.as_ref().is_some_and(|r| r.can_repair)
                    }),
            ),
            visible(
                "agents-publication-retry",
                active
                    && reader
                    && self.task.as_ref().is_some_and(|t| {
                        t.publication.as_ref().is_some_and(|p| {
                            p.status == WorkPublicationStatus::Failed && p.publication_id.is_some()
                        }) && t.review.as_ref().is_some_and(|r| r.can_retry)
                    }),
            ),
            visible(
                "agents-result-panel",
                active && reader && self.result_digest.is_some(),
            ),
            visible(
                "agents-external-result-panel",
                active
                    && reader
                    && self
                        .task
                        .as_ref()
                        .is_some_and(|t| t.external_result.is_some()),
            ),
            visible(
                "agents-review",
                active
                    && reader
                    && (self.can_accept()
                        || self.can_resume()
                        || self.finished_plan()
                        || self.task.as_ref().is_some_and(|t| t.review.is_some())),
            ),
            visible("agents-list-pagination", active && !compose && !reader),
            visible("agents-usage", active && usage && !compose && !reader),
            visible("agents-task-list", active && work && !compose && !reader),
            visible("agents-attention", active && work && !compose && !reader),
            visible(
                "agents-task-scope-field",
                active && work && !compose && !reader,
            ),
            visible("agents-unsupported", active && !work && !usage),
        ]);
        let defect = self.task.as_ref().and_then(|task| task.defect.as_ref());
        let filed = self
            .task
            .as_ref()
            .map_or(&[][..], |task| task.filed_defects.as_slice());
        view.visibility.extend([
            visible("agents-defect-panel", active && reader && defect.is_some()),
            visible(
                "agents-filed-defects-panel",
                active && reader && !filed.is_empty(),
            ),
            visible(
                "agents-defect-discovery",
                active && reader && defect.is_some_and(|d| d.discovering_task_id.is_some()),
            ),
        ]);
        view.badges.push(BadgeBinding {
            id: "agents-defect-badge",
            badge: badge(
                defect.map_or_else(
                    || "Defect".into(),
                    |d| format!("Defect · {}", d.severity.value()),
                ),
                BadgeTone::Warning,
            ),
        });
        view.texts.push(text(
            "agents-defect-context",
            defect.map_or_else(String::new, |d| {
                format!(
                    "{}\nWhere: {} · {} @ {}\nObserved: {}\nExpected: {}\nEvidence: {}{}",
                    d.summary,
                    d.location.repo_path,
                    d.location.function,
                    d.location.commit,
                    d.observed_behavior,
                    d.expected_behavior,
                    d.evidence,
                    d.discovering_workflow_id
                        .as_ref()
                        .map_or_else(String::new, |id| format!("\nDiscovering workflow: {id}"))
                )
            }),
        ));
        view.buttons.push(ButtonBinding {
            id: "agents-defect-discovery",
            disabled: !active || locked || pending,
            pressed: None,
            action: defect
                .and_then(|d| d.discovering_task_id.as_ref())
                .map(|task_id| RowAction::OpenAgentTask {
                    task_id: task_id.clone(),
                }),
        });
        let review = self.task.as_ref().and_then(|task| task.review.as_ref());
        view.badges.push(BadgeBinding {
            id: "agents-verification-status",
            badge: review.map_or_else(
                || badge("Review unavailable", BadgeTone::Neutral),
                |r| {
                    badge(
                        if r.can_accept {
                            "Ready for final review"
                        } else {
                            review_stage(&r.stage)
                        },
                        match r.stage.as_str() {
                            "passed" | "ready" | "complete" => BadgeTone::Success,
                            "handoff"
                            | "escalated"
                            | "infrastructure_failed"
                            | "hosted_failed"
                            | "failed" => BadgeTone::Warning,
                            _ => BadgeTone::Neutral,
                        },
                    )
                },
            ),
        });
        view.texts.extend([
            text(
                "agents-verification-counts",
                review.map_or_else(String::new, |r| {
                    format!(
                        "{} · {} open · {} verified",
                        if r.round == 0 {
                            "Initial review".into()
                        } else {
                            format!("{} repair retries", r.round)
                        },
                        r.open_findings,
                        r.verified_findings
                    )
                }),
            ),
            text(
                "agents-verification-check",
                review.map_or_else(String::new, |r| {
                    let status = r
                        .latest_check_status
                        .as_deref()
                        .map(review_stage)
                        .unwrap_or("Not reported");
                    match r.toolchain.as_deref() {
                        Some(toolchain) => format!("Latest check · {status} · {toolchain}"),
                        None => format!("Latest check · {status}"),
                    }
                }),
            ),
            text(
                "agents-verification-handoff",
                review
                    .and_then(|r| r.handoff_reason.as_deref())
                    .unwrap_or(""),
            ),
            text(
                "agents-verification-source",
                review.map_or_else(String::new, |r| {
                    r.candidate_commit.as_deref().map_or_else(
                        || "Candidate not recorded yet".into(),
                        |head| format!("Candidate · {head}"),
                    )
                }),
            ),
            text(
                "agents-verification-policy",
                review.map_or("", |r| {
                    if r.auto_repair {
                        "Automatic repairs authorized within the task's bounded policy."
                    } else {
                        "Each repair requires an explicit owner decision."
                    }
                }),
            ),
        ]);
        view.transcripts.push(TranscriptBinding {
            id: "agents-verification-findings",
            conversation: 0,
            assistant_label: Some("Review"),
            messages: review.map_or_else(Vec::new, |r| {
                r.findings
                    .iter()
                    .map(|finding| TranscriptMessage {
                        role: ChatRole::Assistant,
                        content: format!(
                            "{} · {}\n{}{}{}",
                            finding.finding_id,
                            if finding.status == WorkFindingStatus::Verified {
                                "Verified"
                            } else {
                                "Open"
                            },
                            {
                                let mut details = vec![finding.summary.clone()];
                                for (label, value) in [
                                    ("Check", &finding.check_id),
                                    ("Path", &finding.path),
                                    ("Diagnostic", &finding.diagnostic_code),
                                    ("Reproduce", &finding.reproduction),
                                    ("Evidence", &finding.evidence_digest),
                                ] {
                                    if !value.is_empty() {
                                        details.push(format!("{label}: {value}"));
                                    }
                                }
                                details.join("\n")
                            },
                            if finding.expected.is_empty() {
                                String::new()
                            } else {
                                format!("\nExpected: {}", finding.expected)
                            },
                            if finding.actual.is_empty() {
                                String::new()
                            } else {
                                format!("\nObserved: {}", finding.actual)
                            }
                        ),
                        rendered_html: None,
                        notice: None,
                    })
                    .collect()
            }),
        });
        project_pipeline_diagram(view, review);
        cicd::CicdState::project_overview(
            view,
            active,
            !compose && !reader,
            &self.project,
            self.catalog.as_ref(),
            self.now_ms,
        );
        self.cicd
            .project_reader(view, active, reader, self.task.as_ref(), self.now_ms);
        view.texts.extend([
            text("agents-status", &self.status),
            text("agents-usage-status", &self.usage_status),
            text(
                "agents-usage-page",
                format!(
                    "Agents {}–{} of {}",
                    self.usage_page + 1,
                    (self.usage_page + USAGE_PAGE).min(self.providers.len()),
                    self.providers.len()
                ),
            ),
            text(
                "agents-worker",
                self.catalog
                    .as_ref()
                    .map_or("Worker status unknown", |c| match c.worker_status {
                        WorkWorkerStatus::Ready => "Worker ready",
                        WorkWorkerStatus::Offline => "Worker offline",
                        WorkWorkerStatus::Unknown => "Worker status unknown",
                    }),
            ),
            text(
                "agents-base",
                self.base().map_or_else(
                    || "Waiting for a verified project revision from the worker.".into(),
                    |v| format!("Base revision · {}", &v[..12]),
                ),
            ),
            text(
                "agents-task-title",
                self.task.as_ref().map_or_else(
                    || {
                        if self.warning {
                            "Task unavailable".into()
                        } else {
                            "Loading task…".into()
                        }
                    },
                    |t| {
                        t.title
                            .clone()
                            .unwrap_or_else(|| format!("Task {}", &t.task_id[..8]))
                    },
                ),
            ),
            text(
                "agents-task-status",
                self.task
                    .as_ref()
                    .map_or_else(String::new, |t| t.status.label().into()),
            ),
            text(
                "agents-task-mode",
                self.task
                    .as_ref()
                    .map_or_else(String::new, |t| format!("Mode · {}", t.mode.label())),
            ),
            text(
                "agents-task-prompt",
                self.task.as_ref().map_or("", |t| t.prompt.as_str()),
            ),
            text(
                "agents-task-criteria",
                self.task
                    .as_ref()
                    .map_or("", |t| t.acceptance_criteria.as_str()),
            ),
            text(
                "agents-attempt",
                self.progress.last().map_or_else(
                    || {
                        self.task
                            .as_ref()
                            .filter(|t| t.status != WorkStatus::Queued)
                            .and_then(|t| t.attempt.as_ref())
                            .map_or_else(String::new, |a| a.summary.clone())
                    },
                    |e| {
                        let p = e.progress.as_ref().expect("retained public report");
                        format!(
                            "{} · {}",
                            if p.stage == WorkProgressStage::Plan {
                                "Plan saved"
                            } else {
                                "Progress saved"
                            },
                            relative_time(&e.created_at, self.now_ms)
                        )
                    },
                ),
            ),
            text(
                "agents-result-page",
                format!(
                    "Bytes {}–{} of {}{}",
                    self.result_offset,
                    self.result_offset + self.result.len() as u64,
                    self.result_total,
                    if self.result_complete {
                        " · end of result"
                    } else {
                        ""
                    }
                ),
            ),
        ]);
        let publication = self.task.as_ref().and_then(|t| t.publication.as_ref());
        view.texts.push(TextBinding {
            id: "agents-publication-status",
            text: publication.map_or("", |p| p.status.label()).into(),
            tone: publication.map_or(Tone::Neutral, |p| {
                if p.status == WorkPublicationStatus::Failed {
                    Tone::Error
                } else if p.status == WorkPublicationStatus::Published {
                    Tone::Accent
                } else {
                    Tone::Neutral
                }
            }),
        });
        view.texts.push(text(
            "agents-publication-summary",
            publication.and_then(|p| p.summary.as_deref()).unwrap_or(""),
        ));
        view.texts.push(text(
            "agents-publication-reference",
            publication.map_or_else(String::new, |p| {
                let mut details = Vec::new();
                if let Some(branch) = &p.branch {
                    details.push(format!("Branch · {branch}"));
                }
                if let Some(commit) = &p.commit_sha {
                    details.push(format!("Commit · {}", &commit[..12]));
                }
                details.join(" · ")
            }),
        ));
        let link = publication
            .and_then(|p| p.pr_url.as_ref())
            .map(|url| format!("[View pull request]({url})"));
        view.transcripts.push(TranscriptBinding {
            id: "agents-publication-link",
            conversation: 0,
            assistant_label: Some("Pull request"),
            messages: link.map_or_else(Vec::new, |content| {
                vec![TranscriptMessage {
                    role: ChatRole::Assistant,
                    rendered_html: render_markdown(&content),
                    content,
                    notice: None,
                }]
            }),
        });
        if let Some(binding) = view.texts.iter_mut().find(|b| b.id == "agents-status") {
            binding.tone = if self.warning {
                Tone::Warning
            } else {
                Tone::Neutral
            };
        }
        self.project_detail(
            view, active, locked, pending, work, compose, reader, review, filed,
        );
    }
}
