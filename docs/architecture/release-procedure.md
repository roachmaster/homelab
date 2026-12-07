# Single tested release procedure

This runbook documents the single release procedure implemented in
[`forge_repo_tools::release_procedure`](../../src/rust/authoring/forge-repo-tools/src/release_procedure.rs)
for merging an exact verified candidate, cleaning up merged temporary branches,
and rolling portal services without ad-hoc deployment mistakes.

## 1. Baked-in deployment checklist

Every release checkpoint validates all four post-mortem invariants **before**
running `git` or `systemctl`:

1. **Generated config path present**: `deploy.generated_config_path` is
   non-empty, traversal-free, and present on disk when `verify_config_path_exists`
   is set.
2. **Unauthenticated HTTP status is `401`**: unauthenticated dispatch/API probes
   expect `401` (never `403`).
3. **Entry bridge restart dependency listed**: restarting portal units requires
   naming `deploy.entry_bridge_dependency`.
4. **Bounded startup grace window**: startup readiness allows `1..=120` seconds
   before declaring a startup timeout fatal.

## 2. Ordered execution steps

1. Validate the delivery checkpoint JSON and its 4-point checklist.
2. Verify `refs/heads/main` matches `expected_main`.
3. Fast-forward merge `candidate_commit` (`git merge --ff-only`).
4. Delete only temporary merged branches listed in `cleanup_branches` (`main`,
   `master`, and `feature/*` persistent branches are always refused).
5. Restart `portal_api_unit`, `portal_web_unit`, and `entry_bridge_dependency`.
6. Wait cleanly under `startup_grace_seconds` (`systemctl is-active --wait`).
7. Probe `probe_url` and assert HTTP `401`.

## 3. Dry-run rehearsal and durable receipt

Rehearse any checkpoint safely with zero git or service side effects before live
release execution:

```sh
cargo run --manifest-path src/rust/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- \
  release-procedure --checkpoint path/to/checkpoint.json --out path/to/release-record.json --dry-run
```

Replace `--dry-run` with `--execute` for the live run. The written JSON record
captures `checkpoint_sha256`, `merged_commit`, `cleaned_branches`,
`restarts_recorded`, and per-step status for downstream audit and takeover
records.
