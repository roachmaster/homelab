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
3. Stage through the role's configured artifact path and verify the selected
   manifest. The Helm promotion path and the restart orchestrator support
   different role inventories. Select the path documented for the role.
4. Activate through the protected publisher. Retain the previous release for
   rollback and record activation before the live canary and browser QA.
   Record the corresponding stage failure and recover through the stage
   contract if checks fail.

The [infrastructure workspace guide](../../src/rust/infrastructure/README.md#runtime-release-paths)
maps role admission, distribution, promotion and restart orchestration to their
implementations. Deployment configuration resides in the [K3s charts](../../src/resources/deploy/k8s/charts).
The native host also retains its [portal release actor](../../src/rust/infrastructure/forge-host/src/portal_release_actor/README.md).

The authoring workspace exposes a `forge-repo release-procedure` helper for
its explicit checkpoint contract. See the
[authoring workspace](../../src/rust/authoring/README.md#forge-repo-tools) and
[implementation](../../src/rust/authoring/forge-repo-tools/src/release_procedure.rs).
The protected stages use their own receipts and authorization.
