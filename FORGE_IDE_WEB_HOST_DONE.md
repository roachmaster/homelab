# `forge-ide-web-host` Module Reorganization — Complete

Reorganization of `src/rust/forge-ide-web-host` on branch `feature/agy` following the `forge-postgres` blueprint (`docs/architecture/forge-postgres-module-blueprint.md`) is complete.

Final restructuring commit SHA: `7ce6d7989a26dffc41d3b2c458a454c18136f477`

## Commit History (`origin/main..HEAD`)

1. `0122ae3b1` — `refactor(forge-ide-web-host): make design/mod.rs reference-only`
2. `1ab9d943b` — `refactor(forge-ide-web-host): split http module with reference-only mod.rs and tests/`
3. `6bc088a70` — `refactor(forge-ide-web-host): split service module with reference-only mod.rs`
4. `c9bf54b1b` — `refactor(forge-ide-web-host): align boot module with blueprint layout`
5. `5b593bd3d` — `refactor(forge-ide-web-host): group assets and character assets under assets/ with tests/`
6. `8db9bf55a` — `refactor(forge-ide-web-host): group upstream relays under relays/ with tests/`
7. `a2254a55a` — `refactor(forge-ide-web-host): group session and workspace under session/ with tests/`
8. `7ce6d7989` — `refactor(forge-ide-web-host): move projection into service module`

## What Moved Where

| Before (`origin/main`) | After (`feature/agy`) |
|---|---|
| `src/lib.rs` (flat module list) | `src/lib.rs` (reference-only facade over 6 domain modules + stable public re-exports) |
| `src/assets.rs`, `src/character_assets.rs`, `src/assets_test.rs` | `src/assets/{mod.rs, bundle.rs, character.rs, tests/{mod.rs, bundle.rs}}` (and updated relative paths in `resources/{embedded,character}_assets.yaml`) |
| `src/config.rs`, `src/host.rs`, `src/boot/{mod.rs, registration.rs, memory.rs, tests.rs}` | `src/boot/{mod.rs, config.rs, error.rs, memory.rs, registration.rs, compatibility/{mod.rs, host.rs}, tests/{mod.rs, registration.rs}}` |
| `src/design/mod.rs` (contained DOM/page definitions) | `src/design/{mod.rs, dom.rs, page.rs, ...}` (`design/mod.rs` is now reference-only; build-time generator wired from `build.rs`) |
| `src/http.rs`, `src/http_pool.rs` (with inline pool tests) | `src/http/{mod.rs, adapter.rs, pool.rs, tests/{mod.rs, pool.rs}}` |
| `src/chat.rs`, `src/presence.rs`, `src/presence_test.rs`, `src/studio.rs`, `src/usage.rs`, `src/work.rs` | `src/relays/{mod.rs, chat.rs, presence.rs, studio.rs, usage.rs, work.rs, tests/{mod.rs, presence.rs}}` |
| `src/service.rs`, `src/edit_write.rs`, `src/projection.rs` | `src/service/{mod.rs, dispatch.rs, edit_write.rs, factory.rs, host.rs, inspection.rs, projection.rs, state.rs}` |
| `src/session.rs`, `src/workspace.rs`, `src/workspace_test.rs` | `src/session/{mod.rs, state.rs, workspace.rs, tests/{mod.rs, workspace.rs}}` |
| `src/bin/forge-ide-web-host.rs` | Preserved in `src/bin/` as the process entry point |

## Final Layout

```text
src/rust/forge-ide-web-host/src/
  lib.rs                   # reference-only facade + stable public re-exports
  bin/
    forge-ide-web-host.rs  # CLI entry point (--config, --pairing-file)
  assets/                  # static UI, cooked game, replay-archive & character assets
    mod.rs
    bundle.rs
    character.rs
    tests/
      mod.rs
      bundle.rs
  boot/                    # composition root: config, errors, registration, doubles, shims
    mod.rs
    config.rs
    error.rs
    memory.rs              # gated by #[cfg(any(test, feature = "test-doubles"))]
    registration.rs
    compatibility/
      mod.rs
      host.rs              # legacy register_host / register_host_legacy shims
    tests/
      mod.rs
      registration.rs
  design/                  # build-time HTML/CSS/JS emitter (loaded by build.rs)
    mod.rs                 # reference-only
    dom.rs
    page.rs
    ...
  http/                    # narrow synchronous HTTP/1.1 adapter & reader pool
    mod.rs
    adapter.rs
    pool.rs
    tests/
      mod.rs
      pool.rs
  relays/                  # upstream loopback HTTP relays (chat, presence, studio, usage, work)
    mod.rs
    chat.rs
    presence.rs
    studio.rs
    usage.rs
    work.rs
    tests/
      mod.rs
      presence.rs
  service/                 # host runtime, factory, inspection port, report projection, dispatch, managed edits
    mod.rs
    dispatch.rs
    edit_write.rs
    factory.rs
    host.rs
    inspection.rs
    projection.rs
    state.rs
  session/                 # single-operator browser session lifecycle & tab workspace leases
    mod.rs
    state.rs
    workspace.rs
    tests/
      mod.rs
      workspace.rs
```

## Adaptations from the `forge-postgres` Blueprint

- **Hosting responsibilities instead of database layers:** `forge-ide-web-host` is a synchronous loopback web-host, not a database adapter. Rather than forcing `dao/`, `manager/`, or `util/` directories, top-level modules reflect its hosting responsibilities: `boot/` (composition root), `http/` (HTTP/1.1 ingress), `service/` (host runtime, bridge dispatch, inspection ports, report projection, managed writes), `relays/` (upstream loopback service relays), `session/` (browser session & workspace leases), and `assets/` (static/cooked/character asset bundles).
- **`boot/` follows the blueprint directly:** `boot/` owns `config.rs`, `error.rs`, `registration.rs`, `memory.rs` (`test-doubles`), `compatibility/` (isolating legacy `register_host` / `register_host_legacy` shims per R9), and `boot/tests/`.
- **`design/` preserved as build-time generator:** `src/design/` is compiled exclusively by `build.rs` via `#[path = "src/design/mod.rs"]` and is intentionally not declared in `src/lib.rs`. Its `mod.rs` was split (`dom.rs`, `page.rs`) so it conforms to R1 (reference-only).
- **Uniform `tests/mod.rs` wiring:** Every unit-test directory (`assets/tests/`, `boot/tests/`, `http/tests/`, `relays/tests/`, `session/tests/`) uses the `#[cfg(test)] mod tests;` + `tests/mod.rs` pattern consistently (avoiding blueprint deviation D7). Integration and BDD suites remain at crate-root `tests/`.
- **Binary-local CLI helper retained in `src/bin/`:** `publish_pairing` and its Unix permission tests remain in `src/bin/forge-ide-web-host.rs` rather than expanding the library's public API for a CLI-only flag.

## Verification Checklist

- **Reference-only roots (R1):** All 14 `lib.rs` and `mod.rs` files audited — zero `fn`, `struct`, `enum`, `trait`, `impl`, `const`, `static`, `type`, or `macro_rules!` definitions.
- **Public surface stability:** Every public path exported on `origin/main` from `forge_ide_web_host` (`boot`, `HostConfig`, `HostError`, `HostLimits`, `NodeConfig`, `SessionAuth`, `load_config`, `register_host`, `ServeOutcome`, `project_report`, `ChatConfig`, `McpPresenceConfig`, `StudioConfig`, `UsageConfig`, `WorkConfig`, `WorkMode`, `Host`, `HostFactory`, `InspectionPort`) and from `forge_ide_web_host::boot` (including `boot::memory` and `register_host_legacy`) is preserved at its original path.
- **Build/test status:** Not run during this restructuring-only round, per instructions.
