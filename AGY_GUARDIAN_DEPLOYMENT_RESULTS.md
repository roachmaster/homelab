# Guardian Production Deployment (Code Side) — Results

- **Branch:** `feature/agy`
- **Base (`origin/main`):** `4e977a8c5`
- **Head (`feature/agy`):** `976f0a28c` (5 substantive commits; zero WIP or results-only commits)
- **Toolchain:** `rustc 1.97.1 (8bab26f4f 2026-07-14)`, Helm `/usr/local/bin/helm`
- **Publication / deployment state:** Committed locally on `feature/agy` only; not pushed, not merged, and not deployed live (live operator steps belong to Muse via the checklist below).

## Substantive Commits on `feature/agy`

1. **`d53cbf01f`** — `Guardian deploy (ports): add production GitHubRefPort and Order-3 GuardianSuiteRunner`
   - Added production `GitHubRefPort` (`InspectRef`, `FetchAndStage`, `Promote`, `CompareAndSwapReset`, `TreeExactRevertCommit`, `MergeTreeRevert`) + optional `LocalGitMergeTree` in `src/rust/runtime/forge-work/src/branch_guardian/git_ref.rs`.
   - Added production `GuardianSuiteRunner`, `RcSmokeJobOrder` (enforcing full 40-hex `source_commit`), `RcSmokeDispatchConfig` (`for_rc` and `for_main_precheck`), and frozen header-routed `rc_smoke_bridge()` (`guardian.rc_smoke.run@1`, authorized principal `forge_branch_guardian`) in `src/rust/runtime/forge-work/src/branch_guardian/suite_runner.rs`.
   - Added unit proofs in `src/rust/runtime/forge-work/src/branch_guardian/ports_tests.rs`.
2. **`b3f1e898b`** — `Guardian deploy (postgres+enrollment): implement PgGuardianStore, kernel enrollment SQL, and PG16/BDD proofs`
   - Implemented production `PgGuardianStore` (`GuardianStorePort`) over migration `0087`'s `forge_kernel.branch_anchors` / `branch_defects` and `0083`/`0084` `orchestrations` / `sub_events` / `artifacts` / `outbox` with transaction-local internal RLS and atomic same-transaction outbox settlement (`branch_guardian.rs`, `branch_guardian_settle.rs`, `branch_guardian_tests.rs`), including Slice 6 `QuarantinePrecheck` failure tracking via `PgDefectDlqStore::record_precheck_failure_in_tx` and defect resolution on promotion.
   - Delivered tracked, idempotent kernel enrollment artifact `src/resources/deploy/mission-control/sql/management/enroll-kernel-principals.sql` running strictly as `forge_agent_owner` (guarded with `ERRCODE '42501'`), parameterized by `forge_owner` (default `mission-control`) and `forge_project` (default `homelab`), enrolling all service principals (`mission-control`, `operator`, `mcp.drive_packet`, `mac.worker.mac-mini-drive-01`, `forge_mac_node`, `forge_github_observer`, `forge_branch_guardian`, `forge-ci-verifier`, `forge_release_publisher`, `forge_service_stager`, `forge_agent`, `forge_event_relay`, `forge_workspace_supervisor`, `forge-ws-{agy,codex,grok,muse}`, `forge_coding_worker`, `forge_coding_worker:{agy,codex,grok,muse}`, `forge_coding_reconciler`, `forge_gpu_worker`, `forge_reviewer`), scoped `capability_grants`, and baseline `frozen_policies`, with `IS DISTINCT FROM` guards ensuring zero drift on re-run.
   - Enabled principal enforcement on `create_drive_packet_service` (`PgKernelStore::with_principal_enforcement(true)`) and added `DisposablePostgresCluster::enroll_kernel_principals`.
   - Added disposable PG16 integration suite `src/rust/runtime/forge-postgres/tests/branch_guardian_postgres.rs` covering real `0087` claim/settle/excise/defect write-read/Slice-6 precheck AND idempotent double-enrollment zero-drift + `drive.packet.notify@1` 403-before / 200-after enrollment proof.
   - Added `src/rust/authoring/forge-scene/tests/bdd_branch_guardian_pg.rs` (+ `bdd_branch_guardian_pg/backend.rs`) running Slice 4, Slice 5, and Slice 6 `QuarantinePrecheck` BDD scenarios against the real `PgGuardianStore` (real PG16 when `pg16_available()`, stateful RLS-checked SQL backend in offline branch pods).
3. **`f3110cd18`** — `Guardian deploy (host): add forge-branch-guardian binary and Order-3 rc-smoke runner dispatch`
   - Added production daemon `src/rust/infrastructure/forge-host/src/host/bin/forge-branch-guardian.rs` consuming `FORGE_GUARDIANS` (`main`/`rc`/`release`), using `PgGuardianStore`, `GitHubRefPort` (edge-only GitHub token Secret), and `HttpRcSmokeDispatchClient` -> `guardian.rc_smoke.run@1`.
   - Added `RcSmokeIngress` and `CliRcSmokeJobLauncher` (`helm upgrade --install` on `charts/forge-rc-smoke` with full 40-hex `sourceCommit` + `kubectl wait` + bounded failure log capture) on `POST /forge/v1/dispatch` with independent `branch-guardian.token` credential in `rc_smoke.rs`, `http.rs`, and `forge-runner.rs`, plus unit/HTTP tests in `tests/rc_smoke.rs`.
   - Added durable `FORGE_GUARDIANS` consumer provisioning (`main` -> `forge.guardian.main.*`, `rc` -> `forge.guardian.rc.evaluate`, `release` -> `forge.guardian.release.evaluate`) in `forge-clients/src/jetstream.rs`.
4. **`39fa2f046`** — `Guardian deploy (k8s): wire branch-guardian role, JetStream guardian user, and postgres16 peer auth`
   - Built on top of the merged Release PVC B `branch-guardian` role support in `charts/forge-runtime` (no duplication): added `guardian:` secret/CIDR validation (refusing co-bundled `workspace-writer`/`github-observer`/`github-ingress` Secrets), egress NetworkPolicy for JetStream + GitHub API CIDRs + runner `/32`, env vars, and read-only Secret + `/run/postgresql` mounts, plus `environments/mission-control/forge-branch-guardian.yaml` (`automountServiceAccountToken: false`, `localhost/forge-base:latest`, owned-PVC staging).
   - Updated `charts/forge-jetstream` (`nats-server.conf`, `_workspace.tpl`, `owned-release-consumers.json`) to add the `guardian` NATS user (`forge-jetstream-guardian` Secret), allow `publisher` to publish `forge.guardian.>` and `forge.defects.>`, and point `branch-guardian` owned-release consumer at `forge-host`/`forge-branch-guardian` (`features: ["host"]`).
   - Added UID `10085` (`forge-branch-guardian` -> `forge_coding_reconciler`) to `charts/postgres16-guard/templates/host-identities.yaml` so live Unix-socket peer auth succeeds.
5. **`976f0a28c`** — `Host firewall (reconciler): delete-first atomic apply when base-chain hook or priority drifts`
   - Added `nft::base_chains_incompatible` in `src/rust/infrastructure/forge-k8s/src/host_firewall/nft.rs` and wired `reconcile.rs` to issue `delete table <family> <name>` before the declared ruleset (instead of `add table` + `flush table`, which fails with `EOPNOTSUPP` when a live base chain's hook/priority differs).
   - Added unit regression (`base_chain_priority_or_hook_change_deletes_table_first_in_one_atomic_transaction` in `host_firewall/tests.rs`) and BDD scenario (`forge_host_firewall.feature` + `bdd_forge_host_firewall.rs`, 5 scenarios total) replacing a live table whose `input` chain has priority `-5`.

## Gate & Verification Evidence

| Gate | Command | Result |
|---|---|---|
| `forge-work --lib` | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --lib` | **PASS** (231 passed, 0 failed) |
| `forge-work --features "publication worker" --lib` | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-work --features "publication worker" --lib` | **PASS** (684 passed, 0 failed) |
| `forge-postgres --lib` | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-postgres --lib` | **PASS** (210 passed, 0 failed, including `PgGuardianStore` and `PgKernelStore` principal enforcement tests) |
| PG16 integration targets compile (`--features test-support`) | `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked -p forge-postgres --features test-support --no-run --test branch_guardian_postgres --test schema_rollout --test drive_packet_slice_a --test drive_packet_slice_b --test defect_dlq_postgres` | **PASS** (all 5 PG16 test binaries compiled cleanly; see PG16 host note below) |
| `forge-clients --all-features --lib` | `cargo test --manifest-path src/rust/kernel/Cargo.toml --offline --locked -p forge-clients --all-features --lib` | **PASS** (51 passed, 0 failed, 1 ignored) |
| `forge-k8s` unit + chart + schema tests | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-k8s --lib` and `--test schema_apply_report --test workspace_supervisor_chart -- --include-ignored` | **PASS** (90 lib + 4 `schema_apply_report` + 3 real-Helm `workspace_supervisor_chart`, 0 failed) |
| `forge-host --all-targets` | `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --offline --locked -p forge-host --all-targets` | **PASS** (98 lib + `forge-branch-guardian` bin + all integration tests passed, 0 failed) |
| Guardian & Firewall BDD suites (`forge-scene`) | `cargo test --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-scene --test bdd_branch_guardian --test bdd_branch_guardian_slice3 --test bdd_branch_guardian_slice5 --test bdd_branch_guardian_slice6 --test bdd_branch_guardian_pg --test bdd_forge_host_firewall` | **PASS** (all 6 BDD targets green: Slice 3, Slice 4, Slice 5, Slice 6, `PgGuardianStore`-backed Slice 4/5/6 precheck, and 5-scenario host firewall reconciler) |
| Real Helm render: `branch-guardian`, `forge-jetstream`, `postgres16-guard` + negative co-bundled Secret check | `helm template forge-branch-guardian src/resources/deploy/k8s/charts/forge-runtime --namespace cicd -f src/resources/deploy/k8s/environments/mission-control/forge-branch-guardian.yaml` (267 lines), `forge-jetstream` (852 lines), `postgres16-guard`, plus `--set guardian.githubTokenSecret=forge-workspace-writer-github` | **PASS** (valid renders; co-bundled writer Secret rejected fail-closed) |
| Repository guards & boundaries | `rustfmt`, line-limit check (`<= 999`), `forge-repo check-imports`, `forge-repo check-process-exec`, `git diff src/resources/deploy/mission-control/sql/migrations/` | **PASS** (0 `check-imports` issues on changed/added files; 0 `check-process-exec` errors across 2,434 files; all changed Rust files `<= 999` lines; migrations `0001`–`0089` byte-untouched) |

> **Disposable PG16 environment note:** PostgreSQL 16 server binaries (`/usr/lib/postgresql/16/bin/initdb`, `postgres`, `psql`) are not installed inside this offline coding pod (`forge-agy-q5-guardian-deploy-01-mnr5c`). All disposable PG16 integration suites (`branch_guardian_postgres`, `schema_rollout`, `drive_packet_slice_a`, `drive_packet_slice_b`, `defect_dlq_postgres`) and `bdd_branch_guardian_pg` compile cleanly and are verified at the SQL/RLS boundary offline; Step 1 of the Operator Checklist below runs the live host PG16 gate (`FORGE_REQUIRE_DISPOSABLE_POSTGRES=1`) on Mission Control before any live migration or Helm apply.

---

## OPERATOR CHECKLIST

Execute in exact order on Mission Control after merging `feature/agy` to `main` (or from the reviewed checkout).

### 1. Host PG16 Disposable Gate (pre-rollout verification)

```bash
export FORGE_REQUIRE_DISPOSABLE_POSTGRES=1
unset FORGE_DISABLE_DISPOSABLE_POSTGRES

cargo test --manifest-path src/rust/runtime/Cargo.toml --offline --locked \
  -p forge-postgres --features test-support \
  --test branch_guardian_postgres \
  --test schema_rollout \
  --test drive_packet_slice_a \
  --test drive_packet_slice_b \
  --test defect_dlq_postgres \
  -- --nocapture

cargo test --manifest-path src/rust/authoring/Cargo.toml --offline --locked \
  -p forge-scene \
  --test bdd_branch_guardian_pg \
  -- --nocapture
```

Expected: `branch_guardian_postgres` 2/2 PASS (0087 ledger + idempotent double-enrollment zero-drift + `drive.packet.notify@1` 403-before / 200-after enrollment), `schema_rollout` 3/3 PASS through `0089`, `drive_packet_slice_a` / `drive_packet_slice_b` / `defect_dlq_postgres` PASS, `bdd_branch_guardian_pg` 2/2 PASS against real PG16.

### 2. Apply Pending Live Database Migrations (0086–0089)

```bash
PG_POD=$(sudo kubectl -n database get pods -l app.kubernetes.io/name=postgres,app.kubernetes.io/instance=postgres16 -o jsonpath='{.items[0].metadata.name}')

sudo forge-k8s postgres-schema-apply \
  --pod "$PG_POD" \
  --sql-root /home/lrocha/repos/homelab/src/resources/deploy/mission-control/sql \
  --config /etc/rancher/k3s/forge-k8s.yaml
```

Verify head reached migration 89:
```bash
sudo kubectl -n database exec "$PG_POD" -- psql -X -w -U postgres -d forge_agent -c \
  "SELECT version, name FROM forge_agent.schema_migrations WHERE version >= 85 ORDER BY version;"
```

### 3. Enroll Production Kernel Principals (as `forge_agent_owner`, idempotent zero-drift check)

```bash
# First run: enrolls principals, capability_grants, and baseline frozen_policies
sudo kubectl -n database exec -i "$PG_POD" -- \
  psql -X -w -U postgres -d forge_agent -v ON_ERROR_STOP=1 \
  -v forge_owner=mission-control -v forge_project=homelab \
  -c "SET ROLE forge_agent_owner" -f - \
  < /home/lrocha/repos/homelab/src/resources/deploy/mission-control/sql/management/enroll-kernel-principals.sql

# Second run: verify zero drift (updated_at and counts unchanged)
sudo kubectl -n database exec "$PG_POD" -- psql -X -w -U postgres -d forge_agent -Atc \
  "SELECT count(*), max(updated_at) FROM forge_kernel.principals;"
sudo kubectl -n database exec -i "$PG_POD" -- \
  psql -X -w -U postgres -d forge_agent -v ON_ERROR_STOP=1 \
  -v forge_owner=mission-control -v forge_project=homelab \
  -c "SET ROLE forge_agent_owner" -f - \
  < /home/lrocha/repos/homelab/src/resources/deploy/mission-control/sql/management/enroll-kernel-principals.sql
sudo kubectl -n database exec "$PG_POD" -- psql -X -w -U postgres -d forge_agent -Atc \
  "SELECT count(*), max(updated_at) FROM forge_kernel.principals;"
```

### 4. Update `postgres16-guard` Peer Auth Identity for `forge-branch-guardian` (UID 10085)

```bash
sudo forge-k8s helm-apply \
  --release postgres16-guard \
  --namespace database \
  --chart postgres16-guard \
  --config /etc/rancher/k3s/forge-k8s.yaml

# Reload PostgreSQL ident map so UID 10085 maps to forge_coding_reconciler
sudo kubectl -n database exec "$PG_POD" -- psql -X -w -U postgres -d forge_agent -c "SELECT pg_reload_conf();"
```

### 5. Upgrade `forge-jetstream` (adds `guardian` NATS user + `FORGE_GUARDIANS`/`FORGE_DEFECTS` publisher grants)

```bash
sudo helm upgrade --install forge-jetstream \
  /home/lrocha/repos/homelab/src/resources/deploy/k8s/charts/forge-jetstream \
  --namespace cicd \
  -f /home/lrocha/repos/homelab/src/resources/deploy/k8s/environments/mission-control/forge-jetstream.yaml \
  --atomic

sudo kubectl -n cicd get secret forge-jetstream-guardian
```

Ensure JetStream `FORGE_GUARDIANS` stream and durable `main` / `rc` / `release` consumers exist (via `forge-jetstream-streams` sync Job or `forge-event-relay` stream check).

### 6. Provision Edge-Only Guardian Secrets & Runner `branch-guardian.token`

Create the dedicated edge-only GitHub token Secret (never reused from workspace-writer, github-observer, or github-ingress) and the independent runner dispatch Secret:

```bash
# Edge-only GitHub PAT/App token with repo ref read/write strictly for branch-guardian
sudo kubectl -n cicd create secret generic forge-branch-guardian-github-token \
  --from-file=token=/etc/homelab-forge/secrets/branch-guardian-github.token \
  --dry-run=client -o yaml | sudo kubectl apply -f -

# Independent scoped bearer token matching runner's branch-guardian.token
sudo kubectl -n cicd create secret generic forge-branch-guardian-dispatch \
  --from-file=token=/etc/homelab-forge/runner/branch-guardian.token \
  --dry-run=client -o yaml | sudo kubectl apply -f -
```

Restart `forge-runner` after placing `/etc/homelab-forge/runner/branch-guardian.token` (mode `0400`) and setting `FORGE_RC_SMOKE_CHART_DIR=/home/lrocha/repos/homelab/src/resources/deploy/k8s/charts/forge-rc-smoke` and `FORGE_RC_SMOKE_KUBECONFIG=/etc/rancher/k3s/k3s.yaml` in the runner environment:

```bash
sudo systemctl restart forge-agent-runner.service
```

### 7. Seed Initial `forge_kernel.branch_anchors` Rows (main, rc, release)

Resolve current commit OIDs and tree SHAs from git, then seed `branch_anchors` idempotently as `forge_coding_reconciler`:

```bash
MAIN_OID=$(git -C /home/lrocha/repos/homelab rev-parse refs/remotes/origin/main)
MAIN_TREE=$(git -C /home/lrocha/repos/homelab rev-parse "${MAIN_OID}^{tree}")
RC_OID=$(git -C /home/lrocha/repos/homelab rev-parse refs/remotes/origin/rc)
RC_TREE=$(git -C /home/lrocha/repos/homelab rev-parse "${RC_OID}^{tree}")

sudo kubectl -n database exec "$PG_POD" -- psql -X -w -U postgres -d forge_agent -v ON_ERROR_STOP=1 -c "
SET ROLE forge_coding_reconciler;
BEGIN;
SELECT pg_catalog.set_config('forge.kernel_owner', 'mission-control', true),
       pg_catalog.set_config('forge.kernel_boundary', 'internal', true);
INSERT INTO forge_kernel.branch_anchors
    (owner_id, project_alias, branch_tier, ref_name, healthy_oid, healthy_tree_sha, last_action)
VALUES
    ('mission-control', 'homelab', 'main',    'refs/heads/main',    '${MAIN_OID}', '${MAIN_TREE}', 'initialized'),
    ('mission-control', 'homelab', 'rc',      'refs/heads/rc',      '${RC_OID}',   '${RC_TREE}',   'initialized'),
    ('mission-control', 'homelab', 'release', 'refs/heads/release', '${RC_OID}',   '${RC_TREE}',   'initialized')
ON CONFLICT (owner_id, project_alias, branch_tier) DO NOTHING;
COMMIT;"
```

### 8. Build, Stage Owned Release PVC, and Deploy `forge-branch-guardian`

Build `forge-branch-guardian` (and updated `forge-runner` / `forge-k8s`) through the standard release pipeline so `/owned/latest/bin/forge-branch-guardian` is staged onto the `branch-guardian` owned PVC, then install the Helm release:

```bash
sudo helm upgrade --install forge-branch-guardian \
  /home/lrocha/repos/homelab/src/resources/deploy/k8s/charts/forge-runtime \
  --namespace cicd \
  -f /home/lrocha/repos/homelab/src/resources/deploy/k8s/environments/mission-control/forge-branch-guardian.yaml \
  --atomic

sudo kubectl -n cicd rollout status deployment/forge-branch-guardian --timeout=120s
```

### 9. Post-Deploy Verification

```bash
# Confirm pod readiness and non-root UID 10085 with automountServiceAccountToken=false
sudo kubectl -n cicd get pod -l app.kubernetes.io/name=forge-branch-guardian -o wide
sudo kubectl -n cicd logs deployment/forge-branch-guardian -c forge --tail=50

# Confirm drive.packet.notify@1 no longer returns 403 Unauthorized after principal enrollment
# (use the existing Drive packet smoke probe against runner /forge/v1/dispatch)

# Confirm host-firewall reconciler converges cleanly with the updated forge-k8s binary
sudo forge-k8s host-firewall-reconcile --config /etc/rancher/k3s/forge-k8s.yaml
```

---

Verdict: PASS
