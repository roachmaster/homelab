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
| RC to release to live QA | Protected release promotion and activation, artifact and rollout verification, live canary/smoke and ordered browser QA | `deployed` on activation, then `qa_passed` on green QA |

## Approving a main revision for RC

A feature is approved for RC as part of a verified `main` revision. Start
from its `merged` receipt and identify the main commit and tree that contain
the feature. The branch name identifies where to look. The commit and tree
identify what the verifier must test.

1. **Stage 2 verifies main.** `forge-ci` and the branch guardian run the
   prescribed cross-crate `forge-scene` suite with embedded NATS and disposable
   PostgreSQL 16, seeded through production registrars. Set
   `FORGE_REQUIRE_DISPOSABLE_POSTGRES=1` so a missing required database fixture
   fails the run. The trusted verifier binds the report to the tested main
   commit and tree, prescribed suite and execution profile, and active policy.
   The passing report establishes `main_embedded_passed` for that revision.
2. **Stage 3 verifies the RC candidate.** The branch guardian selects the
   verified candidate and uses `forge-rc-smoke` to test it with external
   PostgreSQL 16 and NATS JetStream in a controlled test environment, K3s
   network and admission policies, and installed systemd/Helm credentials and
   mounts. See [RC test environment](#rc-test-environment). The guardian checks that the
   smoke receipt identifies the candidate it selected. A passing receipt
   allows the guardian to advance `rc` and record `rc_passed`.
3. **Confirm the result.** For a particular feature, confirm that the promoted
   `rc` revision contains it and that the recorded evidence names that
   candidate. If the candidate changes, verify evidence for the new revision
   before promoting it. Use the stage's protected promotion path and report
   the promoted revision and receipt.

On a Stage 2 failure, the branch guardian applies a `TreeExactRevertCommit`
and records an Order-2 defect in `FORGE_DEFECTS`. On a Stage 3 failure, it
compare-and-swap resets `rc` to the recorded healthy revision, emits
`forge.guardian.main.excise`, and records an Order-3 defect. Record the affected
tree and evidence, then fix and verify the corrected candidate. Policy blocks
follow the [persisted decision rules](../../AGENTS.md#2-four-stage-sdlc).

Each service-to-service scenario on `main` exercises one directed edge.
Cover A → B, B → C, and C → D in independent scenarios. Seed each pair's
starting state and capture any outgoing work at the pair's boundary.
Use [Write Forge Main Tests](../../.agents/skills/write-forge-main-tests/SKILL.md#draw-the-test-boundary)
to design the contract, service-to-service, and embedded SQL and event scenarios
that contribute to the prescribed suite.

## RC test environment

Run the actual candidate binaries and network adapters against real,
externally running PostgreSQL 16 and NATS JetStream in test mode. Test mode
means the RC run owns its database state and stream fixtures. Use dedicated
test resources or explicitly assigned isolated schemas, tables, streams, and
consumers. Scope resets and replay to those resources.

- **Prepare database state.** Apply the candidate's checked-in migrations.
  For the scenario, start with an empty test table or schema where needed or
  seed explicit rows through the fixture. When testing an upgrade, start
  from the supported earlier schema and exercise the real migration path.
- **Prepare stream state.** Create or reset the test stream and consumer
  state needed by the scenario. Preload an ordered event sequence for
  playback when needed and assert the resulting deliveries and effects.
- **Exercise the installed infrastructure.** Apply the candidate's Helm
  charts and other applicable IaC through the RC path. Check the rendered
  configuration and the running resources it creates, including readiness,
  service discovery, network and admission policies, credentials, and mounts
  where the candidate depends on them.
- **Make actual network calls.** Send requests to the installed endpoints and
  exercise the real HTTP and mTLS paths where applicable. Assert the response
  and the resulting database or stream state. Bind the RC evidence to the
  candidate revision and report the setup, exercised paths, and outcomes.

A passing RC receipt qualifies the exact revision for protected promotion to
`release`. That branch starts live deployment. Follow the [protected release
procedure](release-procedure.md#post-release-verification) to verify artifact
placement, rollout events, running versions, and live QA.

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
