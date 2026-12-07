# forge-ci

The `forge-ci` package contains the loopback service in `forge_ci::service` and
the [native verifier](VERIFIER.md) in `forge_ci::verifier`.

Loopback-only Rust CI/CD verifier microservice replacing Jenkins queueing,
monotonic run numbers, subprocess supervision around `forge-native-ci-check`,
and read-only build history.

## Components

- `manifest`: Computes the real canonical 64-hex SHA-256 `gate_manifest_sha256`
  for `forge-sdlc-jenkins-v4` scopes (`main`, `detached`, `branch/<slug>`)
  while preserving `gate_profile_ref` (`forge-sdlc-jenkins-v4:<scope>`). Rejects
  literal profile strings passed in place of a SHA-256 hash.
- `ledger`: Persistent single-slot FIFO queue + monotonic non-reused run-number
  ledger stored atomically in `<state_dir>/ledger.json` via `forge-clients::fs`.
  Mid-flight `Running` runs recover fail-closed as `Interrupted` / `Failed` on
  restart, while `Queued` entries retain their exact FIFO order and run numbers.
- `supervisor`: Single-slot execution loop over `forge-clients/process-streaming`
  enforcing cleared env, bounded log capture + streaming SHA-256, wall-clock
  timeout, cancellation, clean process-group reaping, and fail-closed
  `cleanup_confirmed` checking on optional verifier result receipts.
- `bridge` & `http`: Forge `Bridge` (`ci.verifier.{submit,status,result,cancel,history,shadow_compare}@1`)
  behind an authenticated loopback-only HTTP/1.1 front door (`127.0.0.1` +
  constant-time `Authorization: Bearer <token>`, `POST /forge/v1/dispatch`,
  `GET /v1/history` JSON/HTML, `GET /health`).
