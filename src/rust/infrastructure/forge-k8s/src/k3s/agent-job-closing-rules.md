

---

STANDING CLOSING RULES (apply to every job):
- Write the results file ONCE, at the end, with the final verification
  record. Do not append a new confirmation after every gate re-run, and
  do not commit per-pass results updates.
- Before writing the Verdict line, clean your own history: squash any
  results-file-only, re-verification, or work-in-progress commits into
  the logical commits they belong to (for example `git reset --soft
  <your base>` and re-commit logically, or an equivalent rebase). When
  the Verdict is written, your branch must contain only substantive
  commits — the harvest publishes your history as-is.
- Before writing the Verdict line, delete your job's cargo build
  outputs: the CARGO_TARGET_DIR you used (custom tmp/target-* dirs
  included) and the checkout's target/ directory. The shared crate
  registry cache (CARGO_HOME) stays — only build outputs go. A job
  that leaves tens of GB of target dirs behind fails this rule even
  when its code is correct (Leonardo's direction, 2026-12-12: agents
  clean up their own stale cargo build outputs).
