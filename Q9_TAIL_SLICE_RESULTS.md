# Q9 Tail Defect Slice — Stager & Owned-Tree Hardening Results

- **Base revision (`origin/main`):** `8286d7e187eca91dcf3dbeaaf091830e5f7af5f0` (`Merge pull request #214 from roachmaster/feature/muse`)
- **Substantive commits (`origin/main..HEAD`):**
  1. `9ca0c30e5` — `forge-k8s: preserve empty release dirs and self-prime owned trees on first boot`
  2. `36c1b5b90` — `forge-jetstream: admit cross-namespace runtime stagers in broker isolation policy`
  3. `f728f690b` — `forge-clients/forge-k8s: confirm-and-adopt live JetStream task consumers during configure`
- **Toolchain:** `rustc 1.97.1 (8bab26f4f 2026-07-14)`, `cargo 1.97.1 (c980f4866 2026-06-30)`, `helm v4.3.2+g8346aaa`
- **Scope / publication state:** 12 files changed strictly within the stager, JetStream configure, and `forge-runtime` / `forge-jetstream` chart + test fence. No SQL migrations, no live-cluster changes, not pushed.

---

## 1. Defect (1) — Empty-Lib Drop

### Root Cause
`GlobalReleasePublisher::publish_pvc_bundle` always prepares `releases/<v>/{bin,lib,abi}`. For statically linked releases whose role slice contains no `lib/*` files (such as release `000005` on `event-relay`), `releases/<v>/lib` is an empty directory. `OwnedPvcStager::stage_release_with_hook` previously created only `parent()` directories of manifest-listed files, dropping `versions/<v>/lib` (and any other empty directories from the source release tree). `stage-owned-libraries` (`cp -a --no-preserve=ownership -- /owned/latest/lib /opt/forge/runtime/lib`) then failed with `ENOENT`.

### Fail-First Evidence
Running the new regression test `staging_preserves_empty_lib_and_other_empty_dirs_for_stage_owned_libraries` against unmodified `stager.rs` (`8286d7e18`):
```text
thread 'runtime_release::distribution::stager::tests::staging_preserves_empty_lib_and_other_empty_dirs_for_stage_owned_libraries' panicked at forge-k8s/src/runtime_release/distribution/stager_tests.rs:1280:9:
expected preserved empty directory at /tmp/forge-stager-empty-dirs-5952-0/owned/versions/000005-eeeeeeee/lib
test result: FAILED. 0 passed; 1 failed; 0 ignored
```

### Fix & Verification
- Added `ReleaseArtifactSource::list_empty_dirs(&self, version)` (defaulting to `["lib"]` for remote/minimal sources) and implemented recursive symlink-safe empty-directory discovery on `GlobalPvcArtifactSource`.
- `OwnedPvcStager` validates every discovered empty directory path, always includes `"lib"`, and creates them with mode `0o2775` and `owned_dir_gid` during both fresh staging and reused-version staging.
- Regression test `staging_preserves_empty_lib_and_other_empty_dirs_for_stage_owned_libraries` publishes a release with empty `lib/` and an additional empty directory `share/empty-extra`, stages it, verifies both empty directories exist with mode `0o2775` and target GID, and executes the exact `runtime.yaml` `stage-owned-libraries` command (`/usr/bin/cp -a --no-preserve=ownership -- <owned>/latest/lib <runtime>/lib`) via `ProcessService` with exit code `0`.

---

## 2. Defect (2) — First-Boot Owned-Tree Priming

### Root Cause
When a pod with `release.owned: true` and `ownedRelease.stager.enabled: true` boots against an empty `/owned` PVC, `stage-owned-release` immediately failed on missing `/owned/latest/bin/<role>`, and `forge-service-stager`'s startup `recover_pending_rotation()` repair walk failed with `EPERM` on `chown` if `/owned` was not pre-chowned to `<role_uid>:10082` mode `02775`.

### Fail-First Evidence
Running the new chart contract test `helm_renders_self_priming_first_boot_init_for_non_guardian_stagers_and_leaves_guardian_unchanged` against unmodified `runtime.yaml` (`8286d7e18`):
```text
thread 'helm_renders_self_priming_first_boot_init_for_non_guardian_stagers_and_leaves_guardian_unchanged' panicked at forge-k8s/tests/owned_pvc_stager_chart.rs:376:36:
forge-portal.yaml missing initContainer prime-owned-release
test result: FAILED. 0 passed; 1 failed; 0 ignored
```

### Fix & Verification
- Implemented `OwnedPvcStager::prime_first_boot(&self, source, target_uid) -> Result<PrimeOutcome, K8sError>` in `stager.rs` and wired `forge-service-stager --prime-first-boot` in `src/bin/forge-service-stager.rs` (reading `FORGE_STAGER_OWNED_UID` and `FORGE_STAGER_OWNED_GID`, defaulting GID to `10082`, with zero NATS or dispatch credentials required).
- Starting from an empty or absent owned root, `prime_first_boot` verifies the active global release (`latest.json` + `manifest.json` + every role artifact SHA-256 + `AbiManifest`), stages `versions/<v>/` (including preserved empty dirs and in-version `active.json`), creates `latest -> versions/<v>`, `previous -> versions/<v>`, and `active.json -> latest/active.json`, and aligns ownership (`target_uid:owned_dir_gid`) and `0o2775` directory modes across the entire tree. When `/owned` is already primed, a second boot returns `PrimeOutcome::AlreadyPrimed` as a zero-mutation no-op.
- Updated `forge-runtime/templates/runtime.yaml` (without modifying `values.yaml`, preserving `checksum/config`) to order `stage-service-stager` -> `prime-owned-release` -> `stage-owned-release` -> `stage-owned-libraries` for all local-PVC stager roles except `branch-guardian`, declaring `FORGE_STAGER_OWNED_UID: {{ $uid }}`, `FORGE_STAGER_OWNED_GID: "10082"`, and minimal `CHOWN`/`DAC_OVERRIDE`/`FOWNER` capabilities on the `prime-owned-release` initContainer while keeping `forge-branch-guardian` **byte-identical**.
- Verified by `first_boot_priming_populates_empty_owned_tree_with_full_layout_and_second_boot_is_noop` (empty dir, absent dir, uid/gid/02775 checks, second-boot no-op even after v2 publication, boot repair, and subsequent v1->v2 stage rotation), `parse_id_str_parses_numeric_ids_and_rejects_invalid_values`, and `helm_renders_self_priming_first_boot_init_for_non_guardian_stagers_and_leaves_guardian_unchanged`.

---

## 3. Defect (3) — Cross-Namespace Stager Policies

### Root Cause
PR #213 added cross-namespace JetStream TCP 4222, kube-dns UDP/TCP 53, and runner-dispatch TCP egress to `forge-runtime/templates/network.yaml`, but `forge-jetstream/templates/broker.yaml` (`NetworkPolicy/forge-jetstream-isolation`) only permitted same-namespace (`cicd`) `forge.thedevex.com/jetstream-client: "true"` pods and legacy `forge-release-<role>` pods. Cross-namespace runtime stager pods (`mission-control/forge-portal`, `mission-control/forge-mcp`, `mission-control/forge-source-agent`, `database/forge-pg-proxy`) were denied ingress to `forge-jetstream` on TCP 4222.

### Fail-First Evidence
Running the new contract test `cross_namespace_stagers_match_both_runtime_egress_and_broker_ingress` against unmodified `broker.yaml` (`8286d7e18`):
```text
thread 'cross_namespace_stagers_match_both_runtime_egress_and_broker_ingress' panicked at forge-k8s/tests/ci_planner_stager_egress_contract.rs:667:5:
forge-jetstream-isolation missing cross-namespace runtime stager ingress peer for mission-control/forge-portal (role=portal)
forge-jetstream-isolation missing cross-namespace runtime stager ingress peer for mission-control/forge-mcp (role=mcp)
forge-jetstream-isolation missing cross-namespace runtime stager ingress peer for mission-control/forge-source-agent (role=source-agent)
forge-jetstream-isolation missing cross-namespace runtime stager ingress peer for database/forge-pg-proxy (role=pg-proxy)
test result: FAILED. 0 passed; 1 failed; 0 ignored
```

### Fix & Verification
- Extended `forge-jetstream/templates/broker.yaml` (`NetworkPolicy/forge-jetstream-isolation`) to admit each cross-namespace runtime stager pod (`ne $target.namespace "cicd"`) via narrow `namespaceSelector` + `podSelector` matching `{app.kubernetes.io/name: "forge-<role>", forge.thedevex.com/role: "<role>", forge.thedevex.com/jetstream-client: "true"}` on TCP 4222.
- Verified both sides of the wire in `ci_planner_stager_egress_contract.rs` (`4 passed, 0 failed`) and `release_subscriber_manifest.rs` (`2 passed, 0 failed` with `--include-ignored`).

---

## 4. Defect (4) — JetStream-Configure Task-Consumer Drift

### Root Cause
In `forge-clients/src/jetstream.rs` (`ensure_consumer`), `max_deliver: None` (`task_max_deliver: null` in `forge-jetstream-streams.yaml`) strictly required `actual.max_deliver == -1`, rejecting both live-bounded `FORGE_TASKS` consumers (`actual.max_deliver > 0`) and NATS JSON omitted-default unlimited consumers (`actual.max_deliver == 0`), and `update_consumer` confirmation did not perform a `consumer_info` read-back if the immediate update response was stale.

### Fail-First Evidence
Running the new contract test `mission_control_jetstream_configure_accepts_live_shaped_task_consumers_and_is_idempotent` against unmodified `forge-clients/src/jetstream.rs` (`8286d7e18`):
```text
thread 'mission_control_jetstream_configure_accepts_live_shaped_task_consumers_and_is_idempotent' panicked at forge-k8s/tests/jetstream_configure_contract.rs:128:10:
jetstream-configure must accept live-shaped FORGE_TASKS consumers: NotReady("JetStream consumer delivery limit drift failed")
test result: FAILED. 1 passed; 1 failed; 0 ignored
```

### Fix & Verification
- Updated `ensure_consumer` in `src/rust/kernel/forge-clients/src/jetstream.rs`:
  - When `max_deliver` is `None` (`task_max_deliver: null`), confirms and adopts live unlimited (`-1` or `0`) and pre-existing live finite bounds without loosening or failing.
  - When `max_deliver` is `Some(desired)` (e.g., `FORGE_ORCHESTRATOR` `Some(5)`), upgrades any unlimited consumer (`actual.max_deliver <= 0`) in place, confirms via `updated.config.max_deliver == desired` with `driver.consumer_info` read-back fallback before failing with `"unconfirmed task delivery limit"`, and still rejects conflicting explicit finite bounds (`"consumer delivery limit drift"`).
  - Accepts both single `filter_subject` and NATS 2.10+ single-entry `filter_subjects` representations.
- Added live-shaped NATS 2.15 consumer fixture tests (`seed_live_consumer` with `name`, `ack_wait: 30s`, `max_waiting: 512`, `max_deliver: 5 / 0 / -1`, `filter_subjects` list, and stale-response read-back) in `forge-k8s/tests/jetstream_configure_contract.rs` (running the checked-in `forge-jetstream-streams.yaml` twice to prove clean exit and idempotence) and `forge-clients/src/jetstream_tests.rs`.

---

## 5. Rendered-Diff Evidence Across All 33 Mission-Control Overlays

Compared `helm template` before (`8286d7e18`) and after (`f728f690b`) using the same chart/release/namespace inputs as `iac_alignment_contract.rs`. A second baseline render identified nondeterministic generated Secret lines, which were normalized by field.

| Overlay | Rendered change |
| --- | --- |
| `forge-agy-coverage.yaml` | Byte-identical |
| `forge-agy-proxy-smoke.yaml` | Byte-identical |
| `forge-base.yaml` | Byte-identical |
| `forge-branch-guardian.yaml` | **Byte-identical** (`cmp -s` exit 0, zero normalization) |
| `forge-cargo-target-gc.yaml` | Byte-identical |
| `forge-ci.yaml` | Added `prime-owned-release` initContainer (`10080:10082`, ordered after `stage-service-stager` and before `stage-owned-release`); NetworkPolicy byte-identical; 2 random Secret fields normalized |
| `forge-codex-coverage.yaml` | Byte-identical |
| `forge-codex-proxy-smoke.yaml` | Byte-identical |
| `forge-codex-workbench.yaml` | Byte-identical |
| `forge-event-relay.yaml` | Added `prime-owned-release` initContainer (`10081:10082`); NetworkPolicy byte-identical |
| `forge-github-ingress.yaml` | Identical after normalizing 3 random Secret fields |
| `forge-github-observer.yaml` | Added `prime-owned-release` initContainer (`10083:10082`); NetworkPolicy byte-identical |
| `forge-grok-coverage.yaml` | Byte-identical |
| `forge-grok-proxy-smoke.yaml` | Byte-identical |
| `forge-host-firewall.yaml` | Byte-identical |
| `forge-image-gc.yaml` | Byte-identical |
| `forge-jetstream-streams.yaml` | Byte-identical JetStream command input |
| `forge-jetstream.yaml` | Added exactly 4 cross-namespace runtime stager ingress peers in `NetworkPolicy/forge-jetstream-isolation` (`mission-control/forge-portal`, `mission-control/forge-mcp`, `mission-control/forge-source-agent`, `database/forge-pg-proxy` on TCP 4222); 21 random Secret fields normalized |
| `forge-mac-egress.yaml` | Byte-identical |
| `forge-mcp.yaml` (checked-in / stager-enabled) | Checked-in: Byte-identical. With `stager.enabled=true`: gains `prime-owned-release` (`988:10082`) + exact 3-rule NetworkPolicy (`cicd/forge-jetstream` TCP 4222, `kube-dns` UDP/TCP 53, `192.168.4.162/32` TCP 18083) |
| `forge-muse-proxy-smoke.yaml` | Byte-identical |
| `forge-muse-workbench.yaml` | Byte-identical |
| `forge-owned-release-claims.yaml` | Byte-identical |
| `forge-pg-proxy.yaml` (checked-in / stager-enabled) | Checked-in: Identical after normalizing 1 random Secret field. With `stager.enabled=true`: gains `prime-owned-release` (`10080:10082`) + exact 3-rule NetworkPolicy (`cicd/forge-jetstream` TCP 4222, `kube-dns` UDP/TCP 53, `192.168.4.162/32` TCP 18083) |
| `forge-pod-gc.yaml` | Byte-identical |
| `forge-portal.yaml` (checked-in / stager-enabled) | Checked-in: Byte-identical. With `stager.enabled=true`: gains `prime-owned-release` (`996:10082`, with `global-release-web` RO) + exact 3-rule `policyTypes: [Egress]` NetworkPolicy (`cicd/forge-jetstream` TCP 4222, `kube-dns` UDP/TCP 53, `192.168.4.162/32` TCP 18083) |
| `forge-release-orchestrator.yaml` | Byte-identical |
| `forge-release-ref-access.yaml` | Byte-identical SQL workflow input |
| `forge-source-agent.yaml` (checked-in / stager-enabled) | Checked-in: Byte-identical. With `stager.enabled=true`: gains `prime-owned-release` (`999:10082`) + exact 3-rule NetworkPolicy (`cicd/forge-jetstream` TCP 4222, `kube-dns` UDP/TCP 53, `192.168.4.162/32` TCP 18083) |
| `forge-workspace-supervisor.yaml` | Byte-identical |
| `mcp-postgres.yaml` | Identical after normalizing 2 random Secret fields |
| `postgres-manager.yaml` | Identical after normalizing 3 random Secret fields |
| `postgres16.yaml` | Byte-identical |

---

## 6. Final Verification Evidence (on committed `HEAD` `f728f690b`)

| Check | Result |
| --- | --- |
| `CARGO_TARGET_DIR=/tmp/target-q9-tail-slice cargo test --offline --locked --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --no-fail-fast` | **224 passed, 0 failed, 21 ignored** across 46 test summaries (`iac_alignment_contract` 2/2 passed, `ci_planner_stager_egress_contract` 4/4 passed, `owned_pvc_stager_chart` 3/3 non-ignored passed, `jetstream_configure_contract` 2/2 passed, `stager::tests` 12/12 passed, `forge-service-stager` bin 5/5 passed) |
| `CARGO_TARGET_DIR=/tmp/target-q9-tail-slice cargo test --offline --locked --manifest-path src/rust/kernel/Cargo.toml -p forge-clients --features jetstream,test-doubles --no-fail-fast` | **10 passed, 0 failed, 0 ignored** (9 unit tests + 1 loopback mock-NATS integration test) |
| `CARGO_TARGET_DIR=/tmp/target-q9-tail-slice cargo test --offline --locked --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --test release_subscriber_manifest -- --include-ignored` | **2 passed, 0 failed** |
| `CARGO_TARGET_DIR=/tmp/target-q9-tail-slice cargo check --offline --locked --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --bins` | **PASS (exit 0)**, zero warnings in modified files |
| `rustfmt --edition 2021 --check` on all 10 modified/added Rust files | **PASS (exit 0)** |
| `git diff --check` | **PASS (exit 0)** |
| `make check-process-exec` | **PASS (0 errors across 2448 files)** |
| `cmp -s` baseline vs after `forge-branch-guardian.yaml` render | **PASS (byte-identical)** |

### Build Output Cleanup
- Removed `/tmp/target-q9-tail-slice` and `/workspace/homelab/src/rust/target` (verified absent: zero `target/` directories remain under `/workspace/homelab`).
- Preserved shared `CARGO_HOME` (`/workspace/coverage/cargo`).

Verdict: PASS
