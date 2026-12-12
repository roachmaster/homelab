# Q9 Fix Slice — Align Publisher + Stager Dispatch with Guardian HTTP + Bearer-Token LAN Posture — Results

- **Branch:** `feature/agy`
- **Base revision:** `b45b2b684` (`origin/main`)
- **Head commit:** `581ccd72a` (`Q9: align publisher/stager dispatch with HTTP LAN posture and stager JetStream inbox grants`)
- **Toolchain:** Rust `1.97.1` (`8bab26f4f 2026-07-14`), Helm `v4.3.2+g8346aaa`
- **Scope:** Publisher and stager dispatch origin/token handling, the two Mission Control overlays (`forge-branch-guardian.yaml`, `forge-github-observer.yaml`), the `forge-runtime` stager `dispatchOrigin` Helm guard required for those overlays to render, `owned_pvc_stager_chart.rs`, the new overlay ratchet test, the `forge-jetstream` release-user template (`_workspace.tpl` rendering `nats-server.conf`), and `release_subscriber_manifest.rs`. No behavior change to guardian, runner, or other roles; migrations `0001`–`0089` untouched.

## What Changed

1. **`src/rust/infrastructure/forge-k8s/src/bin/forge-release-publisher.rs`** (258 lines):
   - Replaced the HTTPS-only check on `FORGE_RELEASE_DISPATCH_ORIGIN` with `dispatch_endpoint()`, mirroring the guardian/ingress dispatch origin contract: trims surrounding whitespace and trailing `/`, accepts clean `http://` and `https://` origins with a non-empty host and no query/fragment/whitespace, and appends `/forge/v1/dispatch`.
   - Added `normalize_token()` for `FORGE_RELEASE_PUBLISH_TOKEN`: trims leading/trailing ASCII whitespace and newlines (`\n`/`\r\n`) before building `Authorization: Bearer <token>`, and rejects empty or whitespace-only tokens.
   - Added 3 unit tests covering `http://192.168.4.162:18083`, `https://` origins, malformed/empty origins, trailing-newline token trimming, and empty-token rejection.

2. **`src/rust/infrastructure/forge-k8s/src/bin/forge-service-stager.rs`** (390 lines):
   - Applied the identical `dispatch_endpoint()` origin validation to `FORGE_STAGER_DISPATCH_ORIGIN` (accepting `http://` and `https://`, rejecting empty/malformed origins).
   - Hardened `env_required()` to route through `normalize_token()` so `FORGE_STAGER_DISPATCH_TOKEN`, `FORGE_STAGER_FETCH_TOKEN`, and required env vars are returned trimmed and rejected when empty/whitespace-only (previously `env_required` checked `trim()` for emptiness but returned the untrimmed string).
   - Hardened `read_secret_file()` to trim trailing whitespace/newlines and reject empty/whitespace-only credential files.
   - Added 4 unit tests covering `http://192.168.4.162:18083`, `https://` origins, malformed/empty origins, token trimming/empty rejection, and `read_secret_file` trimming/empty rejection.

3. **`src/resources/deploy/k8s/environments/mission-control/forge-branch-guardian.yaml`** and **`src/resources/deploy/k8s/environments/mission-control/forge-github-observer.yaml`**:
   - Replaced `ownedRelease.stager.dispatchOrigin` with `http://192.168.4.162:18083` in both overlays.

4. **`src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml`**:
   - Updated the `ownedRelease.stager.dispatchOrigin` Helm guard (lines 8–10) from HTTPS-only to `^https?://[A-Za-z0-9._:-]+$` (matching `observer.dispatchBaseUrl` and `ingress.dispatchBaseUrl` in `_helpers.tpl`) so the updated Mission Control overlays and `http://192.168.4.162:18083` render cleanly while invalid/empty origins still fail closed.

5. **`src/rust/infrastructure/forge-k8s/tests/owned_pvc_stager_chart.rs`** (684 lines):
   - Replaced both phantom-origin test inputs with `http://192.168.4.162:18083`, asserted `FORGE_STAGER_DISPATCH_ORIGIN` renders to `http://192.168.4.162:18083` on every stager sidecar, verified `https://runner.example` also renders cleanly, and verified non-`http(s)://` (`ftp://insecure.example`) and empty `dispatchOrigin` values are rejected.

6. **`src/rust/infrastructure/forge-k8s/tests/dispatch_origin_overlay_ratchet.rs`** (197 lines, new):
   - Stage-1 overlay ratchet scanning all YAML files under `src/resources/deploy/k8s/environments/mission-control/`. Fails if any overlay contains the removed phantom hostname or declares any `dispatchOrigin` / `dispatchBaseUrl` / dispatch env value that is neither an `https://` URL nor exactly `http://192.168.4.162:18083`.

7. **`src/resources/deploy/k8s/charts/forge-jetstream/templates/_workspace.tpl`**:
   - Note: `files/nats-server.conf` holds the `# release subscriber accounts` placeholder expanded by `forge-jetstream.release-users` in `_workspace.tpl` for all 8 release roles (`release-roles.json` + `owned-release-consumers.json`).
   - Added `"_INBOX.stager.{{ $role }}.>"` alongside `"_INBOX.FORGE.RELEASE.{{ upper $role }}.>"` in the `subscribe` grants for every `release-<role>` user (`portal`, `mcp`, `source-agent`, `ci`, `pg-proxy`, `event-relay`, `branch-guardian`, `github-observer`).

8. **`src/rust/infrastructure/forge-k8s/tests/release_subscriber_manifest.rs`** (190 lines):
   - Added non-ignored test `release_subscriber_template_grants_stager_inbox_for_all_eight_roles` checking all 8 configured roles and the `_workspace.tpl` subscribe grant template.
   - Extended `rendered_role_credentials_and_namespaces_match_both_sides_of_the_broker_route` to inspect the Helm-rendered `ConfigMap/forge-jetstream` `nats-server.conf` and assert every `release-<role>` user block grants both `_INBOX.FORGE.RELEASE.<ROLE>.>` and `_INBOX.stager.<role>.>`.

## Verification Commands & Results

1. **Ratchet red-to-green proof (item 5):**
   - Pre-fix run (before editing overlays):
     ```bash
     CARGO_TARGET_DIR=/workspace/tmp/target-q9-dispatch-http \
       cargo test --manifest-path src/rust/infrastructure/Cargo.toml --locked --offline \
       -p forge-k8s --test dispatch_origin_overlay_ratchet
     ```
     - Result: **exit `101` (`1 passed; 1 failed`)** — `mission_control_overlays_only_use_sanctioned_dispatch_origins` failed naming both `forge-branch-guardian.yaml` and `forge-github-observer.yaml` (`ownedRelease.stager.dispatchOrigin`).
   - Post-fix run (after items 1–4):
     - Result: **exit `0` (`2 passed; 0 failed`)**.

2. **Full `forge-k8s` package test suite (`--no-fail-fast`) on final tree (`581ccd72a`):**
   ```bash
   CARGO_TARGET_DIR=/workspace/tmp/target-q9-dispatch-http \
     cargo test --manifest-path src/rust/infrastructure/Cargo.toml --locked --offline \
     -p forge-k8s --no-fail-fast
   ```
   - **Result across 43 test targets:** **`187 passed; 1 failed; 21 ignored`** (cargo exit `101`).
   - Relevant targets passing cleanly:
     - `src/lib.rs`: **`90 passed; 0 failed`**
     - `src/bin/forge-release-publisher.rs`: **`3 passed; 0 failed`**
     - `src/bin/forge-service-stager.rs`: **`4 passed; 0 failed`**
     - `tests/dispatch_origin_overlay_ratchet.rs`: **`2 passed; 0 failed`**
     - `tests/owned_pvc_stager_chart.rs`: **`1 passed; 0 failed; 1 ignored`**
     - `tests/release_subscriber_manifest.rs`: **`1 passed; 0 failed; 1 ignored`**
   - **Single failing target (`tests/runner_release_credentials_contract.rs`) — proven pre-existing on unmodified `origin/main` (`b45b2b684`):**
     - Failure: `setup_runner_mints_disjoint_release_tokens_and_units_load_them` panicked at `forge-k8s/tests/runner_release_credentials_contract.rs:37:28`: `setup-runner.sh does not mint mac-node-artifact-fetch.token`.
     - **Unmodified `origin/main` reproduction proof** (clean detached worktree at `b45b2b684`):
       ```bash
       git worktree add --detach /workspace/tmp/wt-main-proof-q9 b45b2b684
       CARGO_TARGET_DIR=/workspace/tmp/target-q9-dispatch-http \
         cargo test --manifest-path /workspace/tmp/wt-main-proof-q9/src/rust/infrastructure/Cargo.toml \
         --locked --offline -p forge-k8s --test runner_release_credentials_contract
       ```
       Reproduced identically with cargo exit **`101` (`0 passed; 1 failed`)** and identical assertion message. Temporary worktree removed immediately after verification.

3. **Real-Helm chart contract tests (`--include-ignored`, `helm v4.3.2+g8346aaa`) on final tree (`581ccd72a`):**
   ```bash
   CARGO_TARGET_DIR=/workspace/tmp/target-q9-dispatch-http \
     cargo test --manifest-path src/rust/infrastructure/Cargo.toml --locked --offline -p forge-k8s \
     --test owned_pvc_stager_chart --test release_subscriber_manifest \
     --test workspace_supervisor_chart --test release_publisher_chart \
     --test static_helm_contract --test iac_alignment_contract -- --include-ignored
   ```
   - **Result (cargo exit `0`):** **`20 passed; 0 failed; 0 ignored`** across all 6 targets:
     - `iac_alignment_contract`: `2 passed; 0 failed`
     - `owned_pvc_stager_chart`: `2 passed; 0 failed`
     - `release_publisher_chart`: `2 passed; 0 failed`
     - `release_subscriber_manifest`: `2 passed; 0 failed`
     - `static_helm_contract`: `9 passed; 0 failed`
     - `workspace_supervisor_chart`: `3 passed; 0 failed`

4. **Direct `helm template` renders, formatting, and grep checks:**
   - `cargo fmt --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --check`: **PASS (exit `0`)**.
   - `grep -rn "runner.mission-control.internal" src/resources/deploy/k8s/environments/ src/rust/infrastructure/forge-k8s/tests/`: **0 matches**.
   - `helm template forge-branch-guardian src/resources/deploy/k8s/charts/forge-runtime -n cicd -f src/resources/deploy/k8s/environments/mission-control/forge-branch-guardian.yaml`: rendered both `FORGE_DISPATCH_BASE_URL` and `FORGE_STAGER_DISPATCH_ORIGIN` as `"http://192.168.4.162:18083"`.
   - `helm template forge-github-observer src/resources/deploy/k8s/charts/forge-runtime -n cicd -f src/resources/deploy/k8s/environments/mission-control/forge-github-observer.yaml`: rendered both `FORGE_DISPATCH_BASE_URL` and `FORGE_STAGER_DISPATCH_ORIGIN` as `"http://192.168.4.162:18083"`.
   - `helm template forge-jetstream src/resources/deploy/k8s/charts/forge-jetstream -n cicd -f src/resources/deploy/k8s/environments/mission-control/forge-jetstream.yaml`: rendered `nats-server.conf` confirmed all 8 `release-*` user blocks carry their exact `_INBOX.stager.<role>.>` subscribe grants (`portal`, `mcp`, `source-agent`, `ci`, `pg-proxy`, `event-relay`, `branch-guardian`, `github-observer`).

## Closing Hygiene

- Branch history on `feature/agy` above `origin/main` (`b45b2b684`): single substantive commit `581ccd72a` (9 files, `+564 / -32`).
- Deleted job cargo build outputs (`/workspace/tmp/target-q9-dispatch-http`, verified zero `target/` directories under `/workspace/homelab` or `/workspace/tmp`); preserved `CARGO_HOME` (`/workspace/coverage/cargo`).
- Publication state: committed locally on `feature/agy`; not pushed.

Verdict: PASS
