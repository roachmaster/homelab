# Autonomous agent self-push, shared branch guardians (`main` / `rc` / `release`), and the `FORGE_DEFECTS` high-order repair loop

**Status: proposal, drafted 2026-12-10 at Leonardo's request against baseline
`ee58a1399edcca5fe5e2625ec973c2f9cab648a4`. Not implemented. This proposal
introduces the architecture specification, SQL contract, and six-slice rollout
plan only, with no new runtime binaries, JetStream streams, or database tables
activated by this document.**

Related references:

- [K3s event-stream delivery contract](../architecture/event-stream-delivery-contract.md)
- [External agent workflow](../architecture/external-agent-workflow.md)
- [Post-merge verification](../architecture/forge-post-merge-verification.md)
- [Single-front-door routing](../../.agents/skills/design-forge-front-door/SKILL.md)
- [Module stitch scaffold](../../.agents/skills/scaffold-forge-module/SKILL.md)

## 1. Outcome and problem statement

Forge runs four peer coding agents (`agy`, `codex`, `grok`, `muse`) in the `cicd`
namespace on isolated `64Gi` PVCs (`forge-<agent>-proxy-smoke-workspace`). On
baseline `ee58a139`:

1. **Headless agent Job pods cannot `git push` their own branches.** Every
   headless pod shape is blocked from pushing `refs/heads/feature/<agent>` to
   GitHub, leaving branch publication dependent on `muse` waking up inside its
   interactive workbench (`forge-muse-workbench`).
2. **Upper branches (`main`, `rc`, `release`) are not event-driven.**
   `refs/heads/rc` has zero automation on `main` today; `refs/heads/main` and
   `refs/heads/release` rely on host-side polling loops
   (`forge-publication-worker`, `forge-external-delivery`) or manual
   `forge-k8s` CLI invocations rather than cluster-native `forge_kernel` +
   JetStream events.
3. **High-order integration failures lack mechanical rollback and escalated
   repair gates.** When a commit passes unit or in-memory tests and breaks
   multi-service integration, there is no automated mechanism to excise the
   culprit back to the last known healthy commit, route a structured failure
   packet to a subscribable Defect Dead-Letter Queue (`FORGE_DEFECTS`), and
   force the agent's repair branch through out-of-memory testing before
   re-admission.

This proposal establishes:

- **Scoped autonomous self-push** for every agent's `forge-ws-*` writer Job onto
  `refs/heads/feature/<agent>` without giving raw LLM implementation containers
  live Git credentials or write access to upper branches.
- **Canonical four-stage branch progression**:
  `feature/<agent>` -> `main` -> `rc` (Release Candidate) -> `release`.
- **One parameterized `forge-branch-guardian` microservice** owning `main` and
  `rc` (plus `release` fast-forward promotion), notified via GitHub and internal
  push events over `POST /forge/v1/dispatch` and NATS JetStream.
- **Mechanical anchor rewind and coordinated `rc` -> `main` culprit excision**,
  paired with `forge_kernel.branch_anchors`, `forge_kernel.branch_defects`, and
  the `FORGE_DEFECTS` JetStream stream so agents subscribe to defects, fix them
  on `feature/<agent>`, and prove the fix in high-order live testing before
  re-entering `main`.
- **Six ordered standalone implementation slices**, sequenced immediately after
  `localhost/forge-base:latest` convergence and the `forge_k3s` declarative
  host-firewall reconciler.

## 2. Verified pod access audit on `ee58a139`

Direct inspection of `charts/forge-runtime`, `charts/forge-agent-coverage`,
`charts/forge-agent-workbench`, and `forge-work` explains why headless Jobs
cannot push today:

| Pod shape | UID and Linux capabilities | PVC mount scope | Git credentials and `NetworkPolicy` egress | Remote `git push` on `ee58a139` |
| --- | --- | --- | --- | --- |
| `forge-<agent>-coverage-implement-<N>` | `uid: 1000`, `drop: [ALL]`, `readOnlyRootFilesystem: true`, no SA token | Clones `homelab` into `coverage/<run>`; only `src/rust/<crate>` is RW | Zero Git secrets (LLM OAuth only in tmpfs); TCP `443` only to `/32` `x.ai` or `googleapis.com` IPs | **Blocked** (`agy` denies `command(*)`; `grok` exposes file tools only; no GitHub route) |
| `forge-<agent>-coverage-{baseline,verify}-<N>` | `uid: 1000`, `drop: [ALL]`, `readOnlyRootFilesystem: true`, no SA token | `homelab` or `coverage/<run>` RO; `coverage` RW for reports | Zero secrets; `egress: []` (100% air-gapped) | **Blocked** (offline by design) |
| `forge-ws-<32hex>` (`forge-workspace-job`) | `codex`/`grok`/`agy`: `uid: 1000` + `SYS_ADMIN`; `muse`: `uid: 0` + `privileged: true` | `subPath: homelab` RW; `/run/forge-reports` RW; `/run/forge-job` RO | Mounts `forge-workspace-git-reader` RO (`.netrc` `0444`); DNS + TCP `443` to `gitCidrs` (`[]` default) | **Blocked** (read-only `.netrc`; `writer_task.rs` exports a local v2 bundle only) |
| `forge-<agent>-proxy-smoke` | `workspace-control`: `uid: 994`; `smoke`: `uid: 1000`, `drop: [ALL]` | `workspace-control`: PG socket + turn sock; `smoke`: `/workspace` RO | `FORGE_WORKSPACES` consumer secret; egress only to `forge-jetstream:4222` and `kube-dns:53` | **Blocked** (RO workspace, zero Git auth, zero `443` egress) |
| `forge-{muse,codex}-workbench` | `codex`: `uid: 1000`, `drop: [ALL]`; `muse`: `uid: 0`, `privileged: true` | Full `64Gi` PVC (`homelab`, `coverage`, `home`, `binaries`) RW | Persistent `HOME=/workspace/home` + `allowPublicGit: true` (`0.0.0.0/0` TCP `443` and `22`) | **Allowed** (why `muse` has been pushing branches manually) |

Notably, `WorkspaceCheckout::publish_verified`
(`src/rust/runtime/forge-work/worker/src/workspace_sync/git_checkout.rs:659`)
already implements receipt-checked
`git push --quiet --force-with-lease=refs/heads/feature/<agent>:<expected>`,
but zero production binaries invoke it on `ee58a139`. Keeping LLM
`coverage-implement` pods unable to push directly remains the right security
boundary; wiring `FORGE_JOB_ACTION=publish` inside the supervisor-spawned
`forge-ws-*` writer Job gives every agent autonomous self-push scoped strictly
to `refs/heads/feature/<agent>`.

## 3. Canonical four-stage branch progression and testing orders

Branch promotion strictly follows **`feature/<agent>` -> `main` -> `rc` -> `release`**:

| Stage | Branch ref | Owning actor | Verification order and execution environment | Failure action |
| --- | --- | --- | --- | --- |
| 1 | `refs/heads/feature/<agent>` | Agent `forge-ws-*` writer Job (`FORGE_JOB_ACTION=publish`) | **Order 1 (Unit and Component)**: offline `CLONE_NEWNET` crate build, unit/component tests, `FakeIoClient` / `MemoryProcessClient` checks | Blocks branch push; agent repairs locally in worktree |
| 2 | `refs/heads/main` | `main` Branch Guardian (`FORGE_ROLE=branch-guardian`, `tier=main`) | **Order 2 (In-Memory and Embedded E2E)**: cross-crate saga E2E tests plus single-pod embedded NATS and embedded DB integration tests | Restores `refs/heads/main` via tree-exact revert commit to `H_main`; emits `FORGE_DEFECTS` (`tier=main`, `required_order=2`) |
| 3 | `refs/heads/rc` | `rc` Branch Guardian (`FORGE_ROLE=branch-guardian`, `tier=rc`) | **Order 3 (Out-of-Memory External and Browser E2E)**: disposable K3s namespace with real PostgreSQL 16 (migrations + role grants), real `nats-server -js`, microservice-to-microservice `NetworkPolicy` boundaries, and headless browser-to-backend Forge IDE E2E | CAS-resets `refs/heads/rc` to `H_rc`, emits `forge.guardian.main.excise` to clean `main`, and emits `FORGE_DEFECTS` (`tier=rc`, `required_order=3`) |
| 4 | `refs/heads/release` | `release` Promoter (`FORGE_ROLE=branch-guardian`, `tier=release`) | Provenance and `H_rc` qualifying receipt verification | Refuses CAS fast-forward; emits `FORGE_RELEASES` (`forge.releases.ready`) only on pass |

## 4. GitHub notification ingress into `POST /forge/v1/dispatch`

Per `src/resources/deploy/mission-control/agent-runner/README.md:160-166`, no
unauthenticated public webhook endpoint is added, and external ref notifications
are observational wake-ups rather than blind merge authority.

Ref updates enter `forge_kernel` through two deduplicated feeds converging on
`POST /forge/v1/dispatch` (`Forge-Destination: git.github.event.ingest`,
`Forge-Contract-Version: 1`):

1. **Zero-latency internal outbox emit**: When `forge-ws-*` (`publish`),
   `forge-mac-drive-worker`, or a Branch Guardian updates a remote ref, its
   settlement transaction writes `(repository, ref_name, before_oid, after_oid)`
   directly to `PgKernelStore` + `PgKernelOutbox`.
2. **External GitHub observer / HMAC adapter (`forge-github-observer`)**:
   - **Default LAN-safe outbound mode**: Polls GitHub's refs/events API with
     HTTP `If-None-Match` (`ETag`); `304 Not Modified` consumes zero GitHub API
     quota while detecting external PR merges or out-of-band pushes within 3-5
     seconds with zero inbound port forwarding.
   - **Optional private-tunnel webhook mode**: Terminates an edge tunnel on a
     `drop: [ALL]` translator pod that verifies `X-Hub-Signature-256` HMAC,
     `X-GitHub-Delivery` UUID idempotency, and a 16 KiB payload cap (matching
     `forge-ci-common::codec::MAX_WEBHOOK_BYTES`) before calling
     `POST /forge/v1/dispatch`.

On wakeup, the receiving Branch Guardian always runs `git fetch` and verifies
commit ancestry and tree SHA locally before staging or testing.

## 5. Shared `forge-branch-guardian` finite state machine

Both `main` and `rc` run the same deterministic Rust state machine in
`forge_work::branch_guardian` over injected `IoClient` ports (`GitRefPort`,
`SuiteRunnerPort`, `GuardianStorePort`).

### 5.1 Configuration and stage model

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BranchTier {
    Main,
    Rc,
    Release,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum VerificationOrder {
    UnitComponent = 1,
    MainEmbeddedE2e = 2,
    RcExternalBrowserE2e = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RewindMode {
    /// `git commit-tree <healthy_tree_sha> -p <head_oid>` + GraphQL CAS fast-forward.
    TreeExactRevertCommit,
    /// GraphQL `updateRef(expectedOid: staged_oid, oid: healthy_oid, force: true)`.
    CompareAndSwapReset,
    /// Fast-forward only when a verified `H_rc` receipt exists.
    FastForwardReceiptOnly,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GuardianStage {
    Admitted {
        candidate_oid: String,
        candidate_tree_sha: String,
        source_branch: String,
        author_agent: String,
        open_defect_id: Option<uuid::Uuid>,
        effective_order: VerificationOrder,
    },
    /// Executes BEFORE mutating `refs/heads/main` when `source_branch` has an open Order-3 defect.
    QuarantinePrecheck {
        defect_id: uuid::Uuid,
        candidate_oid: String,
        job_name: String,
    },
    RefStaged {
        previous_healthy_oid: String,
        previous_healthy_tree_sha: String,
        staged_oid: String,
        staged_tree_sha: String,
        effective_order: VerificationOrder,
    },
    Verifying {
        staged_oid: String,
        job_name: String,
        effective_order: VerificationOrder,
    },
    Bisecting {
        healthy_oid: String,
        remaining_commits: Vec<String>,
        probe_oid: String,
        job_name: String,
    },
    Rewinding {
        target_healthy_oid: String,
        target_healthy_tree_sha: String,
        culprit_oid: String,
        author_agent: String,
        failure_artifact_sha256: String,
        repro_target: String,
    },
    Promoted {
        new_healthy_oid: String,
        new_healthy_tree_sha: String,
    },
    Quarantined {
        restored_oid: String,
        restored_tree_sha: String,
        defect_id: uuid::Uuid,
    },
}
```

### 5.2 Deterministic transition table

| Current stage | Event | Guard | Next stage and atomic outbox effects |
| --- | --- | --- | --- |
| *(new turn)* | `CandidateObserved` | `after_oid == anchor.healthy_oid` or `tree_sha == anchor.healthy_tree_sha` | **No-op (Echo Suppression)**: ignores webhook echoes from promotions or tree-exact revert commits. |
| *(new turn)* | `CandidateObserved` | `source_branch` has open `branch_defects` row with `required_order > default_order` | `Admitted` -> `QuarantinePrecheck`: runs isolated Order-3 `rc-smoke` Job against `feature/<agent>` before touching `refs/heads/main`. |
| *(new turn)* | `CandidateObserved` | No elevated open defect on `source_branch` | `Admitted` -> `RefStaged`: CAS-updates `owned_ref`, records `active_candidate_oid` on `branch_anchors`. |
| `QuarantinePrecheck` | `PrecheckSettled(Pass)` | Order-3 receipt matches `candidate_oid` | `RefStaged`: high-order fix proven; proceeds with `main` staging. |
| `QuarantinePrecheck` | `PrecheckSettled(Fail)` | Order-3 repro still fails | `Quarantined`: `refs/heads/main` remains untouched; increments `repair_attempts` (or transitions defect to `unclaimed_pool`) and re-emits `FORGE_DEFECTS`. |
| `RefStaged` | `SuiteDispatched` | K3s Job UID recorded | `Verifying`: runs Order-2 suite on `main` or Order-3 suite on `rc`. |
| `Verifying` | `SuiteSettled(Pass)` | Receipt digest and `staged_oid` match | **`Promoted`**: advances `healthy_oid` and `healthy_tree_sha`, resolves linked `defect_id`, emits `forge.guardian.<next>.evaluate` (+ `forge.workspaces.wake` on `main`; `forge.releases.ready` on `release`). |
| `Verifying` | `SuiteSettled(Fail)` | 1 commit in `(healthy_oid..staged_oid]` | `Rewinding`: pins single commit as `culprit_oid`, stores failure bundle in `forge_kernel.artifacts`. |
| `Verifying` | `SuiteSettled(Fail)` | 2+ commits in `(healthy_oid..staged_oid]` | `Bisecting` -> `Rewinding`: binary-searches range to isolate exact breaking commit and `author_agent`. |
| *(new turn on `main`)* | `ExciseCulpritRequested` | Emitted by `rc` Guardian for `culprit_oid` | `Rewinding`: excises `culprit_oid` off `refs/heads/main` (section 7). |
| `Rewinding` | `RefRestored` | Remote `ls-remote` matches restored tree SHA | **`Quarantined`**: clears `active_candidate_oid`, upserts `branch_defects`, emits `forge.defects.<tier>.<agent>` (+ `forge.guardian.main.excise` when `tier == rc`). |

## 6. PostgreSQL schema (`0085_branch_guardian_and_defects.sql`)

Additive migration layered over `0083_fsm_event_kernel.sql` and
`0084_fsm_kernel_outbox_boundary_rls.sql`:

```sql
-- Migration 0085: Shared Branch Guardian anchors, Defect DLQ ledger, and lifecycle kinds.

ALTER TABLE forge_kernel.orchestrations
    DROP CONSTRAINT orchestrations_lifecycle_kind_check,
    ADD CONSTRAINT orchestrations_lifecycle_kind_check
        CHECK (lifecycle_kind IN (
            'coding_task',
            'peer_review',
            'ci_gate',
            'branch_guardian',
            'defect_repair',
            'release_promotion',
            'gpu_inference'
        ));

CREATE TABLE forge_kernel.branch_anchors (
    owner_id                text NOT NULL
                            CHECK (pg_catalog.octet_length(owner_id) BETWEEN 1 AND 128
                               AND pg_catalog.btrim(owner_id) <> ''),
    project_alias           text NOT NULL CHECK (project_alias ~ '^[A-Za-z0-9_.-]{1,64}$'),
    branch_tier             text NOT NULL CHECK (branch_tier IN ('main', 'rc', 'release')),
    ref_name                text NOT NULL
                            CHECK (ref_name IN ('refs/heads/main', 'refs/heads/rc', 'refs/heads/release')),
    healthy_oid             text NOT NULL CHECK (healthy_oid ~ '^[0-9a-f]{40}$'),
    healthy_tree_sha        text NOT NULL CHECK (healthy_tree_sha ~ '^[0-9a-f]{40}$'),
    healthy_receipt_sha256  text REFERENCES forge_kernel.artifacts (sha256),
    anchor_epoch            bigint NOT NULL DEFAULT 1 CHECK (anchor_epoch >= 1),
    active_turn_id          uuid REFERENCES forge_kernel.orchestrations (correlation_id),
    active_candidate_oid    text CHECK (active_candidate_oid IS NULL OR active_candidate_oid ~ '^[0-9a-f]{40}$'),
    last_action             text NOT NULL DEFAULT 'initialized'
                            CHECK (last_action IN ('initialized', 'promoted', 'rewound', 'excised_rollback')),
    updated_at              timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
    PRIMARY KEY (owner_id, project_alias, branch_tier),
    UNIQUE (owner_id, project_alias, ref_name),
    CHECK ((branch_tier = 'main'    AND ref_name = 'refs/heads/main')
        OR (branch_tier = 'rc'      AND ref_name = 'refs/heads/rc')
        OR (branch_tier = 'release' AND ref_name = 'refs/heads/release')),
    CHECK ((active_turn_id IS NULL) = (active_candidate_oid IS NULL))
);

CREATE TABLE forge_kernel.branch_defects (
    defect_id               uuid PRIMARY KEY,
    owner_id                text NOT NULL
                            CHECK (pg_catalog.octet_length(owner_id) BETWEEN 1 AND 128
                               AND pg_catalog.btrim(owner_id) <> ''),
    project_alias           text NOT NULL CHECK (project_alias ~ '^[A-Za-z0-9_.-]{1,64}$'),
    guardian_turn_id        uuid NOT NULL REFERENCES forge_kernel.orchestrations (correlation_id),
    excise_turn_id          uuid REFERENCES forge_kernel.orchestrations (correlation_id),
    failed_tier             text NOT NULL CHECK (failed_tier IN ('main', 'rc')),
    required_order          smallint NOT NULL CHECK (required_order IN (2, 3)),
    healthy_anchor_oid      text NOT NULL CHECK (healthy_anchor_oid ~ '^[0-9a-f]{40}$'),
    healthy_tree_sha        text NOT NULL CHECK (healthy_tree_sha ~ '^[0-9a-f]{40}$'),
    culprit_oid             text NOT NULL CHECK (culprit_oid ~ '^[0-9a-f]{40}$'),
    author_agent            text NOT NULL CHECK (author_agent IN ('agy', 'codex', 'grok', 'muse')),
    source_branch           text NOT NULL CHECK (source_branch ~ '^refs/heads/feature/(agy|codex|grok|muse)$'),
    repro_target            text NOT NULL CHECK (pg_catalog.octet_length(repro_target) BETWEEN 1 AND 256),
    failure_summary         text NOT NULL CHECK (pg_catalog.octet_length(failure_summary) BETWEEN 1 AND 4096),
    failure_artifact_sha256 text NOT NULL REFERENCES forge_kernel.artifacts (sha256),
    status                  text NOT NULL DEFAULT 'open'
                            CHECK (status IN (
                                'open',
                                'claimed',
                                'verifying_high_order',
                                'unclaimed_pool',
                                'resolved',
                                'escalated'
                            )),
    assigned_agent          text CHECK (assigned_agent IS NULL OR assigned_agent IN ('agy', 'codex', 'grok', 'muse')),
    lease_token             uuid,
    lease_expires_at        timestamptz,
    repair_attempts         smallint NOT NULL DEFAULT 0 CHECK (repair_attempts >= 0),
    max_attempts            smallint NOT NULL DEFAULT 3 CHECK (max_attempts BETWEEN 1 AND 5),
    no_progress_streak      smallint NOT NULL DEFAULT 0 CHECK (no_progress_streak BETWEEN 0 AND 2),
    last_attempt_tree_sha   text CHECK (last_attempt_tree_sha IS NULL OR last_attempt_tree_sha ~ '^[0-9a-f]{40}$'),
    resolved_by_oid         text CHECK (resolved_by_oid IS NULL OR resolved_by_oid ~ '^[0-9a-f]{40}$'),
    created_at              timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
    updated_at              timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
    resolved_at             timestamptz,
    UNIQUE (owner_id, project_alias, failed_tier, culprit_oid),
    CHECK ((failed_tier = 'main' AND required_order = 2)
        OR (failed_tier = 'rc'   AND required_order = 3)),
    CHECK ((status = 'resolved') = (resolved_at IS NOT NULL AND resolved_by_oid IS NOT NULL)),
    CHECK (
        (status = 'claimed' AND assigned_agent IS NOT NULL AND lease_token IS NOT NULL AND lease_expires_at IS NOT NULL)
        OR (status <> 'claimed' AND lease_token IS NULL AND lease_expires_at IS NULL)
    )
);

CREATE INDEX branch_defects_branch_quarantine_idx
    ON forge_kernel.branch_defects (owner_id, project_alias, source_branch, required_order DESC)
    WHERE status IN ('open', 'claimed', 'verifying_high_order', 'unclaimed_pool');

CREATE INDEX branch_defects_claimable_idx
    ON forge_kernel.branch_defects (owner_id, status, assigned_agent, created_at)
    WHERE status IN ('open', 'claimed', 'unclaimed_pool');

ALTER TABLE forge_kernel.branch_anchors ENABLE ROW LEVEL SECURITY;
ALTER TABLE forge_kernel.branch_defects ENABLE ROW LEVEL SECURITY;

CREATE POLICY branch_anchors_internal_isolation ON forge_kernel.branch_anchors
    USING (
        owner_id = pg_catalog.current_setting('forge.kernel_owner', true)
        AND pg_catalog.current_setting('forge.kernel_boundary', true) = 'internal'
    )
    WITH CHECK (
        owner_id = pg_catalog.current_setting('forge.kernel_owner', true)
        AND pg_catalog.current_setting('forge.kernel_boundary', true) = 'internal'
    );

CREATE POLICY branch_defects_internal_isolation ON forge_kernel.branch_defects
    USING (
        owner_id = pg_catalog.current_setting('forge.kernel_owner', true)
        AND pg_catalog.current_setting('forge.kernel_boundary', true) = 'internal'
    )
    WITH CHECK (
        owner_id = pg_catalog.current_setting('forge.kernel_owner', true)
        AND pg_catalog.current_setting('forge.kernel_boundary', true) = 'internal'
    );

REVOKE ALL ON forge_kernel.branch_anchors, forge_kernel.branch_defects FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON forge_kernel.branch_anchors, forge_kernel.branch_defects
    TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_pg_proxy;
```

## 7. Coordinated `rc` <-> `main` rollback, `FORGE_DEFECTS`, and front-door routes

### 7.1 JetStream streams and subjects

- `FORGE_GUARDIANS`: `forge.guardian.main.*`, `forge.guardian.rc.*`,
  `forge.guardian.release.*`
- `FORGE_DEFECTS`: `forge.defects.main.<agent|unclaimed>`,
  `forge.defects.rc.<agent|unclaimed>`

### 7.2 Coordinated rollback when a defect passes `main` and fails `rc`

1. **`rc` rewind and dual outbox commit**: `rc` Guardian CAS-resets
   `refs/heads/rc` back to `H_rc`, inserts `forge_kernel.branch_defects`
   (`failed_tier = 'rc'`, `required_order = 3`), and atomically inserts two
   `forge_kernel.outbox` rows:
   - `FORGE_GUARDIANS` / `forge.guardian.main.excise` carrying
     `(defect_id, culprit_oid, rc_healthy_oid, rc_healthy_tree_sha, author_agent)`
   - `FORGE_DEFECTS` / `forge.defects.rc.<author_agent>` carrying
     `(defect_id, culprit_oid, healthy_anchor_oid, source_branch, repro_target, failure_artifact_sha256, attempt_remaining)`
2. **`main` culprit excision**:
   - **Tip case (`main` HEAD == `culprit_oid`)**: `main` Guardian synthesizes
     `R1 = git commit-tree <rc_healthy_tree_sha> -p <culprit_oid>` (conflict-free
     by construction), CAS fast-forwards `refs/heads/main` to `R1`, updates
     `branch_anchors('main')` (`last_action = 'excised_rollback'`), and emits
     `FORGE_WORKSPACES` (`forge.workspaces.wake`). When `rc` observes `R1`,
     `R1.tree_sha == rc.healthy_tree_sha` suppresses any redundant Order-3 rerun.
   - **Post-commit case (innocent `C2` landed after `culprit_oid`)**: `main`
     Guardian attempts an in-memory `git merge-tree --write-tree` revert of
     `culprit_oid` atop `C2` and verifies Order-2 embedded E2E; if `C2` coupled
     to `culprit_oid`, `main` falls back to `commit-tree <rc_healthy_tree_sha> -p <C2>`
     and wakes `C2`'s author to re-submit cleanly atop `R1`.
3. **High-order quarantine ratchet on repair**: The author agent claims the
   `FORGE_DEFECTS` ticket, applies the fix plus a regression test on
   `refs/heads/feature/<agent>`, and self-pushes. `main` Guardian sees the open
   `required_order = 3` row on `branch_defects` and runs `QuarantinePrecheck`
   (the full disposable Order-3 `rc-smoke` Job) against `feature/<agent>`
   *before* merging onto `main`.

### 7.3 Single front-door destinations (`POST /forge/v1/dispatch`)

| `Forge-Destination` (`@1`) | Authorized principal | Purpose |
| --- | --- | --- |
| `git.github.event.ingest` | `forge_github_observer` | Deduplicate `(ref_name, after_oid)` and enqueue guardian evaluation wakeup |
| `guardian.turn.claim` | `forge_branch_guardian` | Lease `branch_anchors` turn for `main`, `rc`, or `release` |
| `guardian.turn.settle` | `forge_branch_guardian` | Commit `Promoted` or `Quarantined`, update `branch_anchors`, emit outbox wakeups |
| `defect.dlq.claim` | `forge_coding_worker` | Lease next `open` or `unclaimed_pool` defect for `<agent>` |
| `defect.dlq.settle` | `forge_coding_worker` | Record repair commit on `feature/<agent>` or escalate spent budget to `unclaimed_pool` |

## 8. Ordered six-slice rollout and four-agent delegation matrix

Slices execute strictly in dependency order on top of staged `forge_kernel`
(`0083`-`0084`) and Drive Packet Slices A/B. Every slice requires a non-author
peer review (`codex` / `agy` / `grok` / `muse`) before merge:

| Order | Slice ID | Suggested owner -> reviewer | Scope summary | Exit gate |
| --- | --- | --- | --- | --- |
| 1 | `slice-1-forge-base-latest` | `codex` -> `agy` | Permit `localhost/forge-base:latest` in `forge-k8s` (`base_image/lifecycle.rs`, `verify/contract.rs`) and 9 Helm guards across 7 charts (keep 3P images version-tagged and `@sha256:` banned); flip `forge-image-gc` `cronjob.yaml:19` to `imagePullPolicy: Never`; converge 21 Mission Control overlays + `keepImages` + 8 `*_contract.rs` tests | `cargo test -p forge-k8s` + Helm lint/template contract tests green |
| 2 | `slice-2-forge-k3s-host-firewall` | `grok` -> `codex` | Add `nftables` (`nft`) to `forge-base`; build `forge-k8s::host_firewall` + `forge-host-firewall` (`ProcessOps` `IoClient`, self-lockout guard, `ip`/`inet` shadow cleanup, counter-blind `nft --json` diff, atomic `nft -f -`); add `host-firewall` role + `charts/forge-host-firewall` (`192.168.4.95` -> TCP `6443, 10250`, `NET_ADMIN`, `ValidatingAdmissionPolicy`) | `forge-k8s` unit + `forge-scene` BDD + `check-process-exec` green; `mac-mini` lease verified across ruleset reload |
| 3 | `slice-3-agent-self-push-and-github-ingress` | `agy` -> `codex` | Wire `FORGE_JOB_ACTION=publish` in `forge-workspace-job` to `WorkspaceCheckout::publish_verified` (`git_checkout.rs:659`); mount `forge-workspace-git-writer` in immutable `forge-<agent>-writer` `PodTemplate`; set `workspaceSupervisor.gitCidrs`; configure GitHub Rulesets protecting `main`/`rc`/`release`; add `forge-github-observer` (`ETag`/HMAC) -> `git.github.event.ingest` | All 4 agents push `refs/heads/feature/<agent>` via `forge-ws-*` Jobs with zero workbench intervention |
| 4 | `slice-4-branch-guardian-main` | `codex` -> `grok` | Add `0085_branch_guardian_and_defects.sql`; provision `FORGE_GUARDIANS` and `FORGE_DEFECTS` streams; implement `forge_work::branch_guardian`, `guardian.turn.{claim,settle}`, and `FORGE_ROLE=branch-guardian`; deploy `main` Guardian (`MainEmbeddedE2e` + `TreeExactRevertCommit` + `FORGE_WORKSPACES` wake) | PG16 integration + embedded E2E promotion and induced-defect rollback into `FORGE_DEFECTS` green |
| 5 | `slice-5-rc-and-release-guardians` | `muse` -> `codex` | Build disposable K3s `charts/forge-rc-smoke` Job (live PG16, live `nats-server -js`, microservices across `NetworkPolicy`, headless browser-to-backend Forge IDE E2E); deploy `rc` Guardian (`CompareAndSwapReset` + `forge.guardian.main.excise`) and `release` Promoter (`refs/heads/release` CAS + `FORGE_RELEASES`) | Full `feature/*` -> `main` -> `rc` -> `release` forward pass + induced `rc` failure excising `main` proven in K3s |
| 6 | `slice-6-defect-dlq-agent-ratchet` | `agy` -> `grok` | Implement `defect.dlq.{claim,settle}` and agent consumers for `forge.defects.*.<agent>` + `unclaimed`; enable `Main` Guardian `QuarantinePrecheck` (forcing Order-3 `rc-smoke` before re-admitting an `rc` defect branch); retire host `forge-publication-worker` poll loop | Induced Order-3 defect auto-claimed on `feature/<agent>`, blocked until Order-3 repro passes, then promoted cleanly through `main` -> `rc` -> `release` |
