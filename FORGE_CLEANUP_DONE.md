# Forge cleanup

`forge-system` is gone. `forge-jenkins` stays. No crate other than the deleted facade depended on `forge-system` in its own `Cargo.toml`, so no new `forge-clients` dependency was added. Callers already imported `forge_clients::disk` and `forge_clients::node`.

`FORGE_SYSTEM_DONE.md` was not in the tree.

## forge-system deleted

- Removed `src/rust/forge-system/` (`Cargo.toml`, `src/lib.rs`). `src/lib.rs` was only `pub use forge_clients::disk` and `pub use forge_clients::node`.
- Removed the workspace member and the `forge-system` path dependency from `src/rust/Cargo.toml`.
- Removed the `forge-system` package block from `src/rust/Cargo.lock`.
- Removed the `forge-system` → `forge-clients` and `forge-system` → `forge-core` edges, the workspace-member entry, and the extra `forge-system` name in the HTTPS forbid list from `src/rust/forge-repo-tools/resources/dep_policy.yaml`. `forge-clients` was already in that forbid list.
- Moved the disk and node integration tests to `src/rust/forge-clients/tests/disk.rs` and `tests/node.rs`, switched their imports to `forge_clients::disk` and `forge_clients::node`, and registered them in `src/rust/forge-clients/Cargo.toml` with `required-features` `disk` and `node`.
- Moved the disk/node contract to `src/rust/forge-clients/README.md` and described those modules as features of `forge-clients` (default features stay empty).

## Rewired to forge-clients

Package selections that used to build `PACKAGE=forge-system` with feature `node` now use `PACKAGE=forge-clients`:

- `Makefile` (`make ci` node profile, and the `asm` help line)
- `src/rust/README.md` (module description, `make test`, `make asm`)
- `src/rust/forge-work-publication/src/ci_phases.rs` (`system-node` variant)
- `src/rust/forge-jenkins/resources/native_policy.yaml` (`system-node` variant)
- `src/rust/forge-work-publication/tests/fixtures/legacy_ci_policy.txt`
- `src/rust/forge-portal-release-actor/src/v3_phases.json` (both `PACKAGE=` entries)
- `src/resources/deploy/mission-control/sql/migrations/0056_native_ci_verifier.sql`
- `src/resources/deploy/mission-control/sql/fragments/0031_ci_stage_receipts.sql`
- `src/rust/forge-repo-tools/tests/cicd_audit.rs` (expected `make ci` line)

Other code:

- `src/rust/forge-repo-tools/src/cargo_tools.rs`: default assembly package is `forge-clients`.
- `src/rust/forge-repo-tools/src/cargo_tools_test.rs`: sample metadata, package name, and assembly path use `forge-clients` / `forge_clients`.
- `src/rust/forge-repo-tools/src/check_dependencies/mod.rs`: the node-only terminal guard no longer looks for a `forge-system` disk feature. It still rejects `forge-clients` feature `disk`.
- `src/rust/forge-repo-tools/src/check_dependencies/fixtures.rs`: forbidden core and template edges, and the bad terminal jobs feature, name `forge-clients`.
- `src/rust/forge-remote-https/tests/consumer_contract.rs`: the public HTTPS tree must not contain `forge-clients`.
- `src/rust/forge-scene/tests/bdd_forge_repo_guards.rs` and `features/forge_repo_guards.feature`: the forbidden core edge is a `forge-clients` dependency.
- `src/rust/forge-scene/features/forge_clients_local.feature` and `tests/bdd_forge_clients_local.rs`: renamed from `forge_system_local` / `bdd_forge_system_local`. The test already called `forge_clients::disk`. `src/rust/forge-repo-tools/resources/boot-check.yaml` target is `bdd_forge_clients_local`.

Docs and diagrams whose links or current-tense crate names pointed at the facade now point at `forge-clients` (`disk` / `node`, `src/disk/mod.rs`, `src/node/mod.rs`, or `forge-clients/README.md`):

- `README.md`
- `src/rust/forge-local/README.md`, `src/rust/forge-remote/README.md`
- `docs/architecture/bootstrap-registrars.md` (`forge_clients::disk::register`)
- `docs/architecture/ci-pipeline.md`
- `docs/architecture/code-specification-sheet.md`
- `docs/architecture/crate-dependency-tree.md` (section 10 records the later removal; the historical rename heading stays)
- `docs/architecture/decisions.md`
- `docs/architecture/dependency-injection.md`
- `docs/architecture/forge-framework-blueprint.md`
- `docs/architecture/forge-module-stitch-scaffold.md`
- `docs/architecture/forge-system-plan.md`
- `docs/architecture/forge-system-sources.md`
- `docs/architecture/foundation-interfaces.md`
- `docs/architecture/framework-dsl.md`
- `docs/architecture/module-authoring.md`
- `docs/architecture/templates/forge-module-scaffold/README.md` and `src/lib.rs`
- `docs/roadmap/forge-framework.md`
- `docs/diagrams/04-package-dependencies.dot`
- `docs/diagrams/07-hosted-system-plan.dot`
- `docs/diagrams/mermaid/m04-system-phases.mmd`, `docs/diagrams/mermaid/images/m04-system-phases.svg`, `docs/diagrams/mermaid/README.md`
- `.agents/skills/model-forge-module/SKILL.md`
- `.agents/skills/trace-forge-command/SKILL.md`

Plan filenames `docs/architecture/forge-system-plan.md` and `forge-system-sources.md` are unchanged. `AGENT_WORK.md` was not edited. The wave5 logs under `docs/reports/wave5-offline-verification-20261206/` still name the old crate and the old BDD target; they are the record of that run.

## forge-jenkins kept

Jenkins was not deleted. `forge-ci-service` replaces Jenkins queueing and run supervision, and it still depends on `forge-jenkins`.

Workspace crates that depend on `forge-jenkins`:

- `forge-ci-service` — `native_policy`, `pipeline_policy`, `strict_json` (`src/bin/forge-ci-service.rs`, `bridge.rs`, `config.rs`, `http.rs`, `manifest.rs`, `supervisor.rs`)
- `forge-ci-verifier` — `native_policy`, `events`, `strict_json`, `workspace_coverage`, `release_inputs`
- `forge-work-publication` — native policy, pipeline policy, workspace coverage, strict JSON, Jenkins config/events/store
- `forge-work-worker` — events and native policy
- `forge-portal-release-actor`
- `forge-postgres`
- `forge-host`
- `forge-k8s`
- `forge-scene` (tests, `test-doubles`)
- `forge-local` (optional `jenkins` feature)
- `forge-terminal` (optional `jenkins` feature)

The crate still owns the Jenkins client, event codec, native and pipeline policy, workspace coverage, release inputs, and the install/setup binaries under `src/rust/forge-jenkins`. That is not covered by `forge-ci-service`.

## Final SHA

Cleanup commit: `f0017591f450c969a86bda784b68431ed2982038` on `feature/grok`.

This file is committed directly on top of that SHA. The branch tip after this commit is the final revision.
