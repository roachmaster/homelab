# Q21 Results — Stage-1 Entrypoint Reachability, Credential Parity & Comprehension Validator

- **Branch:** `feature/agy`
- **Base revision (`origin/main`):** `670cc7ace` (`Merge pull request #218 from roachmaster/feature/muse`)
- **Substantive commits:**
  - `4da802036` — `Q21: add Stage-1 boot-check reachability guard and policy schema`
  - `974eadfda` — `Q21: add bidirectional systemd LoadCredential parity guard and align runner units`
  - Commit 3 (this commit) — `Q21: add RequirementContract and comprehension validators, CLI/CI wiring, component tests, and Q21_RESULTS.md`
- **Governing spec:** `SDLC_CONTRACTS_AND_FEBOK_SPEC.md` (§3 Stage-1 row, §4.1–4.2, HIST-20261211-01, HIST-20261211-03)

## 1. Delivered Capabilities

1. **Stage-1 `boot-check.yaml` Reachability Guard (`forge-repo check-reachability` / `make check-reachability`)**
   - Implemented in `src/rust/authoring/forge-repo-tools/src/check_reachability/` (`mod.rs`, `ast_scan.rs`, `visitor.rs`, `graph.rs`, `policy.rs`) with strict schema & policy extensions in `resources/boot-check.schema.yaml` and `resources/boot-check.yaml`.
   - Strips `#[cfg(test)]` and `feature = "test-doubles"` items/expressions using `syn` AST traversal and computes reachability rooted at production binary entrypoints.
   - Fails closed when:
     - any dispatch destination declared in `src/rust/contracts/*.yaml` or Helm charts (`Forge-Destination:`) has no non-test production caller/handler (HIST-20261211-03),
     - any JetStream durable consumer declared in `forge-jetstream-streams.yaml` or `nats-server.conf` has no non-test production puller (HIST-20261211-03),
     - any production `PreparedGroup::new` or `Bridge::new`/`CoreBridge::new` registrar is never booted from a production binary composition root (HIST-20261211-01), or
     - a `required_production_entrypoints` ratchet is missing or a `deferred_consumers`/`deferred_registrars` entry becomes stale.
   - Wired into `Makefile` (`check-reachability`, `ci`) and `.github/workflows/rust.yml` (`pr-fast-gate`), verified by `tests/cicd_audit.rs`.

2. **Bidirectional Credential Parity Guard (`forge-repo check-credential-parity` / `make check-credential-parity`)**
   - Implemented in `src/rust/authoring/forge-repo-tools/src/check_credential_parity/` (`mod.rs`, `ast_scan.rs`).
   - Enforces both directions between non-`#[cfg(test)]` `CREDENTIALS_DIRECTORY` credential loaders in production Rust binaries (`forge-runner.rs` and all service binaries) and `LoadCredential=` / `LoadCredentialEncrypted=` declarations in `src/resources/deploy/mission-control/**/*.service`:
     - **Code → Unit:** rejects any non-optional-drop-in code-loaded credential missing a `LoadCredential=` entry (prevents HIST-20261211-03 `coding-worker.token` 403).
     - **Unit → Code:** rejects any declared `LoadCredential=` never loaded by the unit's `ExecStart=` binary, duplicate declarations, and forbidden unbound `mac-node-artifact-fetch.token`.
   - Fixed real drift caught by the new guard in the in-fence deploy files:
     - Added missing `LoadCredential=branch-guardian.token:/etc/homelab-forge/agent-runner/branch-guardian.token` to `forge-agent-runner.service` and `forge-agent-runner-dispatch.service`, and added `ensure_disjoint_token "$secrets/branch-guardian.token" ...` to `setup-runner.sh`.
     - Removed dead legacy `LoadCredential=forge.token:/etc/homelab-forge/web/llama.token` from `forge-agent-runner.service`.
   - Wired into `Makefile` (`check-credential-parity`, `ci`) and `.github/workflows/rust.yml` (`pr-fast-gate`), verified by `tests/cicd_audit.rs`.

3. **`RequirementContract` & `comprehension_manifest` Structural Validators (`forge-repo validate-requirement` / `forge-repo validate-comprehension`)**
   - Implemented in `src/rust/authoring/forge-repo-tools/src/contract_validators.rs` (unit tests in `contract_validators_test.rs`), strict JSON duplicate-key parsing in `src/yaml_io.rs` (`load_json_strict`), and CLI subcommands in `src/bin/forge-repo/stage1_guards_subcmd.rs`.
   - Enforces all required structural fields with deterministic field-level error codes (`missing_field`, `invalid_type`, `empty_value`, `invalid_id`, `invalid_version`, `placeholder_value`, `test_only_entrypoint`, `duplicate_entry`, `unknown_stage`, `missing_stage1_evidence`, `missing_contract_id`, `missing_contract_entrypoint`):
     - `RequirementContract`: `id`, `version`, `statement`, `touched_compartments`, `production_entrypoints`, `invariants`, `failure_behavior`, `scenario_obligations`.
     - `comprehension_manifest`: `requirement_ids`, `interpreted_behavior`, `production_entrypoints_wired`, `invariants_preserved`, `out_of_scope_confirmed`, `planned_evidence_by_stage` (plus optional `--contract` cross-check).

4. **Production-Boot Component Evidence Over In-Memory Doubles**
   - Implemented in `src/rust/authoring/forge-repo-tools/tests/stage1_guards_component.rs`, booting `RepoToolsService` via `register_repo_tools_with` → `Registry::register` → `freeze` → `into_factories` → `into_singleton` → `acquire` over `FixtureFs` + `NoopProc` (zero DB, zero NATS, zero subprocess spawns for the guards).
   - Proves failure on HIST-20261211-01 (unwired `QuarantinePrecheck` `PreparedGroup` & `Bridge` registrars), HIST-20261211-03 (test-only DLQ destinations/consumer and missing `coding-worker.token` / dead `forge.token` / duplicate & forbidden fetch token), stale deferrals & missing required entrypoints, invalid/valid contract & manifest documents (via service and CLI), and green execution on the real repository.

## 2. Static Guard Outputs (Current Tree)

```text
$ make check-reachability
Reachability guard: 0 error(s) (1658 files scanned, 64 production binaries, 1562 reachable files, 27 destinations, 30 consumers, 122 registrars, 30 deferred)

$ make check-credential-parity
Credential parity guard: 0 error(s) (1658 Rust files scanned, 12 systemd units scanned, 10 Forge service units checked)

$ make check-process-exec
Process-exec guard: 0 error(s) (2471 files scanned, 7 allowlisted sites across 6 files)

$ forge-repo check-core-layers /workspace/homelab/src/rust
Core layer check: 0 error(s)

$ forge-repo check-deps /workspace/homelab/src/rust
PASS: 31 workspace packages satisfy the direct dependency policy and acyclic package graph
PASS: 29 in-memory negative architecture fixtures rejected
PASS: 40 independently resolved consumer profiles
PASS: UI, Portal and Studio have zero WASM expansion; playtest adds the engine and digest verifier
PASS: node-only terminal omits native disk and process capabilities
```

Additional static hygiene checks:
- `rustfmt --edition 2021 --check` on all 16 touched/new Rust files: **PASS** (0 diffs).
- `forge-repo check-imports --strict /workspace/homelab/src/rust`: **0 errors and 0 warnings** in `authoring/forge-repo-tools`.
- `forge-repo rust-ast /workspace/homelab/src/rust --max-lines 999`: **0 `forge-repo-tools` files** over the 999-line limit (largest new file: `contract_validators.rs` at 799 lines).
- `cargo clippy --manifest-path src/rust/authoring/forge-repo-tools/Cargo.toml --offline --locked --all-targets -- -D warnings -A clippy::type_complexity`: **PASS** (0 warnings across all Q21 code; pre-existing `clippy::type_complexity` in untouched `src/ast_graph/finalize.rs:18` left out of scope).
- `git diff --check`: **PASS** (0 whitespace errors).

## 3. Test Suite Results (`--no-fail-fast`, Zero Real DB, Zero Real NATS)

| Suite / Command | Result | Notes |
| --- | --- | --- |
| `cargo test --manifest-path src/rust/authoring/forge-repo-tools/Cargo.toml --offline --locked --no-fail-fast` | **PASS** | 98 unit tests + `cicd_audit` (16) + `cli_offline` (2) + `consumer` (14 passed, 1 ignored peer clone) + `offline_batch7c_subcmds` (1) + `offline_batch7d_check_imports` (1) + `offline_cli_and_ports` (2) + `pin_and_conflict_component` (4) + `pin_refresh_and_orchestrate_component` (9) + `stage1_guards_component` (6) + `subcmds_and_checks_offline` (2). 0 failures. |
| `cargo test --manifest-path src/rust/authoring/forge-repo-tools/Cargo.toml --offline --locked --no-fail-fast --test stage1_guards_component --test cicd_audit` | **PASS** | Re-run after adding end-to-end CLI `validate-requirement` / `validate-comprehension` assertions: `cicd_audit` 16/16, `stage1_guards_component` 6/6. |
| `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked --no-fail-fast` | **PASS** | Full `forge-host` + `forge-k8s` suites including `runner_release_credentials_contract` (1/1), `unit_contracts` (12/12), `offline_host_bins_and_http`, `runner_cli_offline`, `owned_pvc_stager_chart` (3/3), `iac_alignment_contract` (2/2). 0 failures (only `#[ignore]` host-helm/live tests skipped). |
| `cargo test --manifest-path src/rust/authoring/Cargo.toml --offline --locked --no-fail-fast` | **PASS (Q21 + all repo/doc/agent/non-tmp-perm suites)** | `forge-agent` (8/8 + integration), `forge-doc-tools` (18/18 + integration), `forge-repo-tools` (all targets PASS), and `forge-scene` repo-guard suites (`bdd_forge_repo_boot`, `bdd_forge_repo_guards`, `bdd_forge_repo_affected`, `bdd_forge_repo_pre_ci`, `bdd_forge_repo_release_takeover`, `bdd_forge_repo_ui_qa`, `bdd_forge_process_gen2`, `generated_dog`, `pinpoint_incidents`, `render_golden`) all PASS. 8 unrelated `forge-scene` tests (`bdd_mcp_agent_presence`, `bdd_saga_happy_path`, `bdd_saga_harness_check`, `bdd_saga_native_cancel`, `bdd_saga_native_execution`, `bdd_saga_native_reconcile`, `bdd_saga_native_recovery`, `bdd_worker_cooldown`) fail solely because this container's `/tmp` and `/workspace` mount permissions are `drwxrwsrwx` (`2777`, no sticky bit), triggering `Unsafe provider state root or ancestor` / `presence store parent must be service-owned and private`. |

## 4. Fence & Closing-Rule Verification

- **Fence compliance:** Only `src/rust/authoring/forge-repo-tools/**`, `Makefile`, `.github/workflows/rust.yml`, `src/resources/deploy/mission-control/agent-runner/{forge-agent-runner.service,forge-agent-runner-dispatch.service,setup-runner.sh}`, and `Q21_RESULTS.md` were touched. Zero edits to `branch_guardian/**`, `workspace_sync`, `orchestrator*.rs`, or SQL migrations.
- **Cargo build output cleanup:** Deleted `/workspace/homelab/tmp/target-q21`, `/workspace/homelab/tmp/target-q21-infra`, `/workspace/homelab/tmp/target-q21-retest`, `/workspace/homelab/src/rust/target`, and `/workspace/homelab/target`; verified zero `target` / `target-*` build directories remain in the checkout (`CARGO_HOME` registry cache preserved).
- **Clean commit history:** Three logical, substantive commits on `feature/agy` with zero WIP/re-verification/results-only commits.

Verdict: PASS
