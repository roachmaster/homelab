# Q13c prerequisite 2

Base revision `214ba9c3b2e2ac19e3fcd1eb74e05abbde07fe5b`. Tested source revision `f6c551e7102c278a86c97b598f543c184328c224`, source tree `b4419b0f31ea852814a32305b9a769888fa799d9`. This record is the only addition to the tested source tree.

M0096 binds the management-enrolled Stage-1 policy in the coding admission transaction. The relation is keyed by orchestration and policy scope and retains the admission root digest. The replacement append and resolver functions verify the stage binding and the original authentication, entitlement, and artifact checks. The verifier role is provisioned as LOGIN NOINHERIT. Enrollment grants `ci.verify.execute`, installs the policy, and binds the login to the enrolled principal. M0092 remained byte-identical. The change is confined to migrations, schema verification, enrollment, and focused tests.

## Verification

- `cargo test --manifest-path src/rust/runtime/Cargo.toml --offline -p forge-postgres --features test-support --lib migration_chain` passed 4 tests.
- The same Cargo manifest, package and feature set built `--test schema_rollout --test stage1_evidence_authority_postgres --test stage_scoped_policy_postgres --no-run`. The test binaries ran with `FORGE_REQUIRE_DISPOSABLE_POSTGRES=1` through the local PG fixture launcher (`bash /workspace/tmp/pg16-remainder-run <test-binary> --nocapture`, with `--test-threads=2` on schema rollout). PostgreSQL 16.14 ran on disposable sockets. `schema_rollout` passed 10 tests at head 96, including the 0094 durable claim binding. `stage1_evidence_authority_postgres` passed 1 test. `stage_scoped_policy_postgres` passed 1 test, exercising checked-in enrollment, production coding admission, the bound queue API, verifier append and the guardian policy decision. Its only SQL statement reads the admitted pins.
- Initial checks caught a verification include typo and a pin-table formatting mismatch. The new scenario needed valid profile and workspace identities and the kernel correlation keyed by the coding task ID. Final runs passed. `git diff --cached --check` and the new integration test's rustfmt check passed.
- The full CI, production rollout, and the required production-caller ratchet were not run. This job's Cargo target was removed, and both checkout target paths were absent before this record was written.

## Open prerequisite

The installed coding worker claims via `WorkerApi::claim` and `claim_dispatch`, which acquire legacy coding attempts and have neither a Job UID nor a workspace-order lease. The workspace supervisor receives those identifiers for the separate workspace writer Jobs. The current contracts supply no authoritative association between a coding claim and one of those Jobs. The new integration test supplies fixture Kubernetes identifiers directly to the existing typed bound-claim API and uses the orchestration-scoped evidence resolver. The authority suite separately verifies the work-item resolver. Completing the installed flow requires an admitted coding-to-workspace Job handoff carrying the task identity and observed Job UID and lease before the bound claim can write them atomically. That crosses the supplied claim-path fence.

Verdict: BLOCKED on the production bound-claim caller and its mandatory integration ratchet.
