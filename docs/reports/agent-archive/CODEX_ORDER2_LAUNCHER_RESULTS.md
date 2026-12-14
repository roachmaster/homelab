# Guardian Order-2 launcher results

Launch base `origin/main` at `1b84da55819eaef393b0a7fa17261958335140a7`. Verified source tree `726855682873247551225e24a9a1c63b168f23e3` before adding this report. The request referred to an exact report path without supplying one, so this report uses `CODEX_ORDER2_LAUNCHER_RESULTS.md`.

## Implementation

- `forge-order2-check` is an explicit Cargo binary alongside the existing verifier launchers. Its separate basename matches the installer's immutable-release lookup and keeps daemon startup and the native action-UUID interface intact. When the executable is present, the installer defaults to that basename. An explicit override or empty value retains its existing meaning.
- The launcher passes the pair through bounded, non-interactive sudo to the fixed installed `forge-native-ci-check --order2` entry point. The native adapter derives a domain-separated UUIDv8 from both hashes and opens the existing v4 action packet for `branch/order2`. The native host verifies packet identity before reading the bundle or running actions. Existing source preparation verifies the actual Git commit and tree, and existing lifecycle code owns isolation, phase execution, cleanup and durable results. Replay requires the same request digest and native policy pin.
- Confirmed passes exit 0. Confirmed executed phase failures exit 1 with the phase ID, status summary and protected log SHA-256. Usage, unavailable verification and unconfirmed cleanup exit 2 with empty stdout. The README launcher-contract section documents the packet, deterministic UUID and receipt details because a packet producer needs that contract.

## Verification

- `cargo test --offline --locked --manifest-path src/rust/ci/Cargo.toml -p forge-ci --all-features --no-fail-fast` passed 104 tests with zero failures and zero ignored. The HTTP regression feeds pass and fail bytes from the production launcher function into the existing bridge receipt validation. It exercises the actual native lifecycle with scripted OS/process ports, checks same-packet replay and rejection of a mismatched packet before execution, and verifies that a source-preparation error yields HTTP 503. The built launcher is invoked separately to verify usage exit 2 and empty stdout.
- `cargo build --offline --locked --manifest-path src/rust/ci/Cargo.toml -p forge-ci --bin forge-order2-check --bin forge-native-ci-check` passed with default features using Rust 1.97.1. Locked Cargo metadata discovered the launcher. Existing unused-import compiler warnings were reported.
- `bash -n src/resources/deploy/mission-control/agent-runner/setup-runner.sh` and `git diff --cached --check` passed. The installer selection fixture passed four cases covering a missing launcher, the default, an empty override and a named override. Source changes stayed inside the requested fence. Only the launcher selection lines changed in the installer. The bridge and guardian were untouched.
- `make check-process-exec` and the standalone `forge-repo check-core-layers` passed. The strict import scan failed with 191 errors and 26 warnings. A clean checkout of the launch base produced the same 217 diagnostics after line-number normalization. The workspace-wide dependency feature matrix and protected CI were not run. Rustfmt was unavailable.
- The job's `/workspace/order2-build` target directory was removed before this report was written. The checkout had no Cargo `target/` output, and the shared registry cache was preserved.

## Live cutover

The qualified release must include `bin/forge-order2-check`. Mission Control needs the matching pinned native verifier and policy installed with the service account's non-interactive sudo grant. A trusted producer must stage each candidate's native request and bundle under the derived action UUID before guardian dispatch. This change opens prepared packets. It adds no packet producer or release packaging change. A deployed receipt through the guardian's Service route, with the native run and cleanup completing inside the bridge's 900-second deadline, remains unverified. The native run budget is capped at 840 seconds to leave time for cleanup and the subprocess handoff. Keep live `main.evaluate` held until the deployed route produces a candidate-bound receipt.

Verdict: The source adapter and offline receipt round trip pass. Live cutover remains blocked on qualified installation, candidate packet provisioning and an end-to-end guardian receipt.
