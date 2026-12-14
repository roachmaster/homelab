# Q13 v3 results

Base revision `99fd186029ed289398edde831702bd6a24d38a31` on `feature/codex`. Verified source tree before this report `03c27f335db75aa6399674738dd0f57dc3f841b9`.

## Single-pod proxy and credentials

The proxy remains one pod with the existing `/run/forge-coordinator` socket. Its workspace wake policy allows TCP 443 to `140.82.112.0/20` and `192.30.252.0/22` alongside the existing broker and DNS rules. Workspace-control runs as UID 994 and GID 1000 and mounts the workspace read-only. The optional per-agent Opaque Secret projects only key `token` at `/run/forge-github/token` with mode `0440`. Admission confines the Secret mount to workspace-control, rejects cross-agent references and coverage selection of proxy egress, and preserves writable bundle staging at `/workspace/binaries`.

`setup-runner.sh` checks `/etc/homelab-forge/agent-runner/github-tokens/<agent>.token` and reports missing files while continuing. The pod lacked `codex.token`, `agy.token`, `grok.token`, and `muse.token`. Mission Control host availability is unverified. Check all four files on that host at cutover.

## Subjects and consumers

| Stream | Subject | Durable |
| --- | --- | --- |
| `FORGE_WORKSPACES` | `forge.workspaces.wake` | `<agent>` |
| `FORGE_WORKSPACES` | `forge.workspaces.pvc-ready.<agent>` | `pvc-ready-<agent>` |
| `FORGE_WORKSPACES` | `forge.workspaces.pr-ready.<agent>` | Source for `FORGE_GUARDIANS` |
| `FORGE_GUARDIANS` | `forge.guardian.main.pr-ready.<agent>` | `main-pr-ready` |
| `FORGE_GUARDIANS` | `forge.guardian.main.*` | `main` for the existing Order-2 path |

Each workspace principal can publish only its own two workspace event subjects and pull and settle its own workspace durables. The broker source preserves the agent and supplies the guardian route. The ordinary relay receives no grant for that route. The stream update preserves existing stream and durable state. The `main-pr-ready` durable has no installed handler in this slice. [NATS subject authorization](https://docs.nats.io/learn/security/authorization)

## Evidence and guardian gate

The version-1 `workspace.pvc-ready` envelope carries owner, project, agent, namespace, claim, lease UUID, assigned branch and immutable head SHA. `workspace.pr-ready` adds the work item UUID, PR number, candidate tree SHA, and two named references (`unit_test_run` and `component_test_report`). Each reference has `locator` and lowercase SHA-256 fields.

The implemented version-1 Stage 1 report shape requires `schema_version`, `policy_version`, `suite`, `execution_profile`, `result` (`passed` or `failed`), and `candidate_tree_sha`. The verifier identity comes from the authenticated artifact resolver. The gate checks the remote PR head, branch, base branch and tree, and then checks both artifacts for digest, schema, verifier, policy, suite, profile, result, and tree. Its accepted result carries the expected PR head SHA. On denial the PostgreSQL adapter can write a candidate-scoped `TransitionBlockDecision` with rule, policy, evidence pointer and exact resolution. Replaying the same decision reconciles against the existing row.

The remaining production flow needs the authenticated artifact resolver and active policy binding, the live guardian consumer, the SHA-checked GitHub merge, and the `merged` fact and Order-2 handoff. The current Order-2 configuration and receipt-based writer path are still active.

## Completion blockers

- The current coverage implementation Job mounts the checkout root and `.git` read-only and grants write access to the selected crate subpath. The normal writer completion path is under `worker/src/workspace_sync`, while the Q13 worker fence names `worker/src/proxy_agent/**`, which is absent on this base. Local commit completion, authoritative lease and Job UID handoff, and workspace-control push and PR reconciliation require an approved change at the owning seam. [Implementation Job](../../../src/resources/deploy/k8s/charts/forge-agent-coverage/templates/implementation.yaml)
- The v2 design established the evidence shape. It did not establish the installed producer, authenticated resolver, or prescribed Stage 1 policy binding for the two artifacts. The existing bundle-verification receipt is the current handoff.
- Kernel defect input for Q15. Migration 0090 defines `work_items`, `stage_facts` and `transition_block_decisions`. The checkout has no production writer that binds the coverage work item and lease to its Stage 1 candidate. The denial adapter requires an admitted Stage 1 row with the same owner, agent, commit and tree. Durable PVC-ready and PR-ready sequencing and the successful merged transition remain open. No migration was added.

## Final verification

All four requested suites ran in the pod with the task-specific Cargo cache and `--offline --no-fail-fast`.

| Command | Result |
| --- | --- |
| `cargo test --offline --manifest-path src/rust/runtime/Cargo.toml -p forge-work --features worker,publication --no-fail-fast` | 752 passed. Includes the event wire and Stage 1 check regressions. |
| `cargo test --offline --manifest-path src/rust/kernel/Cargo.toml -p forge-clients --all-features --no-fail-fast` | 131 passed. `concurrent_publication_leaves_one_complete_protected_report` was gated to a root runner with protected TMPDIR. |
| `cargo test --offline --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s -p forge-host --no-fail-fast -- --test-threads=1` | 364 passed and 22 opt-in tests ignored. A concurrent run had one runner loopback listener failure that did not recur in the serial rerun. |
| `cargo test --offline --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --test workspace_supervisor_chart --test static_helm_contract --no-fail-fast -- --include-ignored` | 12 passed. The baseline proxy render failed the same token-shape probe that passed on the candidate. |
| `cargo test --offline --manifest-path src/rust/runtime/Cargo.toml -p forge-postgres --lib feature_merge_block` | 1 passed. A socket-only PostgreSQL 16.14 check separately applied production migrations and grants and ran the exact denial INSERT as `forge_coding_reconciler`. It recorded both reasons and deduplicated the replay. |

The four `protected_jetstream` tests passed against a disposable NATS 2.15.3 broker using the release artifact verified by its published SHA-256. This covered cross-agent publish and pull denial, direct relay injection denial, and the guardian delivery after the broker transform. [NATS Server 2.15.3](https://github.com/nats-io/nats-server/releases/tag/v2.15.3)

The remaining 11 Helm-only targets were run with `--include-ignored`. They reported 23 passes and one baseline failure, `helm_renders_seven_owned_pvcs_database_ro_projection_and_stager_sidecars`. The baseline and candidate both rendered `forge-release-manual-projection` where the test expects `forge-workspace-local`. `tier4_live_k3s_smoke_deploy_verify_and_cleanup` was gated to live K3s. Admission evidence is from rendered policy and chart assertions.

Both existing `branch_guardian_postgres` integration tests executed on disposable PostgreSQL 16 with `FORGE_REQUIRE_DISPOSABLE_POSTGRES=1`. `kernel_enrollment_is_idempotent_with_zero_drift_and_gates_drive_packet_notify_admission` passed. `pg_guardian_store_exercises_real_0087_claim_settle_excise_defects_and_precheck` failed on its expected `forge.releases.ready` outbox subject at line 369. The same PostgreSQL execution reproduced that failure on the base revision. The Q13 commit-emission, replay-safe GitHub push and PR, guardian merge, and post-merge Order-2 acceptance paths remain unrun because their installed adapters are incomplete.

All four proxy Helm renders, the workspace supervisor and broker renders, `bash -n setup-runner.sh`, and `git diff --cached --check` passed. The Q13 Cargo target and checkout build outputs were removed before this verdict. The Cargo registry cache remains available.

Verdict: PARTIAL / BLOCKED. The ratified proxy infrastructure, broker topology, wire contract, Stage 1 decision logic and denial persistence are verified within the limits above. Q13 is incomplete and is not ready for cutover.
