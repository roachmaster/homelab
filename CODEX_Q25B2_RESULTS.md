# Q25b continuation

Branch `feature/codex`, base `6f36bfa1a`, verified tip `ce965beed`.
The Step 1–6 working files matched `CODEX_Q25B_RESULTS.md`. The original
brief was absent at the supplied path. The prior record, saved renders and
Git's base renderer supplied the continuation inputs. The dispatcher was
the only additional source edit.

## Step 1 — Writer launch

- Deleted `src/resources/deploy/mission-control/agent-driver/forge-job-launch.py`.
  Added `agent_job.rs`, `agent-job.yaml`, `agent-job-closing-rules.md`, and
  `operator_process.rs` under `src/rust/infrastructure/forge-k8s/src/k3s/`.
  Updated that directory's `mod.rs`. The dispatcher path below is shared
  with Step 4.
- The launcher unit tests passed 2 of 2 in the K8s suite. Both tracked-path
  and filesystem searches for `forge-job-launch.py` returned zero matches
  (absence assertions exit 0, 2 passed).
- Commands run with the freshly built executable:

  ```text
  forge-k8s agent-job launch --agent codex --job forge-codex-q25b-sample --brief /workspace/tmp/q25b/brief.md --results CODEX_Q25B_RESULTS.md --ref branch --dry-run
  forge-k8s agent-job launch --agent agy --job forge-agy-q25b-sample --brief /workspace/tmp/q25b/brief.md --results CODEX_Q25B_RESULTS.md --ref main --dry-run
  ```

  Each exited 0 and emitted a ConfigMap with the brief and a `batch/v1`
  Job named `forge-codex-q25b-sample` or `forge-agy-q25b-sample`. Stderr
  was empty. `python3 /workspace/tmp/q25b2/compare-writer.py /workspace/tmp/target-q25b2/debug/forge-k8s`
  exited 0 (2 agent cases passed, 0 failed). Both Job manifests matched
  the Git-base renderer after normalizing the documented name quoting,
  local image tag and pull policy, and shell prologue. Both appended
  closing rules matched exactly. The Codex output also matched the
  saved Q25b render byte-for-byte.
- Full render outputs are in `/workspace/tmp/q25b2/writer-codex.yaml` and
  `/workspace/tmp/q25b2/writer-agy.yaml`. SHA-256 values are
  `6cdb488e28f3cb64f0ebdcd38f91a022e72fc3d115ced7e05d7776928b3c46da`
  and `8c311e108f5f4169addc2fddf3064a1828356c3121601a4339ccae73a796d4a5`,
  respectively.

## Step 2 — Publisher claim

- Added `src/resources/deploy/k8s/charts/forge-runtime-build/templates/release-claims.yaml`.
- `helm template forge-release-publisher src/resources/deploy/k8s/charts/forge-runtime-build -n cicd --set role=release-publisher,image=localhost/forge-base:latest,sourceCommit=6f36bfa1a5da78206ef744ac8862c71678fc41d8,sourcePath=/mnt/data/homelab-build/q25b/source,outputPath=/mnt/data/homelab-build/q25b/output,publisher.promotionSeq=1,publisher.abiEpoch=1,publisher.minCompatibleAbiEpoch=1,publisher.dispatchOrigin=http://runner.example`
  and `cmp /workspace/tmp/q25b/publisher.yaml /workspace/tmp/q25b2/publisher.yaml`
  each exited 0 (1 render and 1 comparison passed). The focused chart
  contracts passed 2 of 2 publisher tests.

## Step 3 — Dispatch Secret and runner refresh

- Updated `src/resources/deploy/mission-control/agent-runner/setup-runner.sh`
  and `src/resources/deploy/k8s/charts/forge-runtime-build/templates/publisher.yaml`.
- `bash -n src/resources/deploy/mission-control/agent-runner/setup-runner.sh`
  exited 0 (1 passed).
  `bash /workspace/tmp/q25b/check-runner-provision.bash src/resources/deploy/mission-control/agent-runner/setup-runner.sh`
  exited 0 (3 passed) for Secret bytes, application and refresh order.
- The script provisions the publisher credential and refreshes the runner.
  The separate mac-node artifact-fetch credential contract still fails
  because the script does not mint that token and both runner units lack its
  credential entry. The freshly run test failed at minting. A standalone
  `rustc --edition 2021 --test` build of
  `runner_release_credentials_contract.rs`, with `CARGO_MANIFEST_DIR` aimed
  at a fixture containing the three base runner files, compiled with exit 0.
  The fixture test binary `/workspace/tmp/q25b2/baseline-contract` exited 101
  (0 passed, 1 failed) with the same missing-token diagnostic. This is the
  permitted baseline failure.

## Step 4 — Snapshot staging and dispatcher

- Added `src/rust/infrastructure/forge-k8s/src/k3s/release_snapshot.rs`
  and updated `k3s/mod.rs`. Added operator instructions in
  `src/resources/deploy/k8s/charts/forge-runtime-build/README.md`.
- Updated `src/rust/infrastructure/forge-k8s/src/bin/forge-k8s.rs` to
  advertise and route both commands. The CLI constructs the existing
  production process facade for both handlers and passes the production
  filesystem facade to snapshot staging. Operator command errors use exit 2
  with a command-specific diagnostic.
- `forge-k8s --help` exited 0 and listed both commands (2 assertions
  passed). `forge-k8s release-snapshot stage` exited 2 and printed exactly
  `forge-k8s release-snapshot: missing --commit` to stderr (1 dispatch
  probe passed). Both snapshot unit tests passed in the K8s suite (2 of 2),
  including the local six-manifest staging fixture.

## Step 5 — Owned claims

- No source changes. Six `helm template` invocations exited 0. Rendered
  `forge-base-smoke` and `forge-runtime` with the Mission Control
  `forge-base.yaml`, `forge-owned-release-claims.yaml` and
  `forge-{mcp,portal,source-agent,pg-proxy}.yaml` overlays.
- The StorageClass declares `WaitForFirstConsumer`. All four rendered
  consumers mount their own claims at `/owned` and leave node selection to
  the scheduler (4 consumer assertions passed). The focused chart contracts
  passed 2 of 2 owned PVC tests.

## Step 6 — Per-job Cargo target GC

- Updated `src/resources/deploy/k8s/charts/forge-cargo-target-gc/templates/cronjob.yaml`
  and added that chart's `files/reap-job-targets.cjs` and
  `tests/reap-job-targets.test.cjs`.
- `helm template forge-cargo-target-gc src/resources/deploy/k8s/charts/forge-cargo-target-gc -n cicd -f src/resources/deploy/k8s/environments/mission-control/forge-cargo-target-gc.yaml`
  and `cmp /workspace/tmp/q25b/gc.yaml /workspace/tmp/q25b2/gc.yaml`
  each exited 0 (1 render and 1 comparison passed). Both focused GC chart
  contracts passed. `node --test src/resources/deploy/k8s/charts/forge-cargo-target-gc/tests/reap-job-targets.test.cjs`
  exited 0 (1 passed, 0 failed).

## Suite and closing checks

| Command | Exit | Passed | Failed | Ignored |
| --- | ---: | ---: | ---: | ---: |
| `cargo build --offline --locked --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --bin forge-k8s` | 0 | 1 build | 0 | 0 |
| `cargo test --offline --locked --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --no-fail-fast` | 101 | 194 | 1 permitted | 21 |
| `cargo test --offline --locked --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s -- --skip setup_runner_mints_disjoint_release_tokens_and_units_load_them` | 0 | 194 | 0 | 21 |
| `cargo test --offline --locked --manifest-path src/rust/authoring/Cargo.toml -p forge-repo-tools --test cicd_audit` | 0 | 16 | 0 | 0 |
| `cargo test --offline --locked --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --test cargo_target_gc_chart_contract --test release_publisher_chart --test owned_pvc_stager_chart -- --include-ignored` | 0 | 6 | 0 | 0 |
| `forge-repo check-process-exec` and `forge-repo check-core-layers` | 0 each | 2 | 0 | 0 |
| `git diff --check 6f36bfa1a..HEAD` | 0 | 1 | 0 | 0 |

Live cluster operations and production dependency fetching were outside the
verification run. All 15 Q25b paths are in three substantive local commits
(`2f4cd3c34`, `d2cb24730`, `ce965beed`). Tracked worktree status was
clean. Two `cargo clean --target-dir` calls exited 0 and removed both
Q25b2 targets. The checkout root `target/` was absent and the shared
registry was verified present before this record was written.

Verdict: PASS. Both CLI handlers dispatched, render parity passed, and the only K8s suite failure reproduced on the base revision.
