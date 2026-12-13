# Q26 Guardian delivery and release publisher

Implemented on `feature/codex` from `17349ac62`. The fenced source files matched launch-time `origin/main` at `e77254a67`.

- Feature observations route to main evaluation, main to RC evaluation, and RC to release evaluation. The recorded release echo uses `forge.guardian.release.observed`, outside the existing release evaluator's exact filter.
- Guardian settlements encode RC promotion, main excision, branch defect, and release build request deliveries. PostgreSQL uses matching envelope and sub-event IDs, including separate IDs for the two notices written by an RC rollback. The release build request uses `forge.guardian.release.build`.
- The runner consumes release build requests and installs the existing `forge-runtime-build` chart in `cicd` with `role=release-publisher`. A deployed Helm release for the same commit and promotion sequence confirms redelivery. The fake process client recorded one Helm install for one valid delivery.
- `PgGuardianStore::seed_baseline_promotion` takes the operator's full baseline OID, locks and checks the current tier anchor, and writes the promotion and its starting event in the same transaction. Repeating the OID is a no-op. The RC cutover uses the actual `origin/rc` fast-forward OID.

## Final verification

| Check | Result |
| --- | --- |
| `cargo test -p forge-work` | 233 unit tests passed and two failed. The new routing, codec and release emission tests passed. |
| `cargo test -p forge-work` with the two stale assertions filtered | 233 unit and two integration tests passed. |
| Same full forge-work suite on unmodified `origin/main` | 232 unit and two integration tests passed. |
| `cargo test -p forge-postgres --lib` | 216 reported passing. PostgreSQL-gated tests skipped in the standard run because the fixture's fixed PG16 path was unavailable. |
| Disposable PostgreSQL 16.14 SQL smoke | Applied the migrations and ran the final DAO SQL under `forge_coding_reconciler`. The mismatched OID returned zero anchor rows, the same OID inserted zero rows on replay, and two distinct anchor OIDs yielded two promotion rows and two event rows. |
| `cargo test -p forge-host --features host --lib runner` | 26 passed. |
| `cargo check -p forge-host --features host --bin forge-runner` | Passed. |
| Forge Repo guards and source fence | Process-exec and core-layer guards passed. Diff check passed. All changed Rust files are inside the fence. Added production lines contain no 40-hex literal. |

The two failures assert the old contracts and pass on unmodified main. They are therefore acceptance failures, rather than baseline exceptions.

- `branch_guardian::tests::branch_guardian_release_promotes_behind_a_qualifying_receipt` expects the old release-ready subject in `branch_guardian/tier_fixture.rs`.
- `branch_publish::tests::branch_published_enforces_workspace_scope_and_routes_upper_tiers` expects evaluation by the published branch's tier in `branch_publish.rs`.

Both assertion files are outside the Q26 fence. No fence expansion was confirmed during this run.

## Runtime inputs and cleanup

The runner subscription is enabled via `FORGE_RELEASE_BUILD_NATS_URL`. It requires a durable `forge-release-publisher` pull consumer on `FORGE_GUARDIANS`, filtered to `forge.guardian.release.build`, and credentials configured through `FORGE_RELEASE_BUILD_NATS_USER_FILE` and `FORGE_RELEASE_BUILD_NATS_PASSWORD_FILE`. The launcher reads chart policy from `FORGE_RELEASE_BUILD_CHART_DIR` and `FORGE_RELEASE_BUILD_VALUES_FILE`, with optional `FORGE_RELEASE_BUILD_KUBECONFIG`. The chart consumes the reviewed sequence from the file named by the commit OID in `FORGE_RELEASE_BUILD_SEQUENCE_DIR` and the provisioned snapshot at `/mnt/data/homelab-build/publisher-<oid>/source` with adjacent output. Live broker and K3s rollout verification remains open. Historical raw and old-subject outbox rows require cutover reconciliation.

Both Q26 Cargo build directories were deleted and the checkout-root `target/` was absent before this report. The shared registry cache and pre-existing untracked files were preserved. The root-owned original ingress directory is preserved in a locally excluded backup. The assignment did not specify the results filename, so this report uses `CODEX_Q26_RESULTS.md`.

Verdict: Incomplete. The fenced implementation and new regression tests passed their executed checks. The full forge-work suite requires updating two stale assertions outside the fence.
