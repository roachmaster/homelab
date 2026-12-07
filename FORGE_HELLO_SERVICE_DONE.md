# forge-hello-service reorganization

The crate at `src/rust/forge-hello-service` now follows the forge-postgres module blueprint where that shape fits a small HTTP service. `lib.rs` and every `mod.rs` declare modules and re-export only. `cargo test -p forge-hello-service` and `cargo check --workspace` both passed.

## What moved where

- `src/http.rs` split into `src/http/server.rs` (`HelloServer`: bind, accept loop, shutdown flags) and `src/http/connection.rs` (header read, JSON write, route dispatch). `src/http/mod.rs` re-exports `HelloServer`.
- Process startup left `src/main.rs` and landed in `src/boot/run.rs`. `main.rs` only calls `boot::run()` and maps failure to a non-zero exit code.
- `src/config.rs` moved to `src/boot/config.rs` (`HelloConfig`, `parse_args`). The crate root still publishes that module with `pub use boot::config`, so `forge_hello_service::config` and the root `parse_args` / `HelloConfig` paths stay the same.
- Boot-owned checks left `tests/http_contract.rs` and sit beside boot:
  - `src/boot/tests/config_offline.rs` (`parse_args_validates_inputs`)
  - `src/boot/tests/registration_offline.rs` (`boot_defers_the_listener_until_creation`)
  - `src/boot/tests/mod.rs` declares those two modules only.

`src/boot/registration.rs` (`register`, `assemble`, `HelloServerFactory`, binding constants) was already a leaf module and stayed there.

## Public paths

Unchanged for callers:

- `forge_hello_service::{boot, config, http, parse_args, HelloConfig, HelloServer}`
- `forge_hello_service::config::{parse_args, HelloConfig}`
- `forge_hello_service::http::HelloServer`
- `forge_hello_service::boot::{assemble, register, run, HelloServerFactory, GROUP_ID, SERVER_BINDING}`

`boot::run` is an added public entry. No dependent crate needed an edit.

## Adaptations from the blueprint

This service has no SQL, store ports, or policy layer, so `dao/`, `io_client/`, `manager/`, `task/`, and `util/` were not added. `boot/` is the composition root (typed config, registration, process run). `http/` is the I/O and request layer: listener in `server.rs`, one-connection protocol and routes in `connection.rs`.

The single binary stays `src/main.rs` rather than `src/bin/`. It is already only an exit-code wrapper.

`tests/http_contract.rs` stays a crate-root integration test. It is the loopback contract across boot and HTTP, and `src/rust/forge-repo-tools/resources/boot-check.yaml` names the integration target `http_contract`. Moving that file would force a dependent edit. Checks that prove boot alone live under `src/boot/tests/`.

There is no `boot/compatibility/` directory. The old `config` module path is preserved by re-exporting `boot::config` from `lib.rs`, not by a shim tree.

`parse_args` stays in `boot/config.rs` because it is part of the public `config` module, not only a binary helper.

## Verification

- `cargo test -p forge-hello-service` (from `src/rust`): passed. Unit tests `boot::tests::config_offline::parse_args_validates_inputs` and `boot::tests::registration_offline::boot_defers_the_listener_until_creation`, plus integration test `hello_healthz_and_readyz_contract`.
- `cargo check --workspace` (from `src/rust`): passed (`Finished dev profile`).

## Final SHA

Code layout: `ebcf63bfcc40bb727ccc72931f3297bb7d3b4e41` on `feature/grok`.

This file is committed directly on top of that SHA. The branch tip after this commit is the final revision.
