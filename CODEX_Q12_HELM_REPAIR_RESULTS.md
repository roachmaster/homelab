# Q12 Helm contract repair

The fetched main tip and starting `feature/codex` HEAD matched at `8731aa188`. Baseline runs used Helm v4.3.2 and Rust 1.97.1. Running the opt-in static tests reproduced both failures before editing.

## Agent proxy immutable bundle

Muse rendered seven objects while the test expected four for every agent. PR #119 (`cb7560a88`) introduced the three shared stage claims. PR #142 (`d1bdfa8cc`) assigned their ownership to the Muse release in `cicd`. Direct renders verified four objects for Codex, Grok and AGY and seven for Muse.

- Require exactly four objects for each non-owning release and seven for Muse because PR #142 enables the three shared claim declarations only for Muse.
- Select the workspace claim by kind and exact release-scoped name because PR #142 makes the first-PVC lookup ambiguous for Muse. The keep annotation and 64 GiB workspace checks still apply.
- Require each of Muse's three shared PVC names and matching stage labels, with a keep annotation and an 8 GiB request on each, as declared by PR #119 and gated to Muse by PR #142.

Chart changes (none).

## CI runtime pinned binary and fixture token

The planner moved from init index 2 to 3 because PR #59 (`511a5a03f`) inserted the digest observation of the staged binary. The old restart assertion read the digest container's unset restart policy. The tokenless request also moved from init index 3 to 4.

- Require the ordered sequence `copy-binary`, `verify-binary`, `observed-binary-digest`, `planner`, `without-token` because PR #59 puts runtime digest observation after verification and before the planner and tokenless check.
- Require the added observer to invoke `/usr/bin/sha256sum /runtime/forge-ci-service` because PR #59 binds the reported digest to the staged executable.
- Check `restartPolicy: Always` on the planner at index 3 because PR #59 moved the planner one slot. The rebuild, fixture namespace, token and network-policy checks still pass.

Chart changes (none).

## Verification

PR #151 (`e57dfc02c`) already aligned the CI smoke fixture image with `localhost/forge-base:latest`. The owned-PVC ingress and observer overlays from PR #173 (`0806a4b93`) passed the surrounding IaC checks. The fetched history identifies PR #181 as Q12 Part A and PR #180 as Guardian Slice 6.

| Check | Result |
| --- | --- |
| `cargo test -p forge-k8s --test static_helm_contract` | 5 passed, including both repaired tests. Four unrelated opt-ins remained. |
| `cargo test --locked -p forge-k8s --test static_helm_contract -- --include-ignored` | All 9 passed. |
| `iac_alignment_contract` | Both tests passed with real Helm. |
| `cargo test --locked -p forge-k8s` | 177 passed, 21 ignored, zero failures. Baseline had 175 passed, 23 ignored and zero failures in the default suite. |
| Missing Helm | Each repaired test exited 101 with an explicit Helm spawn error when Helm was removed from `PATH`, following Part A in PR #181. |
| Patch scope | Rustfmt and Git whitespace checks passed. Migrations 0001–0089 are byte-identical to baseline. No shell scripts were added. |

Verdict: PASS — Both repaired Helm contracts run by default and the full Forge K8s suite passes.
