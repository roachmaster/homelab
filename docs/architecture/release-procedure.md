# Protected release procedure

Follow the [four-stage SDLC](../../AGENTS.md#2-four-stage-sdlc) and the
[verifier contract](../../src/rust/ci/forge-ci/VERIFIER.md) for receipt
requirements. Release consumes the exact qualified artifact and matching
source, suite and policy evidence.

1. Verify the candidate's protected main evidence and bind the release
   inventory to its commit, tree and digests.
2. Qualify the release candidate through the installed smoke profile against
   the external database, broker and cluster configuration. Preserve the smoke
   receipt and cleanup evidence.
3. Use the passing RC receipt to fast-forward `release` to the exact qualified
   revision through the protected promoter. After the ref advances, the
   promoter requests publication for that commit and tree. Stage through the
   role's configured artifact path and verify its manifest. Use the documented
   Helm promotion or restart-orchestrator path for each role.
4. Activate in the live environment through the protected release path.
   Retain the previous release for rollback and record `deployed` on the
   rollout receipt when the candidate activates. Then run the
   [post-release verification](#post-release-verification).

## Post-release verification

- **Verify artifact placement.** Read back the exact release ID, manifest,
  and digests from the configured distribution and service-owned locations.
  Verify the expected binaries and assets for each affected role, and check
  that the active pointer and running workloads identify the same release.
  Where the role uses the owned PVC path, confirm `/owned/latest` resolves to
  that release.
- **Verify rollout events and their effects.** For roles using event-driven
  distribution, verify that `forge.releases.ready` reached `FORGE_RELEASES`
  for the intended release, and that each expected consumer staged its
  artifact and emitted `release.service.restart_request@1`. Confirm the
  orchestrator processed the requests and the intended workloads became
  ready on the published version. For roles using Helm promotion, verify
  their configured rollout and readiness evidence.
- **Verify the live service.** Run the prescribed live canary and smoke
  checks and all 28 ordered `make ui-qa` browser groups for the active
  release. Use the live test data and operations allowed by the release
  procedure. Data resets and event replay belong to the controlled RC test
  environment.
- **Settle the outcome.** Record `qa_passed` when live QA passes for the
  recorded deployment. If the Stage 4 checks fail, follow the rollback to
  `/owned/previous`, confirm the restored version, and record an Order-4
  defect in `FORGE_DEFECTS` with the affected release and evidence.

The [infrastructure workspace guide](../../src/rust/infrastructure/README.md#runtime-release-paths)
maps role admission, distribution, promotion and restart orchestration to their
implementations. Deployment configuration resides in the [K3s charts](../../src/resources/deploy/k8s/charts).
The native host also retains its [portal release actor](../../src/rust/infrastructure/forge-host/src/portal_release_actor/README.md).

The authoring workspace exposes a `forge-repo release-procedure` helper for
its explicit checkpoint contract. See the
[authoring workspace](../../src/rust/authoring/README.md#forge-repo-tools) and
[implementation](../../src/rust/authoring/forge-repo-tools/src/release_procedure.rs).
The protected stages use their own receipts and authorization.
