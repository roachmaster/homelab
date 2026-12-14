# forge-work standalone build repair

Baseline `43cdab795d647e7138a536115f00e60fc577a14d` from the launcher’s `origin/main` checkout. Tested source tree `27a256452fecf0120d8faadde090c2e781ba3c39` excludes this report. Rust and Cargo were both 1.97.1. The launcher checked out the baseline detached for the `feature/codex` job. The existing local `feature/codex` worktree contains unpublished work and its ref was preserved.

## Reproduction on unmodified main

From `src/rust/runtime`, `cargo test -p forge-work --locked` exited 101 during compilation. Cargo reported 12 E0277 errors for the library and 12 for the library test build. The compiler headlines and locations follow, including repeated diagnostics from the two builds. Zero tests ran.

```text
error[E0277]: the trait bound `Uuid: serde::Serialize` is not satisfied
    --> forge-work/src/branch_guardian/dlq/rca.rs:73:39
error[E0277]: the trait bound `Uuid: serde::Deserialize<'de>` is not satisfied
    --> forge-work/src/branch_guardian/dlq/rca.rs:75:17
error[E0277]: the trait bound `Uuid: serde::Deserialize<'de>` is not satisfied
    --> forge-work/src/branch_guardian/dlq/rca.rs:76:20
error[E0277]: the trait bound `Uuid: serde::Deserialize<'de>` is not satisfied
    --> forge-work/src/branch_guardian/dlq/rca.rs:77:23
error[E0277]: the trait bound `Uuid: serde::Deserialize<'de>` is not satisfied
    --> forge-work/src/branch_guardian/dlq/rca.rs:78:39
error[E0277]: the trait bound `Uuid: serde::Deserialize<'de>` is not satisfied
    --> forge-work/src/branch_guardian/dlq/rca.rs:75:17
error[E0277]: the trait bound `Uuid: serde::Deserialize<'de>` is not satisfied
    --> forge-work/src/branch_guardian/dlq/rca.rs:76:20
error[E0277]: the trait bound `Uuid: serde::Deserialize<'de>` is not satisfied
    --> forge-work/src/branch_guardian/dlq/rca.rs:77:23
error[E0277]: the trait bound `Uuid: serde::Deserialize<'de>` is not satisfied
    --> forge-work/src/branch_guardian/dlq/rca.rs:78:39
error[E0277]: the trait bound `Uuid: serde::Deserialize<'de>` is not satisfied
  --> forge-work/src/branch_guardian/dlq/rca.rs:73:50
error[E0277]: the trait bound `Uuid: serde::Serialize` is not satisfied
   --> forge-work/src/branch_guardian/dlq/rca.rs:206:23
error[E0277]: the trait bound `Uuid: serde::Serialize` is not satisfied
   --> forge-work/src/branch_guardian/dlq/rca.rs:206:23
error[E0277]: the trait bound `uuid::Uuid: serde::Serialize` is not satisfied
    --> forge-work/src/branch_guardian/dlq/rca.rs:73:39
error[E0277]: the trait bound `uuid::Uuid: serde::Deserialize<'de>` is not satisfied
    --> forge-work/src/branch_guardian/dlq/rca.rs:75:17
error[E0277]: the trait bound `uuid::Uuid: serde::Deserialize<'de>` is not satisfied
    --> forge-work/src/branch_guardian/dlq/rca.rs:76:20
error[E0277]: the trait bound `uuid::Uuid: serde::Deserialize<'de>` is not satisfied
    --> forge-work/src/branch_guardian/dlq/rca.rs:77:23
error[E0277]: the trait bound `uuid::Uuid: serde::Deserialize<'de>` is not satisfied
    --> forge-work/src/branch_guardian/dlq/rca.rs:78:39
error[E0277]: the trait bound `uuid::Uuid: serde::Deserialize<'de>` is not satisfied
    --> forge-work/src/branch_guardian/dlq/rca.rs:75:17
error[E0277]: the trait bound `uuid::Uuid: serde::Deserialize<'de>` is not satisfied
    --> forge-work/src/branch_guardian/dlq/rca.rs:76:20
error[E0277]: the trait bound `uuid::Uuid: serde::Deserialize<'de>` is not satisfied
    --> forge-work/src/branch_guardian/dlq/rca.rs:77:23
error[E0277]: the trait bound `uuid::Uuid: serde::Deserialize<'de>` is not satisfied
    --> forge-work/src/branch_guardian/dlq/rca.rs:78:39
error[E0277]: the trait bound `uuid::Uuid: serde::Deserialize<'de>` is not satisfied
  --> forge-work/src/branch_guardian/dlq/rca.rs:73:50
error[E0277]: the trait bound `uuid::Uuid: serde::Serialize` is not satisfied
   --> forge-work/src/branch_guardian/dlq/rca.rs:206:23
error[E0277]: the trait bound `uuid::Uuid: serde::Serialize` is not satisfied
   --> forge-work/src/branch_guardian/dlq/rca.rs:206:23
```

## Manifest change

Enable `serde` directly on the existing `uuid` dependency and remove the redundant `uuid/serde` activation from `worker`. The branch guardian DLQ compiles by default and derives Serde traits for UUID fields. The diff contains only this manifest change and this report. The lockfiles, production modules and tests are untouched.

## Verification

All test commands ran from `src/rust/runtime` with a job-specific Cargo target directory.

| Command | Result |
| --- | --- |
| `cargo test -p forge-work --locked` | Exit 101. Zero tests ran. The UUID diagnostics cleared, and the Q17 integration target failed with three E0433 errors. |
| `cargo test -p forge-work --locked --lib` | Exit 0. 257 passed, 0 failed, 0 ignored, 0 filtered out. |
| `cargo test -p forge-work -p forge-postgres --locked` | Exit 0. 1,021 passed, 0 failed, 0 ignored, 0 filtered out. All five tests in the Q17 target passed. |

The combined invocation enables `publication` (which enables `worker`) through `forge-postgres`’s dependency on `forge-work`. Existing feature selection left the Postgres `test-support` and `test-doubles` scenarios outside this run.

```text
error[E0433]: cannot find `publication` in `forge_work`
  --> forge-work/tests/q17_work_queue_cli_and_artifacts.rs:9:17
error[E0433]: cannot find `worker` in `forge_work`
  --> forge-work/tests/q17_work_queue_cli_and_artifacts.rs:24:17
error[E0433]: cannot find `worker` in `forge_work`
  --> forge-work/tests/q17_work_queue_cli_and_artifacts.rs:25:17
```

## Repository policy checks

From the checkout root, ran the same native tool commands used by the Makefile for these checks.

`cargo run --quiet --manifest-path src/rust/authoring/forge-repo-tools/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-deps /workspace/homelab/src/rust`

Exit 0.

```text
PASS: 31 workspace packages satisfy the direct dependency policy and acyclic package graph
PASS: 29 in-memory negative architecture fixtures rejected
PASS: 40 independently resolved consumer profiles
PASS: UI, Portal and Studio have zero WASM expansion; playtest adds the engine and digest verifier
PASS: node-only terminal omits native disk and process capabilities
```

`cargo run --quiet --manifest-path src/rust/authoring/forge-repo-tools/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- check-reachability /workspace/homelab`

Exit 0.

```text
Reachability guard: 0 error(s) (1683 files scanned, 66 production binaries, 1586 reachable files, 27 destinations, 31 consumers, 123 registrars, 25 deferred)
```

`git diff --cached --check` passed. Before writing this report, the job target and its baseline intermediates under `src/rust/target/workspace-build` were removed. The checkout root had no `target/`. The shared crate cache and pre-existing build outputs were preserved. The launcher checkout had no intermediate commits to squash.

The full standalone command remains blocked by the existing Q17 target’s unconditional imports of feature-gated APIs. Passing it within this slice would require skipping tests, changing the default availability of those production APIs, or restructuring the integration tests. The assignment limits the change to dependency feature wiring and requires preserving standalone feature selection and test coverage.

Verdict: BLOCKED
