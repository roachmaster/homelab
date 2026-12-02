# Current Homelab handoff

Codex owns the Rust deployment cutoff on `feature/codex`. On November 28,
the live v4 publisher submitted merged main `d1902d5a` to Jenkins. Build #162
passed all 46 checks on schema 56. Its receipt supplied 46 stage results and
521 log chunks. The runner, four coding workers and publisher were running Rust.
The Rust PostgreSQL proxy, external delivery and GPU worker are also in main.

MCP is live on Rust `a93c733c`. The endpoint returns task briefs by default;
agents pull assignment, metadata and paged query results when needed.

In-memory tests now cover MCP task reads, Jenkins delivery retries and receipts,
and post-merge polling, source mismatches and cancellation. The two new
forge-scene features run with the branch suite.

Native Plan, independent review and implementation now advance on one database
transaction in disposable PostgreSQL. A fresh schema 56 backup passed a restore
check across 72 tables and 123 foreign keys. Build #162 exposed a live stage-event
binding error, an older release blocking the queue, and a candidate health check
that read the session token from the wrong response field. For rollout status,
check the current main verification, release receipt and serving portal identity.

Migration 56 is live. Migration 57 passed rehearsal on backup data. The optional proxy
transport switch (55) and the digest-column drop have separate cutovers.
Preserve applied migrations, historical receipts, budgets and the unresolved
rollback journal for `4d8ee580`. Branch backend tests skip disposable PostgreSQL.
Main runs the database and real-browser suites.

Send the task UUID, outcome and next action. Connected agents retrieve details
through MCP. Sandboxed workers use their staged artifacts.
Read the relevant section of the [checkpoint archive](AGENT_WORK_HISTORY.md)
when tracing an earlier decision or looking up a receipt.
