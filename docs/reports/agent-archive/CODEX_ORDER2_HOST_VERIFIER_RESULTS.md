# Guardian Order-2 host verifier results

Base `7b8002a659c98f6ac35f4d51be77fd253ffbeeff`. Verified source tree before this report `50b877b1e9f7a2fbb1e3e8d15aa4c87fb3b43dca`.

The guardian renders `http://forge-ci-host-dispatch.cicd.svc.cluster.local:18092/forge/v1/dispatch`. The CI release renders a selectorless Service and Endpoints at `192.168.4.162:18092`. The installer mirrors the runner's systemd socket proxy to reach the host daemon on loopback. The chart HAProxy sidecar serves pod-local workloads and is outside this direct host endpoint path. Both requested TCP rules render on port 18092. The CI ingress rule selects planner pods, so it does not enforce ingress to the host endpoint. Live K3s network policy and host firewall behavior remain unverified.

The installer enables the dedicated host daemon when `FORGE_ORDER2_LAUNCHER` specifies a trusted launcher basename in the selected immutable release's `bin` directory. The daemon's systemd credential and the guardian's existing Secret key `token` come from the same dedicated host token. The chart still renders the planner in planning mode on `127.0.0.1:8792`, without an Order-2 command. The host instance uses planning mode with `order2_command` enabled to serve Order-2 without an action-ID verifier queue.

[Order-2 bridge](../../../src/rust/ci/forge-ci/src/service/publisher/bridge.rs#L270) invokes the configured launcher with two arguments, candidate commit and tree, and checks a matching JSON receipt. [Launcher contract](../../../src/rust/ci/forge-ci/README.md#guardian-order-2). The checkout contains no compatible launcher. The [native verifier entry point](../../../src/rust/ci/forge-ci/src/verifier/host/lifecycle.rs#L752) takes a single action UUID.

## Verification

- Fail-first with `cargo test --offline --locked --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --test guardian_ci_env_contract guardian_overlay_wires_ci_dispatch_env_matching_rendered_ci_service`. With the new host Service rendered and the old guardian overlay, the test failed on the expected URL mismatch. Expected `forge-ci-host-dispatch.cicd.svc.cluster.local:18092`, got `forge-ci-planner.cicd.svc.cluster.local:8792`.
- The same manifest and package with `--test guardian_ci_env_contract --test iac_alignment_contract` passed 4 tests. Updated contract file is `src/rust/infrastructure/forge-k8s/tests/guardian_ci_env_contract.rs`. It also renders a planner override and verifies rejection.
- `cargo test --offline --locked --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --no-fail-fast` passed 207 tests with zero failures and 21 ignored tests. Ignored cases cover opt-in Helm, live K3s and protected JetStream. Rust 1.97.1.
- `helm lint` and `helm template` passed for both Mission Control overlays using namespace `cicd` and Helm v4.3.2. Helm warned that the requested v1 Endpoints API is deprecated. `bash -n src/resources/deploy/mission-control/agent-runner/setup-runner.sh` and `git diff --check` passed. Rustfmt was absent from the installed toolchain.
- The source diff is limited to the four chart and overlay files, one contract test and the tracked `src/resources/deploy/mission-control/agent-runner/setup-runner.sh`. The script path named in the assignment is absent on the base. The assignment omitted the results filename, so this report uses `CODEX_ORDER2_HOST_VERIFIER_RESULTS.md`.
- The job target directory was removed before this report was written. The isolated checkout had no `target/`. Live installation, a guardian-network Order-2 receipt, protected gates, publication and deployment were not run.

Verdict: Source wiring verified. Live cutover blocked pending an approved commit/tree launcher and a successful Order-2 receipt through the guardian's deployed Service route. Keep live `main.evaluate` disabled until then.
