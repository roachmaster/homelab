# forge-ci-verifier reorganization — completion record

Pure reorganization, no behavior changes. No cargo build/test was run (restructure-only round, per task rules). `unsafe_code = "forbid"` (workspace lints in `src/rust/Cargo.toml`) untouched. All edited files remain well under the 999-line limit. `AGENT_WORK.md` untouched.

## Conversion 1 — coverage inputs (Step 1)

- `src/rust/forge-ci-verifier/src/host/workspace_measurement.rs`: removed `#[path = "coverage_inputs.rs"] pub(super) mod inputs;`, replaced with the re-export `pub(super) use super::coverage_inputs as inputs;`.
- `src/rust/forge-ci-verifier/src/host/mod.rs`: added `mod coverage_inputs;` alongside the other `host/` declarations (`lifecycle`, `execution`, `phases`, `workspace_measurement`), following the crate's established flat-module pattern. The file `src/rust/forge-ci-verifier/src/host/coverage_inputs.rs` already lived directly under `host/`, so no file move was needed.
- `src/rust/forge-ci-verifier/src/host/coverage_inputs.rs`: visibility `pub(in super::super)` → `pub(super)` on `ObjectInventory`, `ObjectInventory::capture`, `profiles`, and `retire`. From the new `host::coverage_inputs` location, `pub(super)` denotes exactly the old host scope, so visibility semantics are preserved.
- Path stability: existing callers keep working unchanged — `inputs::retire` / `inputs::profiles` / `inputs::ObjectInventory::capture` inside `workspace_measurement.rs`, and `super::super::workspace_measurement::inputs::{profiles, ObjectInventory}` in `src/rust/forge-ci-verifier/src/host/tests/coverage.rs` (via the re-export).

## Conversion 2 — test evidence (Step 2)

- `src/rust/forge-ci-verifier/src/host/phases.rs`: removed `#[path = "test_evidence.rs"] pub(super) mod test_evidence;`, replaced with the re-export `pub(super) use super::test_evidence;`.
- `src/rust/forge-ci-verifier/src/host/mod.rs`: added `mod test_evidence;` with the other `host/` declarations. The file `src/rust/forge-ci-verifier/src/host/test_evidence.rs` already lived directly under `host/`, so no file move was needed.
- `src/rust/forge-ci-verifier/src/host/test_evidence.rs`: visibility `pub(in super::super)` → `pub(super)` on `failed_cases`, preserving the old host scope from the new `host::test_evidence` location.
- Path stability: existing callers keep working unchanged — `test_evidence::failed_cases` inside `phases.rs`, and `super::super::phases::test_evidence::failed_cases` in `src/rust/forge-ci-verifier/src/host/tests/test_evidence.rs` (via the re-export).

## Final verification (Step 3)

- `#[path]` attributes: search for `#[path` over `src/rust/forge-ci-verifier/src/` returns zero matches. Both former includes are now normally declared modules.
- `pub(in …)` specifiers: search over the crate returns zero matches; the only five occurrences were in the two converted files and are now `pub(super)`.
- `src/lib.rs` and every `mod.rs` (21 files: crate root `lib.rs` plus `mod.rs` under `admission`, `artifacts`, `boot`, `cargo`, `filesystem`, `host`, `host_env`, `process`, `release_inputs`, `source`, `stage`, `supervision` and their `tests/` submodules): each contains only module declarations, re-exports, and doc comments. Verified by reading every file and by searching all `mod.rs` files for `struct`/`fn`/`impl`/`const`/`static` — zero matches. No violations found, so no fixes beyond the two conversions were needed.
- Caller paths: `workspace_measurement::inputs` and `phases::test_evidence` references in production and test code are unchanged and resolve through the new re-exports.

## Left unfixed

Nothing. No `#[path]` attributes remain, no `mod.rs`/`lib.rs` purity violations were found, and no behavior was altered. Compilation was intentionally not run this round (restructure-only); the wrapper's normal build/test gate remains the compile check.
