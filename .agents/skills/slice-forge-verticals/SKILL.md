---
name: slice-forge-verticals
description: Decompose Forge features and packets into bounded vertical slices aligned with the locked 7-state WorkState queue, touched_files fences, and stage-fact-keyed DAG dependencies. Use when planning multi-slice delivery, structuring queue intake, or reviewing slice boundaries.
---

# Slice Forge Verticals

Read [Forge Way](../forge-way/SKILL.md), [Design Package Boundaries](../design-package-boundaries/SKILL.md), and [Author Forge Requirements](../author-forge-requirements/SKILL.md). Deliver capability in bounded vertical slices that reach a real production entrypoint with executable evidence—never horizontal "plumbing-only" fragments with unreachable registrars or unexercised stubs.

## Vertical slice rules

- **End-to-end thinness**: Each slice owns a cohesive behavior from contract and port through production adapter, registrar wiring, and tests so `forge-repo boot-check` and `forge-repo check-reachability` stay green at every merge.
- **No speculative layers or orphan services**: Wire through existing binaries, bridges, CLI subcommands, and MCP hosts unless a new service is explicitly authorized in requirements.
- **Explicit `touched_files` fence**: Declare the bounded file set owned by the slice. Overlapping `touched_files` against active unmerged work items automatically generate `'merged'` dependency edges in `forge_kernel.work_dependencies` so concurrent workers do not collide.
- **Schema and migration discipline**: Respect reserved migration numbers and check whether existing tables/views already satisfy the requirement before proposing DDL.

## Respect the locked 7-state WorkState and DAG model

Queue items admitted through `work.backlog.enqueue@1` or `drive.packet.settle@1` follow the locked 7-state `WorkState` enum from migrations `0090_sdlc_febok_kernel.sql` and `0091_work_queue_claiming.sql`:

`queued` → `in_progress` → `stage1_verify` → `stage2_main` → `stage3_rc` → `stage4_qa` → `done`

Apply these invariants when slicing and ordering work:

1. **Key dependencies on stage facts, never `done`**: Every edge in `forge_kernel.work_dependencies` specifies `required_stage_fact` (default `'merged'`, or `'main_embedded_passed'`, `'rc_passed'`, `'deployed'`, `'qa_passed'`). Downstream slices unlock as soon as the upstream `candidate_tree_sha` earns its required append-only fact—never wait on `work_state = 'done'` unless `qa_passed` is genuinely required.
2. **Keep the DAG acyclic**: `work_dependencies` rejects self-edges and cycles at admission; split bidirectional coupling into a shared contract slice first, then parallel consumer slices.
3. **Never model waits as states (GOV-03)**: `authorization_wait` is **not** a `WorkState`. Human or policy approvals live in `forge_kernel.transition_block_decisions` (`block_kind = 'authorization_gate'`), leaving unrelated ready slices free to claim and progress.
4. **Prevent starvation mechanically**: Set honest `base_rank` and `required_capability` values; virtual-round aging (`dynamic_rank = base_rank - floor((current_claim_seq - enqueued_at_claim_seq) / 3)`) and `FOR UPDATE SKIP LOCKED` guarantee fair agent-agnostic claiming.
5. **Preserve atomic terminal closure**: Only `done` carries `terminal_outcome` (`completed` or `cancelled`) paired with `settled_at`. Completed closure requires `stage4_qa` plus both `deployed` and `qa_passed`.

## Review a slice plan before execution

- Confirm each slice has a `RequirementContract` header and a clear `comprehension_manifest` target.
- Check that no slice breaks `check-deps`, `check-reachability`, `check-credential-parity`, or `boot-check`.
- Flag missing dependency edges or rollout ordering conflicts early (planning escapes classify under `PLN-01` and `PLN-02`).
- Take each ready slice through [Feature to Main](../feature-to-main/SKILL.md) and govern its promotion through [Govern Forge SDLC](../govern-forge-sdlc/SKILL.md).
