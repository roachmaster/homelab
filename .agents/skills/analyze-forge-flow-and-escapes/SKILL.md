---
name: analyze-forge-flow-and-escapes
description: Analyze Forge delivery flow, TOC gate-wait dwell, and defect escapes using the 0090 DORA-5/TOC telemetry views, DefectRca 5 questions, and 23-code taxonomy. Use for flow reviews, bottleneck diagnosis, escape rate audits, and stage-ratchet planning.
---

# Analyze Forge Flow and Escapes

Read [Forge Way](../forge-way/SKILL.md) and [Govern Forge SDLC](../govern-forge-sdlc/SKILL.md). Measure delivery health from append-only `stage_facts`, `transition_block_decisions`, and `defect_rcas` under RLS-scoped read-only views—never from anecdotes or manual spreadsheets.

## Query the 0090 DORA-5 and TOC contract views

Read telemetry through the existing CLI/MCP surfaces backed by migration `0090_sdlc_febok_kernel.sql` (`WITH (security_invoker = true)` and fail-closed `forge.kernel_owner` / `forge.kernel_boundary` RLS):

- **CLI**:
  - `forge-mcp-host dora-metrics --owner <OWNER> --project <PROJECT> [--boundary internal|external] [--dsn <DSN>] [--format json|text]`
  - `forge-mcp-host toc-telemetry --owner <OWNER> --project <PROJECT> [--boundary internal|external] [--open-only] [--dsn <DSN>] [--format json|text]`
- **MCP tools** (read-only):
  - `forge.dora_metrics` (and resource `forge://telemetry/dora/{owner_id}/{project_alias}`)
  - `forge.toc_telemetry` (and resource `forge://telemetry/toc/{owner_id}/{project_alias}`)

### DORA-5 metrics (`forge_kernel.dora_metrics_v`)

1. **Deployment frequency**: `deployment_frequency_per_day` (`deployment_count / active_span_days`), anchored on `stage_fact = 'deployed'`.
2. **Lead time for changes**: `lead_time_seconds_avg` and `lead_time_seconds_p50` (`deployed_at - COALESCE(merged_at, work_created_at, deployed_at)`).
3. **Change fail rate**: `change_fail_percentage` (`failed_deployment_count / deployment_count * 100`), counting deployments with a post-deploy `stage_failure` block decision or a `stage4_qa` / `production` `DefectRca`.
4. **Failed deployment recovery time**: `failed_deployment_recovery_seconds_avg` and `failed_deployment_recovery_seconds_p50` (`recovered_failure_count`, elapsed time from a failed deployment to the next healthy deployment).
5. **Deployment rework rate**: `deployment_rework_rate_percentage` (`rework_deployment_count / deployment_count * 100`), counting `defect`/`incident` work items or deployments linked to a `DefectRca`.

### Theory of Constraints (TOC) flow and gate-wait dwell

- **WIP aging (`forge_kernel.toc_wip_aging_v`)**: `wip_count`, `min/avg/max/p95_dwell_seconds`, and `oldest_entered_at` grouped strictly by non-terminal locked `WorkState` (`queued`, `in_progress`, `stage1_verify`, `stage2_main`, `stage3_rc`, `stage4_qa`). **`authorization_wait` is never a state.**
- **Authorization-gate dwell (`forge_kernel.toc_authorization_gate_dwell_v` and `toc_authorization_gate_summary_v`)**: Per-decision and aggregate wait intervals computed from `transition_block_decisions` where `block_kind = 'authorization_gate'` (`COALESCE(resolved_at, clock_timestamp()) - blocked_at`), reporting `total_gate_decisions`, `open_gate_decisions`, `resolved_gate_decisions`, and `total/avg/max/p95_wait_dwell_seconds`. Use `--open-only` (`include_resolved_gates: false`) to isolate live bottlenecks.

## Answer the five DefectRca questions and classify escapes

Every escaped defect (`caught_at_stage <> expected_catch_stage`) requires a persisted `DefectRca` (`forge_kernel.defect_rcas`) answering all five questions:

1. **What failed?** (`what_failed`, linked `work_item_id` / `defect_id`, `candidate_tree_sha`, and Stage-4 `transition_block_decision_id` when applicable).
2. **Where was it introduced and how was it discovered?** (`introduced_in`, `discovery_source`).
3. **Where was it caught vs. where should it have been caught?** (`caught_at_stage` vs. `expected_catch_stage` in `stage1_verify`, `stage2_main`, `stage3_rc`, `stage4_qa`, `governance`, `production`).
4. **Why did it escape?** (`defect_codes` from the closed 23-code taxonomy + `escape_root_cause`).
5. **What stage ratchet prevents recurrence?** (`stage_ratchet_test` added at `expected_catch_stage` or earlier).

### Closed 23-code FEBOK defect taxonomy (`forge_kernel.defect_taxonomy`)

| Category | Codes and meanings |
| --- | --- |
| `REQ` | `REQ-01` Ambiguous requirement; `REQ-02` Missing invariant or criterion; `REQ-03` Contradictory requirement; `REQ-04` Missing failure behavior; `REQ-05` Requirement drift |
| `CMP` | `CMP-01` Incomplete comprehension; `CMP-02` Misread contract or invariant; `CMP-03` Unverified assumption |
| `PLN` | `PLN-01` Incomplete plan decomposition; `PLN-02` Unplanned rollout conflict |
| `IMP` | `IMP-01` Implementation logic defect; `IMP-02` Boundary or contract violation; `IMP-03` Incomplete resilience handling |
| `TST` | `TST-01` Missing unit/component test; `TST-02` Non-discriminating assertion; `TST-03` Missing fail-closed test; `TST-04` Missing ratchet or saga test |
| `INT` | `INT-01` Integration mismatch |
| `CFG` | `CFG-01` Configuration or ACL defect |
| `ENV` | `ENV-01` Environment or fixture drift |
| `GOV` | `GOV-01` Gate or authority bypass; `GOV-02` Fence or custody violation; `GOV-03` State and stage-fact conflation |

## Turn telemetry into ratchets

- Inspect `forge_kernel.defect_escape_distribution_v` (`defect_escapes` in `toc-telemetry`) to find the highest-frequency `(expected_catch_stage, caught_at_stage, defect_code)` clusters.
- Pair escape clusters with [Diagnosing Bugs](../diagnosing-bugs/SKILL.md) and [Replicate Incidents as Sagas](../replicate-incidents-as-sagas/SKILL.md) so every lived escape becomes an automated regression at its `expected_catch_stage`.
- Target the active TOC constraint first (the state with highest `p95_dwell_seconds` or open `authorization_gate` queue) rather than optimizing non-bottleneck stages.
