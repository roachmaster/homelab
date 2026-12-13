# Forge verification pipeline

The [four-stage SDLC](../../AGENTS.md#2-four-stage-sdlc) owns the stage
contracts. The [CI workspace guide](../../src/rust/ci/README.md) describes
the native service, verifier, policy and evidence formats. Select the owning
peer Cargo manifest when running checks locally.

## Feature approval

Stage 1 approval depends only on a passing unit test run and a passing
in-memory component test report for the exact candidate tree. The verifier
binds both artifacts to the current PR head and active policy. Required
repository and IaC guards run within the prescribed suites. The [Two-Evidence
Merge Law](../../AGENTS.md#stage-1-feature-approval) owns this decision.

| Transition | Prescribed verification | Recorded fact |
| --- | --- | --- |
| Feature to main | Passing unit test run and passing in-memory component test report for the exact candidate tree | `merged` |
| Main to main_verified | Embedded NATS and disposable PostgreSQL 16 with production registrars and commit/tree-bound saga results | `main_embedded_passed` |
| Main_verified to rc | Release candidate smoke with external PostgreSQL, JetStream, K3s policy and installed configuration | `rc_passed` |
| RC to live QA | Protected activation, live canary/smoke and ordered browser QA | `deployed` on activation, then `qa_passed` on green QA |

Native verification separates action planning, protected execution and
receipt admission. The candidate commit and tree, suite, execution profile
and trusted verifier identity must match the selected stage policy.
Formatting, dependency, import and process checks are scoped by policy.
Use the [compiled policy resources](../../src/rust/ci/forge-ci-common/resources)
and [verifier guide](../../src/rust/ci/forge-ci/VERIFIER.md) for exact commands
and bounds. Historical receipts retain their original profile and verifier.

Local authoring entry points are in the [Makefile](../../Makefile) and
[workspace index](../../src/rust/README.md). Local checks provide development
evidence. Protected facts require the trusted verification and promotion paths
in the stage contract.

The [earlier pipeline notes](https://github.com/roachmaster/homelab/blob/99fd186029ed289398edde831702bd6a24d38a31/docs/architecture/ci-pipeline.md) retain the historical timing and out-of-memory analysis referenced by the old hosted workflow.
