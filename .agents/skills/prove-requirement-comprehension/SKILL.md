---
name: prove-requirement-comprehension
description: Prove pre-edit comprehension by authoring and cross-checking a comprehension_manifest before editing production source. Use after claiming a slice or before modifying code to verify inspected contracts, production entrypoints, invariants, scope exclusions, and staged evidence.
---

# Prove Requirement Comprehension

Read [Forge Way](../forge-way/SKILL.md), [AGENTS.md](../../../AGENTS.md), and [Author Forge Requirements](../author-forge-requirements/SKILL.md). Before editing production source on a claimed slice, prove that you read the real contracts, entrypoints, consumers, and invariants—never code from guesswork.

## Build the pre-edit comprehension_manifest

Inspect the base revision, existing modules, migrations, registrars, and affected callers. Then author the `comprehension_manifest` artifact (JSON or YAML) containing all six required Stage-1 fields validated by `forge-repo validate-comprehension <PATH> [--contract <PATH>] [--format json|text]`:

| Field | Comprehension proof |
| --- | --- |
| `requirement_ids` | Every `RequirementContract.id` covered by this slice (cross-checked against the contract). |
| `interpreted_behavior` | Concrete restatement of observable behavior, boundary rules, and failure paths derived from the contract and inspected code. |
| `production_entrypoints_wired` | Every real production binary, registrar, bridge route, CLI subcommand, or MCP tool wired by this slice (must cover every `production_entrypoints` entry in the linked `RequirementContract`). |
| `invariants_preserved` | Specific typed-boundary, RLS, lifecycle, fail-closed, and dependency invariants that remain true after the edit. |
| `out_of_scope_confirmed` | Explicit exclusions, untouched tables/migrations/services, and non-goals confirmed out of fence. |
| `planned_evidence_by_stage` | Exact verification planned per SDLC stage (Stage 1 unit + in-memory component + guards; Stage 2 disposable PG16 + embedded NATS where applicable; Stage 3 RC smoke; Stage 4 live QA). |

When persisting into `forge_kernel.comprehension_manifests` / `forge_kernel.artifacts` (migration `0090_sdlc_febok_kernel.sql`), bind `work_item_id`, `contract_id`, `manifest_version`, 40-hex `base_commit_oid`, optional `base_tree_sha`, `inspected_files`, `observed_contracts`, `affected_consumers`, `invariants_and_risks`, `verified_assumptions`, `open_questions`, 64-hex `manifest_digest`, and `authored_by`.

## Handle contradictions and spec gaps fail-closed

- Do not leave unverified assumptions hidden in prose or invent undocumented defaults.
- If a requirement contradicts existing invariants, omits a failure continuation, or leaves a policy undefined, emit `work.comprehension.spec_gap@1` with the exact conflicting contract IDs and inspected files instead of guessing.
- Defects caused by skipped inspection, misread schema/contracts, or open assumptions map to `CMP-01`, `CMP-02`, and `CMP-03` in [Analyze Forge Flow and Escapes](../analyze-forge-flow-and-escapes/SKILL.md).

## Validate before the first production edit

1. Cross-check the manifest against the contract:
   `forge-repo validate-comprehension <MANIFEST_PATH> --contract <CONTRACT_PATH> --format json`.
2. Confirm `valid: true`, every contract `id` is referenced in `requirement_ids`, every contract `production_entrypoints` item is wired in `production_entrypoints_wired`, and zero placeholder values remain.
3. Verify the execution path end to end with [Trace Forge Command](../trace-forge-command/SKILL.md) and confirm package boundaries with [Design Package Boundaries](../design-package-boundaries/SKILL.md) before modifying source.
4. Keep the manifest aligned if scope legitimately changes; re-validate before producing final [Verification Before Completion](../verification-before-completion/SKILL.md) evidence.
