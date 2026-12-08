use super::cards::{badge, mode_value, provider_card, task_badge};
use super::presentation::{model_title, relative_time, short_time};
use super::state::{text, visible, Agents, USAGE_PAGE};
use super::triage;
use crate::{markdown::render_markdown, protocol::*, view::*};

impl Agents {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn project_detail(
        &self,
        view: &mut ViewModel,
        active: bool,
        locked: bool,
        pending: bool,
        work: bool,
        compose: bool,
        reader: bool,
        review: Option<&WorkReviewSummary>,
        filed: &[WorkDefectLink],
    ) {
        let enabled = active && !locked;
        for (id, disabled) in [
            ("agents-usage-previous", self.usage_page == 0),
            (
                "agents-usage-next",
                self.usage_page + USAGE_PAGE >= self.providers.len(),
            ),
            ("agents-back", !enabled),
            ("agents-new", !enabled || !self.assignment_catalog_ready()),
            ("agents-refresh", !enabled || pending),
            ("agents-send", !enabled || pending || !self.can_submit()),
            ("agents-discard", !enabled),
            ("agents-retry", !active || pending || self.retry.is_none()),
            ("agents-cancel", !enabled || pending),
            ("agents-accept", !enabled || pending || !self.can_accept()),
            ("agents-resume", !enabled || pending || !self.can_resume()),
            (
                "agents-next",
                !enabled || pending || self.list_next.is_none(),
            ),
            (
                "agents-previous",
                !enabled || pending || self.list_history.is_empty(),
            ),
            (
                "agents-result-next",
                !enabled || pending || self.result_next.is_none(),
            ),
            (
                "agents-result-previous",
                !enabled || pending || self.result_history.is_empty(),
            ),
            (
                "agents-usage-refresh",
                !active || self.pending_usage.is_some() || self.selected_usage.is_none(),
            ),
        ] {
            view.buttons.push(ButtonBinding {
                id,
                disabled,
                action: None,
                pressed: None,
            });
        }
        for (id, decision) in [
            ("agents-plan-resume", WorkPlanDecision::Resume),
            ("agents-plan-revise", WorkPlanDecision::Revise),
            ("agents-plan-cancel", WorkPlanDecision::Cancel),
        ] {
            view.buttons.push(ButtonBinding {
                id,
                disabled: !enabled || pending || !self.can_decide_plan(decision),
                pressed: None,
                action: self.plan_action(decision),
            });
        }
        for (id, decision) in [
            ("agents-review-approve", WorkReviewDecision::Approve),
            ("agents-review-repair", WorkReviewDecision::Repair),
            ("agents-review-escalate", WorkReviewDecision::Escalate),
            (
                "agents-review-retry",
                WorkReviewDecision::RetryInfrastructure,
            ),
        ] {
            view.buttons.push(ButtonBinding {
                id,
                disabled: !enabled || pending || !self.can_decide_review(decision),
                pressed: None,
                action: self.review_action(decision),
            });
        }
        view.buttons.push(ButtonBinding {
            id: "agents-completed-repair",
            disabled: !enabled || pending || !self.can_start_repair(),
            pressed: None,
            action: self.task.as_ref().and_then(|task| {
                Some(RowAction::RepairAgentTask {
                    task_id: task.task_id.clone(),
                    expected_revision: task.revision,
                    candidate_commit: task.review.as_ref()?.candidate_commit.clone()?,
                })
            }),
        });
        view.buttons.push(ButtonBinding {
            id: "agents-publication-retry",
            disabled: !enabled || pending || !self.can_retry_publication(),
            pressed: None,
            action: self.task.as_ref().and_then(|task| {
                Some(RowAction::RetryAgentPublication {
                    task_id: task.task_id.clone(),
                    expected_revision: task.revision,
                    publication_id: task.publication.as_ref()?.publication_id.clone()?,
                    candidate_commit: task.review.as_ref()?.candidate_commit.clone()?,
                })
            }),
        });
        for (id, allowed) in [
            (
                "agents-auto-repair",
                compose && self.mode == Some(WorkMode::Implement),
            ),
            ("agents-plan-auto-repair", reader && self.finished_plan()),
        ] {
            let task = (id == "agents-plan-auto-repair")
                .then_some(self.task.as_ref())
                .flatten();
            view.checks.push(CheckboxBinding {
                id,
                visible: true,
                label: None,
                checked: self.auto_repair,
                disabled: !enabled || pending || !allowed,
                action: Some(FilterAction::SetAgentAutoRepair {
                    task_id: task.map(|t| t.task_id.clone()),
                    expected_revision: task.map(|t| t.revision),
                }),
            });
        }
        for (index, id) in AGENT_FINDING_CHECKBOX_IDS.iter().enumerate() {
            let finding = review.and_then(|r| {
                r.findings
                    .iter()
                    .filter(|f| f.status == WorkFindingStatus::Open)
                    .nth(index)
            });
            let allowed = reader
                && review.is_some_and(|r| {
                    r.stage == "awaiting_decision"
                        && r.latest_check_status.as_deref() == Some("passed")
                        && r.candidate_commit.is_some()
                });
            view.checks.push(CheckboxBinding {
                id,
                visible: allowed && finding.is_some(),
                checked: finding.is_some_and(|f| self.verified_finding_ids.contains(&f.finding_id)),
                disabled: !enabled || pending || !allowed,
                label: finding.map(|f| format!("I independently verified {}", f.finding_id)),
                action: self
                    .task
                    .as_ref()
                    .zip(review)
                    .zip(finding)
                    .and_then(|((t, r), f)| {
                        Some(FilterAction::SetAgentFindingVerified {
                            task_id: t.task_id.clone(),
                            expected_revision: t.revision,
                            review_id: r.review_id.clone()?,
                            candidate_commit: r.candidate_commit.clone()?,
                            finding_id: f.finding_id.clone(),
                        })
                    }),
            });
        }
        for (id, linked) in [
            (
                "agents-workflow-reviewer",
                self.task
                    .as_ref()
                    .and_then(|t| t.workflow.as_ref())
                    .and_then(|w| w.reviewer_task_id.as_ref())
                    .filter(|id| self.task.as_ref().is_some_and(|task| task.task_id != **id)),
            ),
            (
                "agents-parent-task",
                review.and_then(|r| r.parent_task_id.as_ref()),
            ),
            (
                "agents-repair-task",
                review.and_then(|r| r.repair_task_id.as_ref()),
            ),
        ] {
            view.visibility
                .push(visible(id, reader && linked.is_some()));
            view.buttons.push(ButtonBinding {
                id,
                disabled: !enabled || pending || linked.is_none(),
                pressed: None,
                action: linked.map(|task_id| RowAction::OpenAgentTask {
                    task_id: task_id.clone(),
                }),
            });
        }
        view.inputs.extend([
            InputBinding {
                id: "agents-prompt",
                value: self.prompt.clone(),
                disabled: !enabled || !compose,
                max_bytes: MAX_WORK_PROMPT_BYTES,
                action: Some(FilterAction::SetAgentPrompt {}),
            },
            InputBinding {
                id: "agents-criteria",
                value: self.criteria.clone(),
                disabled: !enabled || !compose,
                max_bytes: MAX_WORK_CRITERIA_BYTES,
                action: Some(FilterAction::SetAgentCriteria {}),
            },
            InputBinding {
                id: "agents-review-note",
                value: self.review_note.clone(),
                disabled: !enabled || !reader,
                max_bytes: 2048,
                action: Some(FilterAction::SetAgentReviewNote {}),
            },
        ]);
        view.choices.extend([
            SelectBinding {
                id: "agents-task-kind",
                value: self
                    .task_kind_filter
                    .map_or("all", |kind| kind.value())
                    .into(),
                disabled: !enabled || pending,
                options: [
                    ("all", "All kinds"),
                    ("feature", "Features"),
                    ("defect", "Defects"),
                ]
                .into_iter()
                .map(|(value, label)| OptionView {
                    value: value.into(),
                    label: label.into(),
                })
                .collect(),
            },
            SelectBinding {
                id: "agents-task-scope",
                value: self.task_scope.value().into(),
                disabled: !enabled || pending,
                options: [
                    WorkListScope::Active,
                    WorkListScope::Attention,
                    WorkListScope::History,
                    WorkListScope::All,
                ]
                .into_iter()
                .map(|scope| OptionView {
                    value: scope.value().into(),
                    label: self.scope_counts.as_ref().map_or_else(
                        || scope.label().into(),
                        |counts| format!("{} ({})", scope.label(), counts.count(scope)),
                    ),
                })
                .collect(),
            },
            SelectBinding {
                id: "agents-project",
                value: self.project.clone(),
                disabled: !enabled || pending,
                options: self.catalog.as_ref().map_or_else(Vec::new, |c| {
                    c.projects
                        .iter()
                        .map(|p| OptionView {
                            value: p.alias.clone(),
                            label: p.label.clone(),
                        })
                        .collect()
                }),
            },
            SelectBinding {
                id: "agents-profile",
                value: self.profile.clone(),
                disabled: !enabled || pending,
                options: self.catalog.as_ref().map_or_else(Vec::new, |c| {
                    c.profiles
                        .iter()
                        .filter(|p| self.profile_selectable(p))
                        .map(|p| OptionView {
                            value: p.alias.clone(),
                            label: model_title(&p.label, &p.model),
                        })
                        .collect()
                }),
            },
            SelectBinding {
                id: "agents-mode",
                value: self.mode.map_or("", mode_value).into(),
                disabled: !enabled || pending,
                options: self.profile().map_or_else(Vec::new, |p| {
                    p.modes
                        .iter()
                        .map(|m| OptionView {
                            value: mode_value(*m).into(),
                            label: m.label().into(),
                        })
                        .collect()
                }),
            },
        ]);
        view.lists.push(ListBinding {
            id: "agents-tasks",
            context: Some(format!(
                "{}:{}:{}:{}",
                self.project,
                self.task_scope.value(),
                self.task_kind_filter.map_or("all", |kind| kind.value()),
                self.list_cursor.as_deref().unwrap_or("")
            )),
            empty_message: if self.warning {
                "Tasks unavailable. Refresh to recover the authoritative list."
            } else if pending {
                "Loading tasks…"
            } else if !self.list_loaded {
                "Tasks have not been loaded. Refresh to check this scope."
            } else if self.task_kind_filter == Some(WorkTaskKind::Defect) {
                "No defects in this scope."
            } else if self.task_kind_filter == Some(WorkTaskKind::Feature) {
                "No features in this scope."
            } else {
                match self.task_scope {
                    WorkListScope::Active => {
                        "No active assignments. Check Needs attention or History for earlier work."
                    }
                    WorkListScope::Attention => "Nothing needs attention.",
                    WorkListScope::History => "No completed or cancelled assignments.",
                    WorkListScope::All => "No assignments yet. Create your first assignment.",
                }
            }
            .into(),
            rows: self
                .tasks
                .iter()
                .map(|t| RowView {
                    id: t.task_id.clone(),
                    label: triage::task_title(t.title.as_deref(), &t.task_id),
                    glyph: if t.mode == WorkMode::Implement {
                        "↗"
                    } else {
                        "◇"
                    }
                    .into(),
                    icon: RowIcon::Symbol,
                    kind_label: if t.task_kind == WorkTaskKind::Defect {
                        "Defect"
                    } else {
                        "Coding task"
                    },
                    parent: None,
                    secondary: {
                        let retry = t
                            .retry_event
                            .as_ref()
                            .map_or_else(String::new, triage::retry_budget);
                        t.defect.as_ref().map_or(retry.clone(), |defect| {
                            format!(
                                "Defect · {}{}",
                                defect.severity.value(),
                                if retry.is_empty() {
                                    String::new()
                                } else {
                                    format!(" · {retry}")
                                }
                            )
                        })
                    },
                    depth: 0,
                    selected: self.list_selected.as_ref().or(self.selected.as_ref())
                        == Some(&t.task_id),
                    expanded: None,
                    action: RowAction::OpenAgentTask {
                        task_id: t.task_id.clone(),
                    },
                    toggle: None,
                    summary: Some(RowSummary {
                        badge: {
                            let mut badge = self.task_summary_badge(t);
                            if t.task_kind == WorkTaskKind::Defect {
                                badge.label = format!("Defect · {}", badge.label);
                            }
                            badge
                        },
                        tag: self
                            .catalog
                            .as_ref()
                            .and_then(|catalog| {
                                catalog
                                    .profiles
                                    .iter()
                                    .find(|profile| profile.alias == t.agent_profile)
                            })
                            .map_or_else(
                                || t.agent_profile.clone(),
                                |profile| profile.label.clone(),
                            ),
                        time: triage::task_time(t, self.now_ms),
                    }),
                })
                .collect(),
        });
        view.lists.push(ListBinding {
            id: "agents-filed-defects",
            context: self.selected.clone(),
            empty_message: "No defects filed from this workflow.".into(),
            rows: filed
                .iter()
                .map(|link| RowView {
                    id: link.task_id.clone(),
                    label: link.title.clone(),
                    glyph: "◇".into(),
                    icon: RowIcon::Symbol,
                    kind_label: "Defect",
                    parent: None,
                    secondary: format!("Defect · {}", link.severity.value()),
                    depth: 0,
                    selected: false,
                    expanded: None,
                    action: RowAction::OpenAgentTask {
                        task_id: link.task_id.clone(),
                    },
                    toggle: None,
                    summary: None,
                })
                .collect(),
        });
        let presence = self.catalog.as_ref().and_then(|c| c.mcp_presence.as_ref());
        let (presence_status, connections) = match presence {
            Some(McpPresence::Available { report }) => (
                if report.agents.is_empty() {
                    "No MCP clients configured."
                } else {
                    "Connection heartbeats observed."
                },
                report.agents.as_slice(),
            ),
            Some(McpPresence::Unavailable) => (
                "Unavailable — MCP connection observations could not be read.",
                &[][..],
            ),
            None if self.catalog.is_none() => ("Waiting for connection observations…", &[][..]),
            None => ("MCP connection presence is not enabled.", &[][..]),
        };
        view.texts.push(text("agents-mcp-status", presence_status));
        view.visibility
            .push(visible("agents-mcp-times", !connections.is_empty()));
        view.tables.push(TableBinding {
            id: "agents-mcp-connections",
            rows: connections
                .iter()
                .map(|a| Property {
                    label: a.label.clone(),
                    value: match a.state {
                        McpConnectionState::Online => "Online",
                        McpConnectionState::Stale => "Stale",
                        McpConnectionState::Never => "Never seen",
                    }
                    .into(),
                })
                .collect(),
        });
        view.tables.push(TableBinding {
            id: "agents-mcp-heartbeats",
            rows: connections
                .iter()
                .map(|a| Property {
                    label: a.label.clone(),
                    value: a
                        .last_seen_at
                        .clone()
                        .unwrap_or_else(|| "No heartbeat received".into()),
                })
                .collect(),
        });
        view.metric_cards.push(MetricCardsBinding {
            id: "agents-providers",
            empty_message: "No usage observations yet.".into(),
            cards: self
                .providers
                .iter()
                .skip(self.usage_page)
                .take(USAGE_PAGE)
                .map(|p| {
                    provider_card(
                        p,
                        self.selected_usage.as_ref() == Some(&p.alias),
                        self.now_ms,
                        self.pending_usage.is_some(),
                        &self.project,
                    )
                })
                .collect(),
        });
        let worker = self
            .catalog
            .as_ref()
            .map_or(WorkWorkerStatus::Unknown, |c| c.worker_status);
        view.badges.push(BadgeBinding {
            id: "agents-worker",
            badge: badge(
                match worker {
                    WorkWorkerStatus::Ready => "Worker ready",
                    WorkWorkerStatus::Offline => "Worker offline",
                    WorkWorkerStatus::Unknown => "Worker unknown",
                },
                match worker {
                    WorkWorkerStatus::Ready => BadgeTone::Success,
                    WorkWorkerStatus::Offline => BadgeTone::Warning,
                    _ => BadgeTone::Neutral,
                },
            ),
        });
        if let Some(t) = &self.task {
            view.badges.push(BadgeBinding {
                id: "agents-task-status",
                badge: task_badge(t.status),
            });
        }
        let plan = self.progress.iter().find(|e| {
            e.progress
                .as_ref()
                .is_some_and(|p| p.stage == WorkProgressStage::Plan)
        });
        let message = |event: &WorkLogEvent| {
            let p = event.progress.as_ref().expect("retained public report");
            TranscriptMessage {
                role: ChatRole::Assistant,
                content: p.summary.clone(),
                rendered_html: render_markdown(&p.summary),
                notice: Some(short_time(&event.created_at)),
            }
        };
        view.transcripts.push(TranscriptBinding {
            id: "agents-plan",
            conversation: 0,
            assistant_label: Some("Plan"),
            messages: plan.map_or_else(
                || {
                    vec![TranscriptMessage {
                        role: ChatRole::Assistant,
                        content: if self.task.as_ref().is_some_and(|t| t.status.is_processing()) {
                            "Waiting for the agent to publish its plan…"
                        } else {
                            "This attempt did not publish a plan."
                        }
                        .into(),
                        rendered_html: None,
                        notice: None,
                    }]
                },
                |e| vec![message(e)],
            ),
        });
        view.transcripts.push(TranscriptBinding {
            id: "agents-progress",
            conversation: 0,
            assistant_label: Some("Progress"),
            messages: self
                .progress
                .iter()
                .filter(|e| {
                    e.progress
                        .as_ref()
                        .is_some_and(|p| p.stage == WorkProgressStage::Progress)
                })
                .map(message)
                .collect(),
        });
        view.transcripts.push(TranscriptBinding {
            id: "agents-result",
            conversation: 0,
            assistant_label: Some("Agent result"),
            messages: if self.result_digest.is_some() {
                vec![TranscriptMessage {
                    role: ChatRole::Assistant,
                    content: self.result.clone(),
                    rendered_html: render_markdown(&self.result),
                    notice: None,
                }]
            } else {
                vec![]
            },
        });
        let external = self.task.as_ref().and_then(|t| t.external_result.as_ref());
        view.texts.push(text(
            "agents-external-result-summary",
            external.map_or_else(String::new, |r| {
                format!(
                    "Muse · {} · {}",
                    relative_time(&r.submitted_at, self.now_ms),
                    r.summary
                )
            }),
        ));
        view.transcripts.push(TranscriptBinding {
            id: "agents-external-result",
            conversation: 0,
            assistant_label: Some("Muse"),
            messages: external.map_or_else(Vec::new, |r| {
                vec![TranscriptMessage {
                    role: ChatRole::Assistant,
                    content: r.content.clone(),
                    rendered_html: render_markdown(&r.content),
                    notice: None,
                }]
            }),
        });
        self.project_workflow(view, compose, reader);
        self.project_delivery(view, active && work, reader, pending);
        self.project_stage_diagram(view, active && work && reader);
        self.project_triage(
            view,
            active && work && reader,
            active && work && !locked && !pending,
        );
        self.project_history(view, active && work && reader);
        self.project_retry_event(view, reader);
    }
}
