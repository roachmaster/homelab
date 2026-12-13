# Stage-2 MCP submission repair

**Verdict: PASS for pod compilation and runnable tests. PostgreSQL 16 host verification is pending.**

Each rollback fixture now submits its function and trigger as separate statements in that order. The PostgreSQL test fixture uses `batch_execute` and reports server errors as `db error [SQLSTATE]: message`. The code diff covers the three fenced test and test-support files. `git diff --check` passed.

| Pod check under `umask 0002` | Result |
| --- | --- |
| `cargo test -p forge-host --test mcp_task_submit` | Compiled and exited 0. Five cases ran and passed. Five returned early with explicit PostgreSQL 16 skips, including both repaired cases. |
| `cargo test -p forge-postgres` | Compiled and exited 0. Cargo reported 221 passes, including four cases that returned early with explicit PostgreSQL 16 skips. |

Cargo emitted unused-import warnings in existing library code. Muse's gate will run `FORGE_REQUIRE_DISPOSABLE_POSTGRES=1 cargo test -p forge-host --test mcp_task_submit` under `umask 0002`, targeting ten executed passes.

The assigned `feature/codex` checkout started at `e77254a67` (PR #194), a descendant of the requested `3521fc6ce` base with identical contents in the three fenced files. The per-job Cargo target was deleted, the checkout had no `target/` directory, and the shared Cargo registry was preserved.
