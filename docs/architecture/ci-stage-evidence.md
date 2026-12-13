# Trusted CI stage evidence

A stage evaluates its versioned `StageTransitionContract` against evidence
for the exact candidate, prescribed suite and execution profile, and the
trusted verifier under the active policy. A submitted plan, broker wakeup,
job status or console line cannot close a stage.

Feature approval consumes exactly two passing artifacts for the candidate
tree: the unit test run and the in-memory component test report. Required
static checks are evaluated within the prescribed Stage 1 suites. The
[feature-merge policy](../../src/rust/runtime/forge-work/src/branch_guardian/feature_merge.rs)
checks both artifacts against the current PR head and active evidence rules.

- [Stage contracts and facts](../../AGENTS.md#2-four-stage-sdlc) define the four transitions and their failure continuations.
- [CI source](../../src/rust/ci/README.md) defines native policy declarations, requests and evidence, including phase accounting.
- [Branch guardian verification](../../src/rust/ci/forge-ci/README.md#guardian-order-2) documents the trusted launcher and candidate binding for Order 2.
- [Release](release-procedure.md) describes the checks between artifact eligibility and active runtime state.

Use a recorded receipt with its original policy and verifier. For a new
candidate, inspect the selected native policy and the matching phase results.
Keep stage facts append-only and attach each failure to its recorded stage
and lineage.
