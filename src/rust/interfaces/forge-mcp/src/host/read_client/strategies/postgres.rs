//! Native PostgreSQL reads for Mission Control tasks, workflows, and events.

use crate::host::read_client::{ReadClient, ReadFuture, ReadRequest};
use crate::{
    DefectEscapeView, DoraMetricsView, EventView, McError, McResponse,
    TocAuthorizationGateDwellView, TocAuthorizationGateSummaryView, TocTelemetryView,
    TocWipAgingView, WorkView, WorkflowView,
};

const LOCKED_ACTIVE_WORK_STATES: &[&str] = &[
    "queued",
    "in_progress",
    "stage1_verify",
    "stage2_main",
    "stage3_rc",
    "stage4_qa",
];

pub(crate) struct PostgresReader {
    pg_dsn: Option<String>,
}

impl PostgresReader {
    pub(crate) fn new(pg_dsn: Option<String>) -> Self {
        Self { pg_dsn }
    }

    async fn pg(&self) -> Result<tokio_postgres::Client, McError> {
        let dsn = self.pg_dsn.as_deref().ok_or_else(|| McError::Unavailable {
            detail: "no Postgres DSN configured for reads".into(),
        })?;
        let failure = |error| McError::Unavailable {
            detail: format!("postgres connect: {error}"),
        };
        let config: tokio_postgres::Config = dsn.parse().map_err(failure)?;
        let (client, connection) = forge_postgres::open_native_session(&config)
            .await
            .map_err(failure)?;
        tokio::spawn(async move {
            let _ = connection.await;
        });
        Ok(client)
    }
}

impl ReadClient for PostgresReader {
    fn execute(&self, request: ReadRequest) -> ReadFuture<'_> {
        Box::pin(async move {
            match request {
                ReadRequest::Work { task_id } => {
                    let client = self.pg().await?;
                    let rows = client
                        .query(
                            "SELECT id::text, status, agent_profile, base_revision \
                         FROM forge_agent.coding_tasks WHERE id::text = $1",
                            &[&task_id],
                        )
                        .await
                        .map_err(|e| McError::Unavailable {
                            detail: format!("work_get: {e}"),
                        })?;
                    let row = rows.into_iter().next().ok_or(McError::NotFound {
                        what: format!("task {task_id}"),
                    })?;
                    Ok(McResponse::Work(WorkView {
                        task_id: row.get(0),
                        status: row.get(1),
                        agent_profile: row.get(2),
                        base_revision: row.get(3),
                    }))
                }
                ReadRequest::Workflow { workflow_id } => {
                    let client = self.pg().await?;
                    // External (muse-db) workflows carry an explicit phase.
                    let rows = client
                        .query(
                            "SELECT phase, enabled FROM forge_external_workflow.workflows \
                         WHERE workflow_id::text = $1",
                            &[&workflow_id],
                        )
                        .await
                        .unwrap_or_default();
                    if let Some(row) = rows.into_iter().next() {
                        return Ok(McResponse::Workflow(WorkflowView {
                            workflow_id,
                            phase: row.get(0),
                            enabled: row.get(1),
                        }));
                    }
                    // Native workflows: the phase column is authoritative
                    // (the snapshot JSONB carries no phase key).
                    let rows = client
                        .query(
                            "SELECT phase, enabled FROM forge_agent.coding_workflows \
                         WHERE workflow_id::text = $1",
                            &[&workflow_id],
                        )
                        .await
                        .map_err(|e| McError::Unavailable {
                            detail: format!("workflow_get: {e}"),
                        })?;
                    let row = rows.into_iter().next().ok_or(McError::NotFound {
                        what: format!("workflow {workflow_id}"),
                    })?;
                    Ok(McResponse::Workflow(WorkflowView {
                        workflow_id,
                        phase: row
                            .get::<_, Option<String>>(0)
                            .unwrap_or_else(|| "unknown".into()),
                        enabled: row.get(1),
                    }))
                }
                ReadRequest::Events { limit } => {
                    let client = self.pg().await?;
                    let rows = client
                        .query(
                            "SELECT sequence, event_kind, task_id::text \
                         FROM forge_agent.coding_events ORDER BY sequence DESC LIMIT $1",
                            &[&(limit as i64)],
                        )
                        .await
                        .map_err(|e| McError::Unavailable {
                            detail: format!("events_list: {e}"),
                        })?;
                    let events = rows
                        .iter()
                        .map(|row| EventView {
                            sequence: row.get::<_, i64>(0) as u64,
                            kind: row.get(1),
                            task_id: row.get(2),
                        })
                        .collect();
                    Ok(McResponse::Events(events))
                }
                ReadRequest::DoraMetrics(query) => {
                    query.validate().map_err(|detail| McError::InvalidArgs {
                        detail: detail.into(),
                    })?;
                    let mut client = self.pg().await?;
                    let tx = client
                        .build_transaction()
                        .read_only(true)
                        .start()
                        .await
                        .map_err(|e| McError::Unavailable {
                            detail: format!("dora_metrics tx: {e}"),
                        })?;
                    let outcome = async {
                        tx.execute(
                            "SELECT pg_catalog.set_config('forge.kernel_owner', $1, true), \
                                    pg_catalog.set_config('forge.kernel_boundary', $2, true)",
                            &[&query.owner_id, &query.visibility_boundary],
                        )
                        .await
                        .map_err(|e| McError::Unavailable {
                            detail: format!("dora_metrics rls: {e}"),
                        })?;
                        let rows = tx
                            .query(
                                "SELECT owner_id, project_alias, deployment_count, \
                                        active_span_days, deployment_frequency_per_day, \
                                        lead_time_seconds_avg, lead_time_seconds_p50, \
                                        failed_deployment_count, change_fail_percentage, \
                                        recovered_failure_count, \
                                        failed_deployment_recovery_seconds_avg, \
                                        failed_deployment_recovery_seconds_p50, \
                                        rework_deployment_count, \
                                        deployment_rework_rate_percentage \
                                   FROM forge_kernel.dora_metrics_v \
                                  WHERE owner_id = $1 AND project_alias = $2",
                                &[&query.owner_id, &query.project_alias],
                            )
                            .await
                            .map_err(|e| McError::Unavailable {
                                detail: format!("dora_metrics: {e}"),
                            })?;
                        let view = match rows.into_iter().next() {
                            Some(row) => DoraMetricsView {
                                owner_id: row.get(0),
                                project_alias: row.get(1),
                                deployment_count: row.get(2),
                                active_span_days: row.get(3),
                                deployment_frequency_per_day: row.get(4),
                                lead_time_seconds_avg: row.get(5),
                                lead_time_seconds_p50: row.get(6),
                                failed_deployment_count: row.get(7),
                                change_fail_percentage: row.get(8),
                                recovered_failure_count: row.get(9),
                                failed_deployment_recovery_seconds_avg: row.get(10),
                                failed_deployment_recovery_seconds_p50: row.get(11),
                                rework_deployment_count: row.get(12),
                                deployment_rework_rate_percentage: row.get(13),
                            },
                            None => DoraMetricsView::empty(query.owner_id, query.project_alias),
                        };
                        Ok(McResponse::DoraMetrics(view))
                    }
                    .await;
                    let _ = tx.rollback().await;
                    outcome
                }
                ReadRequest::TocTelemetry(query) => {
                    query.validate().map_err(|detail| McError::InvalidArgs {
                        detail: detail.into(),
                    })?;
                    let mut client = self.pg().await?;
                    let tx = client
                        .build_transaction()
                        .read_only(true)
                        .start()
                        .await
                        .map_err(|e| McError::Unavailable {
                            detail: format!("toc_telemetry tx: {e}"),
                        })?;
                    let outcome = async {
                        tx.execute(
                            "SELECT pg_catalog.set_config('forge.kernel_owner', $1, true), \
                                    pg_catalog.set_config('forge.kernel_boundary', $2, true)",
                            &[&query.owner_id, &query.visibility_boundary],
                        )
                        .await
                        .map_err(|e| McError::Unavailable {
                            detail: format!("toc_telemetry rls: {e}"),
                        })?;
                        let wip_rows = tx
                            .query(
                                "SELECT owner_id, project_alias, work_state, wip_count, \
                                        min_dwell_seconds, avg_dwell_seconds, max_dwell_seconds, \
                                        p95_dwell_seconds, \
                                        (EXTRACT(EPOCH FROM oldest_entered_at) * 1000.0)::bigint \
                                   FROM forge_kernel.toc_wip_aging_v \
                                  WHERE owner_id = $1 AND project_alias = $2 \
                                  ORDER BY work_state ASC",
                                &[&query.owner_id, &query.project_alias],
                            )
                            .await
                            .map_err(|e| McError::Unavailable {
                                detail: format!("toc_wip_aging: {e}"),
                            })?;
                        let mut wip_aging = Vec::with_capacity(wip_rows.len());
                        for row in wip_rows {
                            let work_state: String = row.get(2);
                            if !LOCKED_ACTIVE_WORK_STATES.contains(&work_state.as_str()) {
                                return Err(McError::Unavailable {
                                    detail: format!(
                                        "toc_wip_aging returned invalid work_state `{work_state}`"
                                    ),
                                });
                            }
                            wip_aging.push(TocWipAgingView {
                                owner_id: row.get(0),
                                project_alias: row.get(1),
                                work_state,
                                wip_count: row.get(3),
                                min_dwell_seconds: row.get(4),
                                avg_dwell_seconds: row.get(5),
                                max_dwell_seconds: row.get(6),
                                p95_dwell_seconds: row.get(7),
                                oldest_entered_at_unix_ms: row.get(8),
                            });
                        }

                        let summary_rows = tx
                            .query(
                                "SELECT owner_id, project_alias, total_gate_decisions, \
                                        open_gate_decisions, resolved_gate_decisions, \
                                        COALESCE(EXTRACT(EPOCH FROM total_wait_dwell)::double precision, 0.0::double precision), \
                                        avg_wait_dwell_seconds, max_wait_dwell_seconds, \
                                        p95_wait_dwell_seconds \
                                   FROM forge_kernel.toc_authorization_gate_summary_v \
                                  WHERE owner_id = $1 AND project_alias = $2",
                                &[&query.owner_id, &query.project_alias],
                            )
                            .await
                            .map_err(|e| McError::Unavailable {
                                detail: format!("toc_authorization_gate_summary: {e}"),
                            })?;
                        let authorization_gate_summary = match summary_rows.into_iter().next() {
                            Some(row) => TocAuthorizationGateSummaryView {
                                owner_id: row.get(0),
                                project_alias: row.get(1),
                                total_gate_decisions: row.get(2),
                                open_gate_decisions: row.get(3),
                                resolved_gate_decisions: row.get(4),
                                total_wait_dwell_seconds: row.get(5),
                                avg_wait_dwell_seconds: row.get(6),
                                max_wait_dwell_seconds: row.get(7),
                                p95_wait_dwell_seconds: row.get(8),
                            },
                            None => TocAuthorizationGateSummaryView::empty(
                                &query.owner_id,
                                &query.project_alias,
                            ),
                        };

                        let dwell_rows = tx
                            .query(
                                "SELECT decision_id::text, owner_id, project_alias, \
                                        work_item_id::text, transition, rule_id, policy_version, \
                                        (EXTRACT(EPOCH FROM blocked_at) * 1000.0)::bigint, \
                                        (EXTRACT(EPOCH FROM resolved_at) * 1000.0)::bigint, \
                                        is_open, wait_dwell_seconds \
                                   FROM forge_kernel.toc_authorization_gate_dwell_v \
                                  WHERE owner_id = $1 AND project_alias = $2 \
                                    AND ($3::boolean OR is_open) \
                                  ORDER BY blocked_at ASC, decision_id ASC",
                                &[
                                    &query.owner_id,
                                    &query.project_alias,
                                    &query.include_resolved_gates,
                                ],
                            )
                            .await
                            .map_err(|e| McError::Unavailable {
                                detail: format!("toc_authorization_gate_dwell: {e}"),
                            })?;
                        let authorization_gate_dwell = dwell_rows
                            .into_iter()
                            .map(|row| TocAuthorizationGateDwellView {
                                decision_id: row.get(0),
                                owner_id: row.get(1),
                                project_alias: row.get(2),
                                work_item_id: row.get(3),
                                transition: row.get(4),
                                rule_id: row.get(5),
                                policy_version: row.get(6),
                                blocked_at_unix_ms: row.get(7),
                                resolved_at_unix_ms: row.get(8),
                                is_open: row.get(9),
                                wait_dwell_seconds: row.get(10),
                            })
                            .collect();

                        let escape_rows = tx
                            .query(
                                "SELECT owner_id, project_alias, expected_catch_stage, \
                                        caught_at_stage, defect_code, defect_category, \
                                        defect_count, escaped_count \
                                   FROM forge_kernel.defect_escape_distribution_v \
                                  WHERE owner_id = $1 AND project_alias = $2 \
                                  ORDER BY expected_catch_stage ASC, caught_at_stage ASC, defect_code ASC",
                                &[&query.owner_id, &query.project_alias],
                            )
                            .await
                            .map_err(|e| McError::Unavailable {
                                detail: format!("defect_escape_distribution: {e}"),
                            })?;
                        let defect_escapes = escape_rows
                            .into_iter()
                            .map(|row| DefectEscapeView {
                                owner_id: row.get(0),
                                project_alias: row.get(1),
                                expected_catch_stage: row.get(2),
                                caught_at_stage: row.get(3),
                                defect_code: row.get(4),
                                defect_category: row.get(5),
                                defect_count: row.get(6),
                                escaped_count: row.get(7),
                            })
                            .collect();

                        Ok(McResponse::TocTelemetry(TocTelemetryView {
                            owner_id: query.owner_id,
                            project_alias: query.project_alias,
                            wip_aging,
                            authorization_gate_summary,
                            authorization_gate_dwell,
                            defect_escapes,
                        }))
                    }
                    .await;
                    let _ = tx.rollback().await;
                    outcome
                }
            }
        })
    }
}
