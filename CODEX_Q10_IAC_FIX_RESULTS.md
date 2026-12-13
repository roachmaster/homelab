# Q10 continuation — Forge CI IaC contract

Verification used launch `origin/main` at `84f3926755e09e598b21b572e2fca5e53f814c7c` and Helm 4.3.2. The continuation is a single commit on `feature/codex` above the existing Q10 commit `f0505b53e`. The continuation diff contains only the IaC contract and this record. The owned-overlay tests used a scratch worktree on launch main with Q10's `forge-ci.yaml`.

The contract renders the owned overlay with `forge-runtime` as `forge-ci-planner` in `cicd`. It checks the Deployment's application and init container images against `localhost/forge-base:latest` and requires pod token automount to be explicitly disabled. The launch-main native declaration still runs the existing unbound-release check.

The commands below ran with `--locked --manifest-path src/rust/infrastructure/Cargo.toml`.

| Check | Result |
| --- | --- |
| `cargo test -p forge-k8s --test iac_alignment_contract`, stock contract with Q10 overlay | 1 passed, 1 failed. The Helm test selected `forge-native-ci` and failed with “pin the native CI execution image”. |
| Same focused command, updated contract with Q10 overlay | 2 passed, 0 failed. |
| Scratch Q10 overlay with a digest-pinned image | Failed as expected. The static contract rejected the invalid image and Helm rejected the pin. |
| Scratch Q10 overlay with `localhost/forge-base:q10` | Failed as expected. The static contract reported drift from the canonical base tag and the rendered-image assertion also failed. |
| Scratch Q10 overlay with `automountServiceAccountToken: true` | Failed as expected on the values assertion. |
| Scratch render with the pod's token automount forced to true | Failed as expected on the rendered Deployment assertion. |
| `cargo test -p forge-k8s --no-fail-fast` | Unmodified main and the updated contract with each overlay all produced identical per-test outcomes. Each had 204 passed, 1 failed, and 21 ignored. |

The sole full-suite failure is `setup_runner_mints_disjoint_release_tokens_and_units_load_them`. On all three trees, it reports that `setup-runner.sh` does not mint `mac-node-artifact-fetch.token`. The Antigravity Stage-2 job owns that fix. The scratch worktree and this job's Cargo target directory were removed before recording the verdict. Neither checkout had a local `target/` directory.

Verdict: BLOCKED — the IaC contract and its negative checks pass. The full-suite gate remains red on the existing runner credential failure, with zero regressions against launch main.
