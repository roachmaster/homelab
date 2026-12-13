# Historical CI receipt parity forensics

The original receipt contracts used `deploy/mission-control/backend-suites.py` for v2 and v3 and `PACKAGE=forge-system` for v3 system-node. The repair restores five argv literals in `legacy_ci_policy.txt`. Its protected-path list continues to use repository-relative paths from the relocated tree.

| Disputed value | Original producer and validator | Later rewrites |
| --- | --- | --- |
| v2 backend path | `65c1111b7` (Nov 23) introduced the v2 Jenkins scope contract. `deploy/mission-control/agent-runner/work_ci_contract.py` used the unprefixed path for branch and main. `7c806bb87` used that path in M0029's main receipt checks. | `7ee0221f5` captured the original argv in the fixture. `abf584438` (Dec 6) added `src/resources/` in the fixture, Rust `ci_contract.rs`, and M0029. |
| v3 backend path | `c987aec98` (Nov 23) defined the event phase plan in `work_ci_phases.py` with the unprefixed path for branch and main. `8fe54ee41` provisioned the explicit v3 Jenkins verifier. `4015d875c` used the unprefixed path in M0031's v3 checks and phase results, retained in M0056 by `c2d92f0ca`. | `7ee0221f5` captured the original argv. `abf584438` added the prefix to both fixture phases, Rust `ci_phases.rs`, M0031, and the v3 clauses in M0056. |
| v3 system-node package | `c987aec98` defined the system-node tuple with `forge-system`. The explicit v3 producer at `8fe54ee41` carried the same tuple. M0031 at `4015d875c` recorded `PACKAGE=forge-system` in the check and phase-result commands, and M0056 at `c2d92f0ca` preserved it. | The parent of `b2fa6847a` still had the `forge-system` crate and original historical literals. `b2fa6847a` (Dec 7) deleted the facade, retargeted active v4 to `forge-clients`, and propagated the substitution into the v3 fixture, Rust phase table, and M0031/M0056 clauses. |

The Python backend script and verifier sources had already been deleted by the time of the relocation (`bedc2bfd9`, with the Rust backend cutover at `b3ab834da`). The move rewrote historical references. The v4 Rust transition `bb9cda96f` preserved the original historical receipt argv. Git log and blame attribute the base fixture's argv rewrites to `abf584438` and `b2fa6847a`, the current SQL clauses to the predecessor restoration `2a633f93f` (Dec 10), and the current Rust historical argv to `f2df80fba` (Dec 13). The latter introduced the additive M0093 change for active v4 SQL. The original producers and validators corroborate the restored literals. Git establishes what the source emitted and admitted during the respective generations. This review did not query a live historical receipt store.

## Final verification

Base `a312a740b6f6c265472d4e9a85b83de3de353ee0`. Verified source tree before adding this report `bfde1708c7972f7b0376d96386d828bc1743cf08`.

Built both binaries with Rust 1.97.1, a clean external target, and one feature-unified Cargo invocation.

```sh
cargo test --offline --locked --manifest-path src/rust/runtime/Cargo.toml \
  -p forge-work -p forge-postgres --features forge-postgres/test-support \
  --lib --test native_ci_v4 --no-run --message-format=json
```

- The unified build exited 0. The initial standalone `forge-work` build failed on UUID serde traits. The final build used the previous slice's unified feature selection.
- Ran the resulting `forge_work` executable with `publication::`. Exit 101, 216 passed, 1 failed, 0 ignored, and 492 filtered out. Both historical fixture parity tests that failed at baseline passed.
- Ran the resulting `native_ci_v4` executable with `--nocapture --test-threads=1` under the provisioned PG16 wrapper. It set `FORGE_REQUIRE_DISPOSABLE_POSTGRES=1` and used the socket-only disposable PostgreSQL 16.14 fixture. Exit 0, 2 passed and 0 skipped.
- `git diff --cached --check` passed. The source diff contains only the five historical fixture changes. Full workspace and release checks were outside this run. The job target was deleted and the isolated checkout's root `target/` was absent before this verdict.

The remaining failure is `native_v4_plan_preserves_old_graphs_and_protects_rust_authority`. Its assertion from `59564bda5` compares the entire `checks[2..45]` range between v3 and v4. The differing slots are index 17 (`test-compile`) and index 39 (`test`). Both correctly use `forge-system` in v3 and `forge-clients` in v4. Passing all 217 tests requires authorization to update the cross-profile assertion to verify both profile-specific commands explicitly.

**Verdict** — Historical fixture parity restored. PostgreSQL passed 2/2 and publication passed 216/217. The cross-profile equality assertion blocks the both-green criterion within this slice's scope.
