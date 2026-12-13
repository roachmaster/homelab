# Repo CI build-directory isolation

Base commit `3cd569f81d4fa0f10830daeeee285d51cbaafba4` was
`origin/main` at launch. Verification used Cargo and rustc 1.97.1 on
x86_64 Linux with the checked-in lockfiles.

## CI entry points

- `Makefile` exports a Cargo build directory under
  `CARGO_TARGET_DIR/workspace-build/{workspace-path-hash}`. It applies to
  `make ci`, recursive Make recipes, and Cargo subprocesses launched by the
  repository tool. The shared final target paths still serve UI tooling and
  binary packaging.
- `.github/workflows/rust.yml` inherits isolation through Make for its
  full check and runtime build jobs. Its PR fast gate also exports the
  setting through `GITHUB_ENV` for direct Cargo and affected-build calls.
  The setup shell step emitted the expected pair of paths when run locally.
- `src/rust/.cargo/config.toml` supplies the same workspace hash layout
  under `src/rust/target/workspace-build` for direct Cargo calls launched
  from the Rust workspace directories. Cargo discovers config relative
  to the working directory, so Make and the fast gate explicitly supply
  their own paths for calls from the repository root.
- Forge CI's mechanical phase graph in
  `src/rust/ci/forge-ci-common/resources/native_policy.yaml` calls Make for
  dependency checks, compilation, tests, UI compilation, and backend suites.
  Those phases inherit the Make setting without a policy change.
  `.github/workflows/ide-ui-browser.yml` also uses Make for its multi-workspace
  browser build. Its direct harness test runs in the authoring workspace only.

## Fail-first and isolated replay

Both runs used the same external `CARGO_TARGET_DIR` and the following
sequence, with the working directories shown. Both used
`CARGO_INCREMENTAL=0`, five build jobs, and debug information disabled for
dev and test profiles.

| Step | Working directory | Command |
| --- | --- | --- |
| Warm applications | `src/rust/applications` | `cargo test --offline --locked --no-fail-fast` |
| Build the Forge Agent test consumer | `src/rust/authoring` | `cargo test --offline --locked --workspace --test process --no-run` |
| Retest applications | `src/rust/applications` | `cargo test --offline --locked --no-fail-fast` |

For the fail-first run, setting `CARGO_BUILD_BUILD_DIR=$CARGO_TARGET_DIR`
recreated Cargo's original shared build layout. The warm-up passed 305
tests, the authoring build succeeded, and the final applications command
exited 101 with 52 E0277 diagnostics in the targets Cargo scheduled. A
focused rerun in that poisoned directory with
`cargo test --offline --locked -j 8 -p forge-portal-web --no-fail-fast`
and a `--test` argument for each target below exited 101 with exactly 38
E0277 diagnostics. The diagnostics identified distinct `serde_core` crate
identities.

| Target | E0277 diagnostics |
| --- | ---: |
| `work_review` | 17 |
| `work_task_scopes` | 6 |
| `work_metadata_negotiation` | 5 |
| `offline_batch7c_ui_coverage` | 6 |
| `offline_batch7d_agents_dispatch` | 1 |
| `mail_archive` | 3 |

For the isolated replay, a temporary Make recipe included the repository
Makefile and launched the same sequence with its exported build-directory
setting. Cargo metadata reported the same final target parent and distinct
intermediate paths under it.

| Workspace | Intermediate path relative to the shared target |
| --- | --- |
| Authoring | `workspace-build/63/c916cfa992de36` |
| Applications | `workspace-build/03/ca3755cd8ce590` |

Both applications runs passed 305 tests with zero failures or skips, and
the authoring consumer compiled successfully between them. The applications
Portal rlib retained SHA-256 prefix `ac497aec65b5` across the authoring
build and final test run. The authoring rlib had prefix `5b60c9354a07`.

## Matrix and cleanup

`make check-feature-matrix` exited 0 with 28 checks across five packages.
The seven Portal checks covered no default features and each of
`build-assets`, `default`, `host`, `playtest-mount`, `studio-mount`,
and `test-doubles` individually.

The diff contains the Makefile, Rust Cargo configuration, Rust CI workflow,
and this report. No Rust source, crate manifest, or test changed.
`git diff --check` passed. Job-owned Cargo build outputs were deleted
before writing this report. Both checkout target paths were absent, and
the shared Cargo registry and pre-existing untracked files were preserved.

Verdict: PASS. The shared build directory reproduced all 38 focused E0277 errors, the isolated replay passed all 305 applications tests, and the full feature matrix passed.
