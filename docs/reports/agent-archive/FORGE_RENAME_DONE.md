# Forge rename

`forge-jenkins` is now `forge-ci-common`. The crate is the shared CI library. Jenkins binaries, the CI-agent unit, and the Postgres channel and SQL function names were not renamed; they are not the crate.

## Renamed

- Directory `src/rust/forge-jenkins` → `src/rust/forge-ci-common`.
- Package name `forge-jenkins` → `forge-ci-common` in the crate `Cargo.toml`. The library target is the default `forge_ci_common` (the manifest does not set `[lib] name`).
- Workspace member and `[workspace.dependencies]` entry in `src/rust/Cargo.toml`, and the package name in `src/rust/Cargo.lock`.
- Rust imports `forge_jenkins::` → `forge_ci_common::`, plus path and policy strings that named the crate.
- Architecture doc `docs/architecture/forge-jenkins.md` → `docs/architecture/forge-ci-common.md`.
- Scene BDD `forge_jenkins_boot.feature` / `bdd_forge_jenkins_boot.rs` → `forge_ci_common_boot.feature` / `bdd_forge_ci_common_boot.rs`.

Commits on `feature/grok`:

- `40f3e6a3c5a3f03ecd5458c35b4d9e287779970c` rename the package
- `dfaeef0cda465a3648aa3d6f23278c926e0e6aed` point Rust imports at `forge_ci_common`
- `07100a4867285ee216b545e5182d98292c7e6d1d` point policy and path references at `forge-ci-common`
- `4b7a61691d159071ca94ea2a6d54369421a9ef56` point architecture and deploy docs at `forge-ci-common`
- `6e2ba466ed1d262abea1434a83e538e91fb7fbc0` note the rename on the dependency-tree status line

## Dependent crates updated

Each kept its existing version, path, or workspace inheritance.

- `forge-ci-service` — `forge-ci-common.workspace = true`
- `forge-ci-verifier` — `forge-ci-common.workspace = true`
- `forge-work-publication` — `forge-ci-common.workspace = true`
- `forge-work-worker` — `forge-ci-common.workspace = true`
- `forge-portal-release-actor` — `forge-ci-common.workspace = true`
- `forge-postgres` — `forge-ci-common.workspace = true`
- `forge-host` — workspace dependency, plus `forge-ci-common/test-doubles`
- `forge-k8s` — path dependency
- `forge-scene` — path dependency with `test-doubles`
- `forge-local` — optional path dependency, selected by the `jenkins` feature
- `forge-terminal` — optional path dependency, selected by the `jenkins` feature
- `forge-ci-common/tests/consumer` — path dependency on the parent crate

## Left as history

These still say `forge-jenkins` or `forge_jenkins` because they record a past tree:

- `FORGE_CLEANUP_DONE.md` — the keep verdict, written before this rename
- `AGENT_WORK_HISTORY.md`
- `docs/reports/wave5-offline-verification-20261206/` — logs and coverage tables from that run
- `docs/reports/event-stream-stability-20261125.md` — dated note of a `forge-jenkins-ci-agent.service` restart
- `docs/architecture/crate-dependency-tree.md` — the 2026-11-22 trace (tables, feature list, and narrative) still uses the name from that commit. The status line and the Keep bullet now say the crate was later renamed to `forge-ci-common`.
- `src/resources/deploy/mission-control/ci-service/README.md` — 2026-12-01 observation that `forge-jenkins-ci-agent.service` was masked

`AGENT_WORK.md` was not edited. It does not name the crate.

## Left because they are not the crate

These identifiers still contain the old spelling and still name a live binary, unit, or database object:

- Binaries `forge-jenkins-install`, `forge-jenkins-client-token`, `forge-jenkins-connect-github`, and `forge-jenkins-setup-ci` (targets, source paths, and the deploy README)
- Systemd unit `forge-jenkins-ci-agent.service` (`forge-jenkins-setup-ci.rs`, `forge-external-delivery.service`, and the Jenkins deploy README)
- Dated oneshot units recorded in that README: `forge-jenkins-install-20261120.service`, `forge-jenkins-verify-20261120.service`, `forge-jenkins-github-access-20261121.service`
- Postgres `NOTIFY` channel `forge_jenkins_events` (`forge-ci-common` `store.rs`, `forge-postgres` proxy `catalog.json`, `forge-pg-proxy-inventory.md`, `docs/proposals/postgres-queue-split.md`)
- SQL function `forge_jenkins_api.emit_event` (`forge-postgres` delivery CI offline test)

## Final SHA

Last rename commit: `6e2ba466ed1d262abea1434a83e538e91fb7fbc0` on `feature/grok`.

This file is committed directly on top of that SHA. The branch tip after this commit is the final revision.
