---
name: author-forge-requirements
description: Author and validate a Forge RequirementContract before design or implementation. Use when defining new capabilities, capturing actor/invariants/failure modes/scenario obligations, or checking a requirement header with forge-repo validate-requirement.
---

# Author Forge Requirements

Read [Forge Way](../forge-way/SKILL.md) and the [four-stage SDLC](../../../AGENTS.md#2-four-stage-sdlc). Express the behavioral contract as structured data before allocating design or implementation effort. Do not invent behavior when source, schema, or briefs leave an obligation undecided; record the gap explicitly instead.

## Author the RequirementContract header

Every non-trivial Forge slice starts with a `RequirementContract` header (YAML, JSON, or Markdown YAML frontmatter) validated at Stage 1 by `forge-repo validate-requirement <PATH> [--format json|text]`.

Include all eight required header fields with concrete, non-placeholder values:

| Field | Contract requirement |
| --- | --- |
| `id` | Stable requirement identifier (1..=128 bytes, e.g. `REQ-Q24-01`). |
| `version` | Positive integer or semantic version string matching the active revision. |
| `statement` | Single unambiguous behavioral statement naming what the system must do. |
| `touched_compartments` | Non-empty list of affected crates, modules, schemas, or deployment compartments. |
| `production_entrypoints` | Non-empty list of real production entrypoints (binary, bridge route, registrar, CLI subcommand, or MCP tool) that execute the behavior. |
| `invariants` | Non-empty list of safety, boundary, typing, RLS, or ordering invariants that must hold on every path. |
| `failure_behavior` | Concrete rejection, rollback, continuation, or fail-closed behavior when preconditions or dependencies fail. |
| `scenario_obligations` | Observable happy-path and negative/fail-closed scenarios mapped to their verification stage (`unit`, `component`, `stage2`, `stage3`, `stage4`). |

Reject placeholder tokens (`todo`, `tbd`, `fixme`, `placeholder`, `none`, `n/a`, `...`, `???`) and duplicate keys in YAML/JSON. Never treat a prose summary without `production_entrypoints` and `scenario_obligations` as an approved contract.

## Capture full kernel persistence fields

When persisting a contract in `forge_kernel.requirement_contracts` (migration `0090_sdlc_febok_kernel.sql`), record the full specification tuple alongside the Stage-1 header:

- **Actor and capability**: `actor`, `capability`, `contract_version`, and `work_item_id`.
- **Behavioral boundary**: `preconditions`, `inputs`, `outputs`, `invariants`, `limits`, `failure_modes`, `acceptance_criteria`, and `non_goals`.
- **Honest gaps and provenance**: `gaps_and_ambiguities`, 64-hex `spec_digest`, optional `artifact_sha256`, `authored_by`, and paired `approved_by` / `approved_at` when approved.

## Keep requirements honest across the SDLC

- Trace existing requirements, migrations, and source before writing new obligations. Flag contradictions or undefined policies rather than resolving them silently.
- Keep scope exclusions explicit in `non_goals` so downstream slicing and comprehension manifests can confirm what must stay untouched.
- Never rewrite an approved requirement to excuse an implementation or test defect (classify requirement flaws honestly under `REQ-01` through `REQ-05` in [Analyze Forge Flow and Escapes](../analyze-forge-flow-and-escapes/SKILL.md)).

## Validate and hand off

1. Run `forge-repo validate-requirement <PATH> --format json` and confirm `valid: true` with zero field errors.
2. Hand the validated contract to [Prove Requirement Comprehension](../prove-requirement-comprehension/SKILL.md) before editing production source, and to [Slice Forge Verticals](../slice-forge-verticals/SKILL.md) when decomposing multi-slice delivery.
3. Carry the contract's `scenario_obligations` directly into [Feature to Main](../feature-to-main/SKILL.md) and [Write Forge BDD Tests](../write-forge-bdd-tests/SKILL.md).
