---
name: scout-forge-slice
description: Perform a read-only HEAD scout probe across Forge Rust sub-workspaces and SQL migrations before dispatching a write slice or opening a write fence. Use when planning, scoping, fencing, or splitting a Forge work slice, verifying assumed call sites, tracing 2-hop upstream and downstream AST impacts with forge-repo rust-ast, auditing SQL SECURITY DEFINER and GRANT boundaries, or diagnosing repeated BLOCKED runs.
---

# Scout Forge Slice

Read [The Forge Way](../forge-way/SKILL.md), [Slice Forge Verticals](../slice-forge-verticals/SKILL.md), and [Prove Requirement Comprehension](../prove-requirement-comprehension/SKILL.md). Run a strictly read-only `HEAD` probe across Forge's Rust sub-workspaces and SQL migrations to generate a verified `must_edit` and `review_only` file fence, classify the fence archetype, and detect disjoint blast-radius splits before any write worker is dispatched.

## Requirement

**Mandatory (Leonardo, 2026-12-14): every agent run executes this scout before editing, to find the files related to its updates.** No write fence opens and no implementation worker is dispatched until the scout manifest (Step 5) is produced for the slice's seeds at the pinned base; the brief carries the manifest, and the run's results file records it. A slice briefed without a scout pass is incomplete.

## When to Use

- Before opening a write fence or dispatching an implementation worker on any non-trivial Forge slice
- When building the pre-edit `comprehension_manifest` to prove real `production_entrypoints_wired` and `affected_consumers`
- After a `BLOCKED` implementation run reveals missing files, unexpected callers, role/GRANT barriers, or sealed envelope mismatches
- When deciding whether a proposed work packet stays one slice or splits into serial `a`/`b` slices

## Prerequisites and Live Tool Surface

Forge is Python-free and partitioned into independent Rust workspace roots under `src/rust/*` (no umbrella `src/rust/Cargo.toml`). Use the native Rust repository tools:

- **AST extraction:** `forge-repo rust-ast --root . --format json > /tmp/scout_ast_<short_sha>.json` (~55s cold across ~2,900 files / ~25 MB JSON; always cache per `HEAD` commit SHA under `/tmp` so multi-seed probes at the same revision reuse it in milliseconds)
- **Dependency, reachability, and comprehension guards:** `forge-repo check-deps`, `forge-repo check-reachability`, `forge-repo boot-check`, and `forge-repo validate-comprehension`
- **Crate metadata:** Run `cargo metadata --no-deps --format-version 1` per affected workspace root (`src/rust/runtime`, `src/rust/ci`, `src/rust/kernel`, `src/rust/ide`, `src/rust/ui`, `src/rust/applications`, etc.), never from a non-existent umbrella root

Keep every scout probe strictly read-only. Write temporary artifacts only under `/tmp`.

## Steps

### 1. Anchor `HEAD` and Load Cached AST + Crate Edges

1. Record `git rev-parse --short HEAD` and check whether `HEAD` has advanced past the packet's requested base (for example, verify if draft migrations or prerequisite PRs already landed on `main`).
2. Generate or reuse `/tmp/scout_ast_<sha>.json` via `forge-repo rust-ast --root . --format json`.
3. Query `cargo metadata --no-deps --format-version 1` in each target workspace root and run `forge-repo check-deps` to record existing crate edges and forbidden directions (pure domain and verifier crates must not gain edges to `forge-postgres`; inward ports stay consumer-owned).

### 2. Trace 2-Hop Upstream and Downstream Lists per Seed Symbol

For every seed symbol, trait method, or struct named in the work proposal:

1. **Upstream (1 hop):** List crate dependencies, port traits, transaction types, and imported contracts the seed reads or calls. Flag any inward-edge constraint requiring a consumer-owned port rather than a new crate edge.
2. **Downstream (1 hop) with Prod-vs-Test Separation:** Extract direct callers, trait implementations, and struct constructors, strictly separating production paths from test-only paths (`tests/` directories, `*/tests.rs`, `*_test.rs`, and `#[cfg(test)]` modules). Cross-check with `forge-repo check-reachability`: zero production callers (`downstream_1hop_prod: []`) means an assumed hook is a dead or separate path and must be refuted before fencing.
3. **Trait-Object and Port Indirection Pass:** When a seed sits behind a port trait (`self.store.*`, `Arc<dyn Port>`), AST symbol matching stops at the trait method. Scan `impl <Trait> for <Adapter>` blocks and registrar/strategy wiring under `boot/*`, `registration.rs`, and `manager/strategies/*` to trace from the domain caller to the concrete DAO or service implementation.
4. **Downstream (2-hop Composition Roots):** Locate runtime assembly roots (`boot/*_composition.rs`, `boot/assembly.rs`, `service/boot/registration.rs`, supervisor `engine.rs` run loops) that instantiate, wire, or forward channels/recorders for the 1-hop nodes.
5. **Serde / Spool Envelope Sealing Pass:** For any struct crossing process, NATS, or on-disk spool boundaries, scan attributes for `#[serde(deny_unknown_fields)]`, `tag`, and `flatten`. A sealed consumer envelope turns additive producer fields into runtime rejections unless both sides or the projection boundary are fenced intentionally.

### 3. Run the Non-AST SQL Privilege and Predicate Probe

Rust AST traversal cannot see SQL string literals or PostgreSQL role boundaries. Whenever a seed touches `forge-postgres`, `sql/migrations/*.sql`, `sql/apply.sql`, or `sql/management/verify.sql`:

1. **String-Literal Cross-Reference:** Extract SQL function and table names from relevant `sql/migrations/*.sql` files and search Rust string literals across `dao/*` and `tests/*` to find Rust-to-SQL call sites invisible to `rust-ast`.
2. **Schema, `GRANT`, and `SECURITY DEFINER` Audit:** Record the owning schema (`forge_kernel`, `forge_agent`, `forge_workspace_supervisor_api`, etc.), explicit `GRANT` recipients, `REVOKE ALL FROM PUBLIC` statements, and `SECURITY DEFINER` wrappers. Verify how isolated runtime roles (`forge_coding_worker`, `forge_ci_verifier`, etc.) access lease-bound tables when they hold zero direct table grants.
3. **Function-Body Discriminator Inspection:** Read the full SQL bodies of `SECURITY DEFINER` and admission functions—not just their signatures—to verify state predicates, `RAISE EXCEPTION` guards, and admitted kind/state enums established by earlier migrations.
4. **Companion Rollout Files:** Include `sql/apply.sql`, `sql/management/verify.sql`, and rollout test suites (`schema_rollout.rs`, policy integration tests) in `must_edit` whenever a migration is added or modified.

### 4. Classify Files, Archetype, and Automatic Serial Split

1. Partition touched files per seed into:
   - `must_edit`: signature, struct field, port adapter, SQL migration/apply/verify, composition root, or mandatory rollout test updates (`touched_files` fence).
   - `review_only`: untouched contracts, upstream invariants, or refuted assumed hooks explicitly excluded by guardrails (`out_of_scope_confirmed`).
2. Assign one **Fence Archetype**:
   - `leaf`: single subsystem, exact-file fence, `net_new_edges == 0`, no schema migration.
   - `shared-contract`: cross-crate struct/port update + scout-verified adapters and composition roots, `net_new_edges == 0` (consumer-owned port).
   - `crate-extraction`: explicit `Cargo.toml` edge-delta budget verified against `forge-repo check-deps`.
3. **Deterministic Disjoint-Cluster Split Rule:** Compute `overlap_files` across the `must_edit` sets of distinct functional items in the packet. If two items have `overlap_files == []` (even when touching different modules of the same crate, such as `forge-postgres/src/dao/*` vs `forge-postgres/src/boot/publication_composition.rs`) and span distinct runtime loops, split them into serial `a`/`b` slices keyed on `required_stage_fact = 'merged'` rather than welding both blast radii into one widened fence.

### 5. Emit the Scout Manifest

Return a single compact YAML manifest (under 140 lines) using this schema so the dispatcher, comprehension check, or architect consult can stamp the exact fence directly:

```yaml
meta:
  base_requested: "<sha>"
  base_actual: "<sha>"
  ast_cache: "/tmp/scout_ast_<sha>.json"
  dep_guard: "forge-repo check-deps / check-reachability"
  net_new_edges: 0
seeds:
  <seed_id>:
    symbol: "<path::Symbol>"
    def: "<file:line>"
    upstream: ["<crate/type/port constraints>"]
    downstream_1hop_prod: ["<file:line — caller or trait impl>"]
    downstream_1hop_test: ["<file:line>"]
    downstream_2hop_roots: ["<file:line — boot/supervisor root>"]
    envelope_seals: ["<file:line — deny_unknown_fields or none>"]
    verdict: "<confirmed | refuted-dead-prod-path>"
sql_boundaries:
  migrations_checked: ["<00XX_name.sql>"]
  role_visibility: ["<isolated_role -> SECURITY DEFINER entrypoint>"]
  body_predicates: ["<exact state/kind discriminator verified in SQL body>"]
fence_plan:
  archetype: "<leaf | shared-contract | crate-extraction>"
  overlap_files: []
  recommended_split: "<none | serial: slice-a then slice-b>"
  slices:
    - id: "<slice-id>"
      must_edit: ["<exact repo-relative paths>"]
      review_only: ["<exact repo-relative paths>"]
      tier1_checks: ["cargo nextest ...", "forge-repo check-deps", "forge-repo check-reachability"]
```

## Gotchas

- **Test callers masquerading as live hooks:** A symbol with four green integration tests and `downstream_1hop_prod: []` is a dead production hook. Always separate test callers from production reachability before fencing.
- **55-second cold AST runs:** Never re-run `forge-repo rust-ast` per seed. Generate `/tmp/scout_ast_<sha>.json` once per `HEAD` SHA and query the cached JSON for all seeds.
- **Stale Python or umbrella assumptions:** Never invoke `scripts/check_dependencies.py`, `cargo run -p forge-ide -- ast-graph`, or root `src/rust/Cargo.toml`; use `forge-repo rust-ast`, `forge-repo check-deps`, `forge-repo check-reachability`, and per-workspace `cargo metadata`.
- **SQL rollouts require manifest wiring:** Adding or editing `sql/migrations/00XX_*.sql` without fencing `sql/apply.sql` and `sql/management/verify.sql` will halt inside a fail-closed write fence.
