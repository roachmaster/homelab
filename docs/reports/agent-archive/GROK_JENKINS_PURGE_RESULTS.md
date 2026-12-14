# Grok Jenkins purge + forge-ci migration results

Packet: `homelab-jenkins-purge-and-forge-ci-on-5f86543c`
Packet base: `5f86543c95b9a75ffb44bdc65150a9a81af77cb0`
Applied on current main: `37b8845e53a517437eab7062e4a9be16a8d2134d`
Branch: `feature/grok` (not pushed; Muse harvests by bundle)

## Digest verification

| File | SHA-256 | Result |
| --- | --- | --- |
| `forge-jenkins-purge-and-forge-ci-on-5f86543c.patch` (688887 bytes) | `5f5ab2d00e48f17fd89b49400ab5e74af189562aade41edbbd2bb22472245c36` | match |
| `MUSE_CODE_NOTES.md` | `50cfc61609abe933db452b30b97220d4a7f359e1fa06ba0bfdfcb5b6f0bc26dc` | match |
| `drive-packet-notify.json` | `f3e6dece3d722fc01fb81033eebc86e0b123d579186484d40c008891c2b69b47` | match |

## Adjustments for 5f86543c → 37b8845e (newer main wins)

1. **Dependency-policy module path.** The packet headers name `src/rust/authoring/forge-repo-tools/src/dep_policy/{fixtures.rs,tests/offline.rs,validate.rs}`. That directory is absent on `5f86543c` and on current main; the module has been `check_dependencies` since before the packet base. Preimage blobs match (`6c9f720`, `4c0c8de`, `6ddb929`). Verbatim `git apply --whitespace=error --check` fails on those three paths only. The hunks were retargeted onto `check_dependencies/` and applied with `--whitespace=error`. Policy text was not rewritten.
2. **`forge-host` Cargo.toml.** Current main adds the Slice 3 `forge-github-observer` bin. The packet only removes `forge-ci-common?/test-doubles` from the `test-doubles` feature. Both changes are present; the observer bin was kept.
3. **`offline_host_workspace_and_http.rs`.** Current main adds `github_observer: None` on the runner HTTP fixture (Slice 3). The packet removes the Jenkins boot config from `Config`. Both changes are present.
4. **Dead `format_iso_epoch` re-export.** Deleting `forge-ci-common/src/codec.rs` left `pub(crate) use validate::format_iso_epoch` unused (`codec.rs` was its only caller). Removed in `30763908c` and rustfmt'd in `48fafc053`. `format_iso_epoch` itself stays in `events/validate.rs`.
5. **No lockfile regeneration.** Every `--locked` gate resolved. `cargo update --workspace --offline` was not required.

Left untouched, on purpose: `forge-work::publication` observer modules (`jenkins_observer.rs`, `jenkins_lifecycle/`, `ForgeJenkinsPort`); Slice 3 ingress, admission, and self-push; shipped SQL `0001..0087`; `NATIVE_PROFILE` (`forge-sdlc-jenkins-v4`, `native_policy.rs` has an empty diff); `peer-policy.sha256`; `AGENT_WORK.md`. No `@sha256:` pins were introduced.

The previous local `feature/grok` tip `c02f8ef0e` (host-firewall slice, not on this main) is preserved at `feature/grok-host-firewall`. This branch was reset to current main before the purge commits.

## Apply shape

Retargeted apply, `git diff --cached --name-status --no-renames`: **128 paths, 9 added, 75 modified, 44 deleted**.

Final `git diff --shortstat --no-renames 37b8845e...HEAD` (includes the one-line re-export cleanup):

```
129 files changed, 1837 insertions(+), 13751 deletions(-)
```

9 added, 76 modified, 44 deleted. The extra modified path is `src/rust/ci/forge-ci-common/src/events/mod.rs`.

## Commits

- `18a0ff200` Purge the dead Jenkins surface and fold live CI into forge-ci.
- `30763908c` Drop the unused format_iso_epoch re-export after the Jenkins codec deletion.
- `48fafc053` Rustfmt the CI event re-exports after dropping format_iso_epoch.

## Gates

Cargo used `CARGO_HOME=/workspace/coverage/cargo` (populated crate cache) and `--locked`. `--offline` was added so resolution could not drift off the lockfile; every gate below is the packet command plus `--offline`.

- [x] Retargeted `git apply --whitespace=error --check` then `--index` passed with zero errors. Verbatim packet check fails only on the three stale `dep_policy/` paths in adjustment 1.
- [x] `cargo test --manifest-path src/rust/authoring/Cargo.toml --locked -p forge-repo-tools` — 95 lib tests plus integration tests (`cicd_audit`, `cli_offline` consumer profiles and negative fixtures). 1 ignored peer-checkout test.
- [x] `cargo test --manifest-path src/rust/ci/Cargo.toml --locked --workspace --all-targets` — hmac RFC 4231 vectors, `forge-ci-cache-clear`, `verifier::bundle` tests, offline `StageTransport`, forge-ci BDD/E2E. Re-ran `-p forge-ci-common --all-targets` after adjustment 4 (23 tests, warning gone).
- [x] `cargo test --manifest-path src/rust/interfaces/Cargo.toml --locked -p forge-local --all-targets` passed.
- [x] `cargo check --manifest-path src/rust/interfaces/Cargo.toml --locked --workspace --all-targets` passed with zero `unused optional dependency` warnings. Pre-existing unused-import warnings (`NodeCommand` in `forge-local`, already unused at `37b8845e`; `forge-work` git-prepare imports) were not introduced by this packet and were left in place.
- [x] `cargo test --manifest-path src/rust/runtime/Cargo.toml --locked -p forge-work --features publication,test-doubles --lib` — 697 passed.
- [x] `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --locked -p forge-host --all-features --all-targets` passed.
- [x] `cargo test --manifest-path src/rust/authoring/Cargo.toml --locked -p forge-scene --test bdd_saga_happy_path --test bdd_saga_merge_pin_gen2` passed. The first attempt failed in `CodingWorkerFactory::create` with `Unsafe provider state root or ancestor` because this sandbox's `/tmp` is mode `2777` (setgid, not sticky). `TMPDIR=/var/tmp` (`1777`, sticky) satisfies the provider state-root walk. No test code was changed.
- [x] `cargo check --manifest-path src/rust/applications/Cargo.toml --locked --workspace --all-targets` passed.
- [x] Zero shipped SQL migrations modified, zero `@sha256:` pins, `AGENT_WORK.md` untouched. `git diff --name-only 37b8845e...HEAD` matches none of `AGENT_WORK`, `peer-policy`, `*.sql`, or migration paths. `git diff 37b8845e...HEAD` introduces no `@sha256:` lines. Publication observer modules are not in the diff.

Verdict: PASS
