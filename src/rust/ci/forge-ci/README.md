# forge-ci

The `forge-ci` package contains the loopback service in `forge_ci::service` and
the [native verifier](VERIFIER.md) in `forge_ci::verifier`.
The daemon executable is built by the runtime workspace’s `forge-ci-service` package.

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
- `bridge` & `http`: Forge `Bridge` (`ci.verifier.{submit,status,result,cancel,history}@1`)
  behind an authenticated loopback-only HTTP/1.1 front door (`127.0.0.1` +
  constant-time `Authorization: Bearer <token>`, `POST /forge/v1/dispatch`,
  `GET /v1/history` JSON/HTML, `GET /health`).

## Guardian Order 2

`guardian.order2.verify@1` accepts an exact candidate commit and tree in an
authenticated dispatch. Set `order2_command` in the CI service JSON to the
absolute path of a trusted embedded-suite launcher. The launcher receives the
commit and tree as two arguments, verifies that tree before running the suite,
and writes a JSON receipt containing `candidate` and `outcome` to stdout. It
exits 0 for a pass and 1 for a structured failure. The launcher owns source
isolation, embedded fixtures, and any suite-specific report referenced by the
receipt. The service checks the candidate, exit code, and process cleanup
before returning the verdict. An absent launcher returns HTTP 503.

The release launcher is `bin/forge-order2-check`. It uses the installed
`forge-native-ci-check` through non-interactive sudo. Before dispatch, stage
the native v4 request and matching Git bundle for scope `branch/order2` under
the native spool root. The action UUID is RFC 9562 UUIDv8 made from the first
16 bytes of SHA-256 over `forge-order2-action-v1\0` (a trailing NUL), the
40 ASCII commit digits, and the 40 ASCII tree digits, with version and
variant bits set. Usage and infrastructure errors exit 2 with empty stdout.
Failure receipts identify the native phase and reference the protected native
action log by SHA-256.

Set the guardian's `FORGE_CI_DISPATCH_URL` to the CI dispatch endpoint,
including `/forge/v1/dispatch`. Set `FORGE_CI_DISPATCH_TOKEN_FILE` to the path
of the mounted Secret containing the CI endpoint's bearer token.
