# Slice 2 dual-write cancel verification

Base revision `2e397e2185bb134d2fca4508917316a2b65cfca5`. The test started from `refs/harvest/dwfix` (`75f261d11b7d0fe6409b4f7ff7b83127ce4fcdff`). The verified test blob is `d2ff92980acec75026ad3ac49fbdd4b48aa81875`.

## Cause and repair

- The harvest patch added the synchronous `ReviewDecide` dispatch at `kernel_slice2_dual_write.rs:384–392` in `75f261d11b`. `WorkApiService::review_decide` calls the native control port before falling through to the standalone store at `src/rust/runtime/forge-work/src/work_api/service.rs:796–818`.
- The dispatch caller waits in `send_request` on the reply channel's unbounded `recv()` at `src/rust/runtime/forge-postgres/src/boot/runner_composition/control.rs:59–69`. The request is `NativeReviewDecide` (lines 87–94). The workflow thread is the intended producer, draining requests at lines 189–205 and sending the reply at lines 231–254. The test created the service at `kernel_slice2_dual_write.rs:120` in the harvest revision and kept the receiver alive in the unstarted `RunnerWork.workflow_thread`. The factory stores that receiver at `src/rust/runtime/forge-postgres/src/boot/runner_composition/entrypoints.rs:151–157`. The producer never started. No workflow-thread database connection existed in that fixture, and the PostgreSQL broken-pipe entry alone does not identify the client that disconnected.
- The fixed test starts the production workflow receiver around `ReviewDecide` and bounds dispatch and shutdown at `kernel_slice2_dual_write.rs:406–429`. The async grant and legacy seed waits also have 20-second deadlines. The test verifies the M0054 standalone `awaiting_review` rejection, the reviewed-task cancel via `ReviewDecide`, and the queued-task cancel via admission. The timeline and relay assertions run against the real PostgreSQL adapters.

## Verification

Compiled with `cargo test --offline --locked --manifest-path src/rust/runtime/Cargo.toml -p forge-postgres --features test-support --test kernel_slice2_dual_write --no-run` using Rust 1.97.1. Each run used the compiled test binary with `--nocapture` under `/workspace/q13b-tools/run-with-pg16`, with `FORGE_REQUIRE_DISPOSABLE_POSTGRES=1` and an outer `timeout -k 5s 110s`. The runner provided socket-only PostgreSQL 16.14.

| Run | Wall time | Outcome |
| --- | ---: | --- |
| Fixed, 1 | 17.989 s | Exit 0, both tests passed |
| Fixed, 2 | 18.420 s | Exit 0, both tests passed |
| Fixed, 3 | 35.133 s | Exit 0, both tests passed |
| Scratch, expected `Succeeded` after review cancel | 21.893 s | Exit 101, assertion reported actual `Cancelled` |
| Scratch, retained the receiver without spawning its producer | 37.130 s | Exit 101, `waiting for ReviewDecide dispatch: Timeout` |

The original harvest binary's focused run did not return before the 25-second watchdog and was killed at 30.003 seconds (exit 137). Its PostgreSQL log also recorded a broken pipe. The missing-producer control isolates the reply wait and fails on the internal deadline before the external watchdog.

`rustfmt --edition 2021 --check` on the test and `git diff --check` passed. The PG16 runs had zero skips. The build emitted two existing unused-import warnings in `forge-work`. Broader suites and promotion stages were outside this focused check. Scratch variants and all job build outputs were removed before closing. The shared Cargo registry was preserved.

Verdict: PASS
