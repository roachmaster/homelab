# Q10 — Mechanical Forge CI and Guardian Order 2

Base `0c3812ddad88d13bdc24664f9cbf047a095c0afa` on `feature/codex`.

The guardian dispatches the candidate commit and tree over authenticated HTTP. It accepts a pass only from a matching typed CI receipt. Failure verdicts, transport errors, non-200 responses and malformed receipts produce a failed suite and a stored JSON report. The CI service registers the authenticated route and runs a configured trusted Order-2 launcher with bounded execution. The owned CI overlay selects the reviewed binary staged under `/owned/latest`.

| Verification | Result |
| --- | --- |
| `cargo test --locked --manifest-path src/rust/ci/Cargo.toml -p forge-ci --no-fail-fast` | 102 passed, zero failed. Includes authenticated Order-2 dispatch, scripted launcher invocation, and rejection of mismatched receipts. |
| `cargo test --locked --manifest-path src/rust/infrastructure/Cargo.toml -p forge-host --no-fail-fast` | 131 passed, zero failed. Includes bearer configuration, pass, suite failure, invalid verdict, invalid JSON, HTTP error, and transport failure with artifact storage. |
| `helm template forge-ci-planner .../charts/forge-runtime -n cicd -f .../forge-ci.yaml` | Passed. Verified `/owned/latest/bin/forge-ci-service`, only `localhost/forge-base:latest` image tags, `automountServiceAccountToken: false`, and stager origin `http://192.168.4.162:18083`. |
| `iac_alignment_contract` | Both tests passed on launch main. The amended overlay makes `helm_renders_tag_identified_mission_control_declarations_and_rejects_foreign_latest` fail because the contract renders `forge-ci.yaml` with `forge-native-ci`, which requires a digest-pinned native image. The contract must select `forge-runtime` and release `forge-ci-planner` for the owned overlay. The test and chart are outside the fence. |
| PR #187 contract | Reproduced `setup_runner_mints_disjoint_release_tokens_and_units_load_them` from launch main. It fails because `setup-runner.sh` does not mint `mac-node-artifact-fetch.token`. This test reads runner provisioning files outside the fence. |

Replay requires an installed trusted embedded-suite launcher, the CI service `order2_command` setting, and the guardian's CI endpoint and Secret mount. The checked-in charts lack those settings. Live deployment and CronJob cleanup remain assigned to Muse.

Implementation changes are inside the Q10 fence. This results file is the only changed path outside it. The job's Cargo target was deleted before recording the verdict. The checkout had no target directory and its pre-existing untracked files were preserved.

Verdict: BLOCKED — Rust and direct Helm checks pass. The stock IaC contract and PR #187 provisioning defect require changes outside the fence, and production launcher wiring remains pending.
