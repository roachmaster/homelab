# Guardian Slice 3 Repair Round 4 — Results (Codex Re-Review 3 Residuals)

- **Slice:** `guardian-slice3-repair4` (repair of the 2 High Codex re-review-3 residuals on PR #177)
- **Author:** `agy` (`feature/agy`) — **Reviewer:** `codex`
- **Base:** `origin/main` at `37758b914dc1da42d7123cf9431c32e7da88acb8` (`37758b914`)
- **Final implementation HEAD:** `7dcdd82fb10dda65872a080690661d15097d04f5` (`7dcdd82fb`, 2 clean substantive commits on `feature/agy`)
- **Date:** `2026-12-11`
- **Pod / Hostname:** `forge-agy-slice3-repair4-01-rkgcw`
- **Toolchain:** `rustc 1.97.1 (8bab26f4f 2026-07-14)`, `cargo 1.97.1 (c980f4866 2026-06-30)`, `helm v4.3.2+g8346aaa`, `curl 7.88.1`
- **Migrations boundary:** `git diff --name-only origin/main..7dcdd82fb -- src/resources/deploy/mission-control/sql/` is empty (migrations `0001`–`0088` completely untouched; no unauthorized migration `0089` added — see Residual 1 SQL Blocker below).
- **Overlay hygiene:** Zero `@sha256:` digests and zero 40-hex commit pins in `src/resources/deploy/k8s/environments/mission-control/` (verified by `no_hardcoded_shas_contract`, `iac_alignment_contract`, and `workspace_supervisor_chart`).
- **Publication & cluster state:** Two clean substantive commits landed locally on `feature/agy` (`26c981269`, `7dcdd82fb`); working tree clean of tracked modifications; not pushed and not applied to live K3s or PostgreSQL.

---

## 1. Residual-by-Residual Summary

### Residual 1 (High) — Genuine Native Receipts Fail Scope Check & Candidate Binding — **PARTIAL / BLOCKED ON ADDITIVE MIGRATION `0089`**

- **Commit:** `7dcdd82fb` (`Slice 3 repair 4 (handoff): enforce canonical branch_scope and v4 verifier receipt contract`)
- **Completed & verified parts (zero SQL changes):**
  1. **Canonical `branch_scope` comparison (`branch/<slug>`):**
     - `src/rust/runtime/forge-work/worker/src/workspace_sync/verification_receipt.rs:16-20,146-180`: `parse_verifier_receipt` now derives the expected scope with the exact canonical helper `crate::worker::agent_branch::branch_scope_for_branch(&request.assignment.branch)` (`forge-work/worker/src/agent_branch/policy.rs:127-132`) and compares canonical-to-canonical (`branch/<canonical-slug>`). Raw Git branch names such as `"feature/grok"` or `"feature/agy"` now fail closed with `"verification receipt branch_scope does not match canonical assigned branch scope"`.
  2. **Strict v4 verifier receipt contract validation:**
     - `src/rust/runtime/forge-work/worker/src/workspace_sync/verification_receipt.rs:146-210`: Validates strict JSON integer `version == 4`, 40-hex `candidate_commit` and `candidate_tree`, `gate_manifest_sha256 == native_gate_contract(&expected_scope)`, `verification_profile == NATIVE_PROFILE` (`"forge-sdlc-jenkins-v4"`), `cleanup_confirmed == true`, `failure == null`, `coverage == native_coverage(&expected_scope)`, full ordered passing phase witnesses via `forge_ci_common::native_policy::verify_passing_phases(&expected_scope, &parsed)`, and non-zero 64-hex `request_sha256` & `log_sha256`.
     - Unit tests updated and expanded at `verification_receipt.rs:306-475` covering raw branch rejection, cross-agent canonical scope rejection, non-v4 rejection, and invalid `candidate_commit`/`candidate_tree` rejection.
  3. **Production verifier-to-reader round trip & updated fixtures:**
     - `src/rust/ci/forge-ci/src/verifier/host/tests/receipt_roundtrip.rs:1-104` (wired via `host/tests/mod.rs:6` and `host/tests/offline.rs:26,232-251`): Runs the real production `VerificationHost::run` on `branch_scope_for_branch("feature/grok")`, verifies `ActionRequest::validate` itself rejects raw `"feature/grok"` and admits `branch/feature-grok-<16-hex>`, reads the verifier-written on-disk `<results_root>/<action_id>.json` directly through `FsVerificationReceiptReader`, and proves exact `source_lease`, `sha256(on_disk_bytes)` digest, `forge-ci-verifier:forge-sdlc-jenkins-v4` identity, and cross-agent (`feature/agy`) refusal.
     - `src/rust/infrastructure/forge-host/src/host/workspace/supervisor/tests/installed.rs:448-506`: Replaced hand-written `"branch_scope": "feature/grok"` with a genuine v4 verifier-contract receipt (`branch_scope_for_branch`, `native_gate_contract`, `native_phases_for_scope`, `native_stage_evidence`, `native_coverage`, `NATIVE_PROFILE`), and added an explicit pre-pass negative proof that a raw `"feature/grok"` receipt fails closed (`trigger_turn(false)`) with zero Publish orders admitted before the canonical receipt admits Publish.
     - `src/rust/runtime/forge-postgres/src/boot/tests/publish_handoff_offline.rs:325-404` and `src/rust/runtime/forge-postgres/tests/branch_published_kernel_postgres.rs:826-875`: Updated passing/failing receipt fixtures to the same canonical `branch/<slug>` v4 verifier contract.

- **BLOCKER — SQL candidate binding (`candidate_commit` & `candidate_tree` against stopped `workspace_verification_inputs.checkout`) requires additive migration `0089`:**
  - Per the house rule (**"Migrations 0001–0088 untouched; stop and say so if one seems needed."**), no migration was modified or added, and this requirement is reported as **BLOCKED** rather than faked in an offline mock.
  - **Exact file:line proof that no Rust-only path exists under schema `0001`–`0088`:**
    1. `forge-workspace-control` connects to PostgreSQL strictly as role `forge_agent` (`src/rust/infrastructure/forge-host/src/host/bin/forge-workspace-control.rs:77,136`) and does not mount the agent workspace PVC (`src/resources/deploy/k8s/charts/forge-runtime/templates/agent-proxy-smoke.yaml:135-140`).
    2. `forge_agent.workspace_verification_inputs` (which stores the stopped `bundle_ready` `checkout` JSON containing `candidate` and `candidate_tree`) has `REVOKE ALL ... FROM PUBLIC` (`src/resources/deploy/mission-control/sql/migrations/0080_workspace_verification_inputs.sql:13`), and `src/resources/deploy/mission-control/sql/management/verify-workspace-verification-inputs.sql:32-36` fails verification if any role other than `forge_agent_owner` holds table or column privileges on it. `forge_agent` cannot `SELECT` from it.
    3. `forge_agent.workspace_job_orders` has `REVOKE ALL ... FROM PUBLIC` (`0065_workspace_job_admission.sql:16`) with no `SELECT` grant to `forge_agent`; for `prepared` stops, `record_stop` keeps `result = NULL` (`0074_workspace_pod_grants.sql:107`), so `forge_agent.admit_workspace_job(...)` returns `result: null` for `Sync`/`Repair` and only `{receipt_id, target_ref, verification_digest}` for `Publish` (`0088_workspace_publish_authority.sql:239-243`).
    4. `forge_kernel.workspace_publish_receipts` has `REVOKE ALL ... FROM PUBLIC` plus RLS requiring `forge.kernel_boundary = 'internal'` (`0088_workspace_publish_authority.sql:29-42`), with no `SELECT` grant to `forge_agent`.
    5. `forge_agent.record_verified_publish_receipt(text, text, text, uuid, text, text) RETURNS uuid` (`0088_workspace_publish_authority.sql:57-153`) is the **only** `SECURITY DEFINER` function callable by `forge_agent` that reads `forge_agent.workspace_verification_inputs`. It neither accepts `(p_candidate_commit, p_candidate_tree)` nor returns `v_input.checkout`, and `verify-workspace-publish-authority.sql:54-65` pins that 6-argument signature.
  - **Minimal additive migration needed once authorized (`0089_workspace_publish_candidate_binding.sql`, leaving `0001`–`0088` and the 6-arg M0088 function intact):**
    - Add a `SECURITY DEFINER` 8-argument overload `forge_agent.record_verified_publish_receipt(p_owner text, p_project text, p_agent text, p_source_lease uuid, p_verification_digest text, p_verified_by text, p_candidate_commit text, p_candidate_tree text) RETURNS uuid` (owned by `forge_agent_owner`, `SET search_path = pg_catalog, pg_temp`, granted to `forge_agent, forge_coding_reconciler`, wired into `apply.sql`, `grant-runner.sql`, `verify.sql` + `verify-workspace-publish-candidate-binding.sql`, and `schema_rollout.rs`) that validates `p_candidate_commit ~ '^[0-9a-f]{40}$'`, `p_candidate_tree ~ '^[0-9a-f]{40}$'`, and `v_input.checkout->>'candidate' = p_candidate_commit AND v_input.checkout->>'candidate_tree' = p_candidate_tree` (raising `42501` mismatch on any other candidate) before inserting into `forge_kernel.workspace_publish_receipts`.
    - Then carry `(candidate_commit, candidate_tree)` from `FsVerificationReceiptReader` through `BundleVerificationCompletion` -> `PublishStore` -> `PgWorkspaceStore` -> the 8-arg SQL function, update `WorkspaceDatabase` in lockstep, and prove in `installed.rs`, `publish_handoff_offline.rs`, and `branch_published_kernel_postgres.rs` that a well-formed v4 receipt for a different `candidate_commit` or `candidate_tree` fails closed with zero Publish orders admitted.

---

### Residual 2 (High) — Netrc Distinctness Compares Spelling, Not Effective Credential — **CLOSED (PASS)**

- **Commit:** `26c981269` (`Slice 3 repair 4 (provisioning): enforce strict bare-token netrc grammar`)
- **Chosen rule (strict bare-token rejection):**
  - Operator-supplied `.netrc` writer files must use unambiguous bare ASCII tokens so raw token bytes are guaranteed identical to what curl 7.88.1 / git sends in HTTP Basic authentication:
    - Executed under `LC_ALL=C awk` (`provision-git-writer-secrets.sh:73`).
    - Rejects any carriage return `\r` anywhere in the file (curl treats `\r` as whitespace while POSIX/mawk `awk` retains `\r` in field values) and any inline `#` on non-comment lines (only full-line `^[ \t]*#` comments are skipped, matching curl's `lib/netrc.c`).
    - Enforces strict bare ASCII token alphabets:
      - `login`: `^[A-Za-z0-9._@+-]+$`
      - `password`: `^[A-Za-z0-9._~+/=-]+$`
      - optional `account`: `^[A-Za-z0-9._~+/=-]+$`
    - Rejects any double quote `"`, single quote `'`, backslash `\`, `#`, `:`, whitespace, control character, or non-ASCII byte with exit code `4` (preserved across `awk` `END` via `bad_rc`), failing closed without ever echoing credential contents.
- **File:line evidence:**
  - `src/resources/deploy/mission-control/agent-runner/provision-git-writer-secrets.sh:55-193`: Implemented `LC_ALL=C awk` bare-token grammar validation with dedicated exit `4` fail-closed handling and zero secret echo.
  - `src/rust/infrastructure/forge-k8s/tests/git_writer_provisioning_contract.rs:293-358`: Extended dry-run contract tests with Codex's quoted/unquoted duplicate pair (`codex`: bare `fixture_quoted_dup_66666666`, `agy`: quoted `"fixture_quoted_dup_66666666"`), standalone quoted password, backslash in password, inline `#` comment, and CRLF (`\r\n`) duplicate pair — asserting non-zero exit, `"must use unambiguous bare tokens"` stderr, and zero credential leakage.

---

## 2. Clean Substantive Commit History (`origin/main..HEAD` on `feature/agy`)

1. `26c981269` — `Slice 3 repair 4 (provisioning): enforce strict bare-token netrc grammar`
2. `7dcdd82fb` — `Slice 3 repair 4 (handoff): enforce canonical branch_scope and v4 verifier receipt contract`

---

## 3. Fresh Verification Evidence (Executed on Final HEAD `7dcdd82fb`)

All Rust checks used `CARGO_TARGET_DIR=/workspace/tmp/target-slice3-repair` (outside source), `--offline --locked`, and `FORGE_DISABLE_DISPOSABLE_POSTGRES=1`.

| Gate / Suite | Revision | Command | Outcome |
| --- | --- | --- | --- |
| SQL migrations `0001`–`0088` boundary | `7dcdd82fb` | `git diff --name-only origin/main..HEAD -- src/resources/deploy/mission-control/sql/` | **PASS** — `0` files changed |
| Diff, bash syntax & rustfmt hygiene | `7dcdd82fb` | `git diff --check origin/main..HEAD`, `bash -n provision-git-writer-secrets.sh`, `rustfmt --edition 2021 --check` on all 8 touched `.rs` files | **PASS** — `0` errors |
| `git_writer_provisioning_contract` | `7dcdd82fb` | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --test git_writer_provisioning_contract --quiet` | **PASS** — `1 passed; 0 failed` (incl. quoted/unquoted duplicate pair, standalone quote, backslash, inline `#`, CRLF) |
| `workspace_supervisor_chart` + `iac_alignment_contract` + `no_hardcoded_shas_contract` (`--include-ignored`) | `7dcdd82fb` | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --test workspace_supervisor_chart --test iac_alignment_contract --test no_hardcoded_shas_contract -- --include-ignored --test-threads=1` | **PASS** — `7 passed; 0 failed` (`iac_alignment_contract` 2, `no_hardcoded_shas_contract` 2, `workspace_supervisor_chart` 3) |
| `forge-host --lib` (incl. installed supervisor tests) | `7dcdd82fb` | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-host --lib --quiet` | **PASS** — `95 passed; 0 failed` (incl. `installed_workspace_control_and_supervisor_complete_publish_handoff_on_verifier_pass` rejecting raw `feature/grok` and passing canonical `branch/<slug>`) |
| `forge-work` (`--lib` & `--features worker`) | `7dcdd82fb` | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --lib --quiet` & `--features worker --quiet` | **PASS** — `--lib`: `224 passed; 0 failed`; `--features worker`: `471 passed` (`462` lib + `9` integration), `0 failed` |
| `forge-postgres` (`--lib` & `branch_published_kernel_postgres`) | `7dcdd82fb` | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-postgres --lib --quiet` & `--features test-support --test branch_published_kernel_postgres --quiet` | **PASS** — `--lib`: `209 passed; 0 failed` (incl. `publish_handoff_offline`); `branch_published_kernel_postgres`: compiled cleanly & `3 passed` via `pg16_available()` gate (no PG16 binaries in this pod) |
| `forge-ci --lib` (production verifier round trip) | `7dcdd82fb` | `cargo test --manifest-path src/rust/ci/Cargo.toml --offline --locked -p forge-ci --lib --quiet` | **PASS** — `80 passed; 0 failed` (incl. `production_verifier_emitted_branch_receipt_round_trips_into_workspace_receipt_reader`) |

---

## 4. Unrun / Blocked Items Requiring Authorization

1. **Additive SQL migration `0089` authorization (BLOCKED — Residual 1 SQL candidate binding):** Per house rule `"Migrations 0001–0088 untouched; stop and say so if one seems needed"`, stopped before adding `0089_workspace_publish_candidate_binding.sql`. Once authorized, implementing the 8-arg `SECURITY DEFINER` overload of `forge_agent.record_verified_publish_receipt` and wiring `(candidate_commit, candidate_tree)` through `BundleVerificationCompletion` / `PgWorkspaceStore` / `WorkspaceDatabase` closes the remaining half of Residual 1 cleanly.
2. **Disposable PostgreSQL 16 live execution (Environment limitation in this offline pod):** `initdb`, `postgres`, and `psql` are absent in this container. `branch_published_kernel_postgres` compiled cleanly under `--features test-support` and passed its `pg16_available()` gate; run `FORGE_REQUIRE_DISPOSABLE_POSTGRES=1 cargo test --manifest-path src/rust/runtime/Cargo.toml -p forge-postgres --features test-support --test branch_published_kernel_postgres` on the PG16-equipped host/pipeline.

---

Verdict: BLOCKED
