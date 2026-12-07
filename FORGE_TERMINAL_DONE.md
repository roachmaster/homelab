# forge-terminal reorganization — done

Pure reorganization of `src/rust/forge-terminal` following
`docs/architecture/forge-postgres-module-blueprint.md`. Every `lib.rs` and
`mod.rs` is reference-only (module declarations and `pub use` re-exports).
Files are grouped by the terminal responsibilities this crate actually has.
Tests that already lived inside `src/` sit beside the layer they prove.
No behavior changes, no logic edits, no new dependencies.

`cargo test` and `cargo check` were not run. This round is restructuring
only; build verification happens separately.

## Steps completed

1. `aaab7595b1023f7301121dc5014af4b1fd84840a` — jobs codec and startup identity
   left `src/jobs.rs` for `src/jobs/`.
2. `475a972a435864626adc4113ac405345627d690e` — Jenkins client and command
   codec left `src/jenkins.rs` for `src/jenkins/`.
3. `9e8cc791601d0e3831faea1dcb078e515091687d` — session runner and output
   formatting left `src/terminal.rs` for `src/terminal/`.
4. `537b53b366fe6b2a99daefd061011a816f91a0aa` — startup options, command
   decode, session grammar, and text escaping left `src/parser.rs` for
   `src/parser/`.
5. `772e4b4371608654c8e46abc180724afcbd9dc5e` — console request types, stream
   client, and stdio registration left `src/console.rs` for `src/console/`.
6. This file records the final layout.

## Final layout

```text
src/rust/forge-terminal/
  Cargo.toml
  README.md
  tests/                         # crate-root integration tests (public facade / binaries)
    binary.rs
    durable_jobs.rs
    jenkins.rs
    jobs.rs
    metadata_help.rs
    terminal.rs
  src/
    lib.rs                       # facade: mod decls + pub use terminal::{format_output, run}
    main.rs                      # thin `forge` binary: argv + exit code
    help.rs                      # help presentation (one leaf module, not a mod.rs)
    bin/forge-jobs.rs            # `forge-jobs` process entry (durable-jobs, unix)
    console/
      mod.rs                     # reference-only
      request.rs                 # ConsoleRequest, ConsoleResponse, InputLine, MAX_LINE_BYTES
      stream.rs                  # StreamConsole over injected readers and writers
      stdio.rs                   # StdioConsole, StdioFactory, register_stdio
    parser/
      mod.rs                     # reference-only
      options.rs                 # Mode, Options, parse_options
      command.rs                 # decode
      session.rs                 # decode_session, session_arguments
      text.rs                    # quote_os, safe_text
    terminal/
      mod.rs                     # reference-only
      run.rs                     # one local invocation
      output.rs                  # format_output
      tests/mod.rs               # reference-only
      tests/help.rs              # help reads descriptors without calling capability clients
    jenkins/                     # #[cfg(feature = "jenkins")], private
      mod.rs                     # reference-only
      client.rs                  # ConfiguredClient, configured
      codec.rs                   # is_jenkins, decode, format_output
      tests/mod.rs               # reference-only
      tests/codec.rs
    jobs/                        # #[cfg(feature = "jobs")], private
      mod.rs                     # reference-only
      codec.rs                   # is_job, decode, format_output
      identity.rs                # fresh_base
      tests/mod.rs               # reference-only
      tests/identity.rs
```

## Public paths (preserved)

`src/lib.rs` is unchanged from before the reorganization. Callers still use:

- `forge_terminal::{format_output, run}`
- `forge_terminal::console::{ConsoleRequest, ConsoleResponse, InputLine, MAX_LINE_BYTES, StreamConsole, StdioConsole, StdioFactory, register_stdio}`
- `forge_terminal::help::{HelpOption, HELP_OPTION, usage, catalog, command_help}`
- `forge_terminal::parser::{decode, decode_session, session_arguments, parse_options, Mode, Options, quote_os, safe_text}`

`jenkins` and `jobs` stay private. Their `pub(crate)` items are re-exported
from the owning `mod.rs`, so `terminal` and `parser` did not need new paths.
No dependent crate needed an edit.

## Test placement

- `src/jenkins/tests/`, `src/jobs/tests/`, and `src/terminal/tests/` are the
  former `jenkins_test.rs`, `jobs_test.rs`, and `terminal_help_test.rs`
  siblings. Each `tests/mod.rs` only declares its test modules, and each
  parent `mod.rs` wires them with `#[cfg(test)] mod tests`.
- Crate-root integration tests stay in `tests/`. They exercise the public
  facade and the real binaries across layers (`terminal.rs`, `metadata_help.rs`,
  `jobs.rs`, `jenkins.rs`, `binary.rs`, `durable_jobs.rs`).

## Adaptations from the blueprint

This is a local terminal adapter, not a boot-managed database crate. `dao/`,
`task/`, `manager/`, `io_client/`, and `util/` were not added.

- `console/` is the I/O boundary: request types, the stream client, and the
  stdio factory.
- `parser/` is argv and session decoding, plus text escaping.
- `terminal/` is the invocation runner and application-output presentation.
- `help.rs` stays a single module file. It is one presentation responsibility
  and is not a `lib.rs` or `mod.rs`, so the types and functions belong in it.
- `jenkins/` and `jobs/` are feature-gated private port adapters (client or
  identity, plus codec). They are not strategy trees under a forced `dao/`
  or `manager/`.
- `src/main.rs` stays the thin `forge` entry (argv in, exit code out). The
  durable-jobs executable stays `src/bin/forge-jobs.rs`: its uid check, argv
  grammar, store/worker wiring, and signal supervision are that process
  entry, not a shared library layer.
- There is no `compatibility/` directory. Moved public paths are preserved
  by re-exports on the owning module and on `lib.rs`.
- No new crate-wide error type was introduced. Usage and runtime failures
  stay `String` and the runner's private `Failure`.

## Final SHA

Code layout: `772e4b4371608654c8e46abc180724afcbd9dc5e` on `feature/grok`.

This file is committed directly on top of that SHA. The branch tip after this
commit is the final revision.
