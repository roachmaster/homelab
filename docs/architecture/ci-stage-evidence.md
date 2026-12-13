# Trusted CI stage evidence

A stage evaluates its versioned `StageTransitionContract` against evidence
for the exact candidate, prescribed suite and execution profile, and the
trusted verifier under the active policy. A submitted plan, broker wakeup,
job status or console line cannot close a stage.

- [Stage contracts and facts](../../AGENTS.md#2-four-stage-sdlc) define the four transitions and their failure continuations.
- [CI source](../../src/rust/ci/README.md) defines native policy declarations, requests and evidence, including phase accounting.
- [Branch guardian verification](../../src/rust/ci/forge-ci/README.md#guardian-order-2) documents the trusted launcher and candidate binding for Order 2.
- [Release](release-procedure.md) describes the checks between artifact eligibility and active runtime state.

Use a recorded receipt with its original policy and verifier. For a new
candidate, inspect the selected native policy and the matching phase results.
Keep stage facts append-only and attach each failure to its recorded stage
and lineage.
