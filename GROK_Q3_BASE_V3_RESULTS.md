# Q3 — forge-base v3 recipe, runner release credentials, Codex companion

- **Branch:** `feature/grok` (rebased onto `origin/main` @ `0806a4b93`)
- **Lane:** Wave 1, Lane C. No shipped SQL migrations and no `AGENT_WORK.md` edits.

## What landed

1. **forge-base v3 recipe.** `containerfile()` installs `binutils`, `bubblewrap`, and `nats-server` with the existing apt packages, then adds the `wasm32-unknown-unknown` target and the `rustfmt` component on the image's pinned toolchain. The image name stays `localhost/forge-base:latest`. Smoke checks in `forge-base.yaml` probe wasm32 (`rustc --print cfg --target wasm32-unknown-unknown`), `rustfmt --version`, `readelf --version`, `nm --version`, `bwrap --version`, and `nats-server --version`, and still probe node, helm, and nft.
2. **Runner release credentials.** `setup-runner.sh` mints `release-publish.token`, `service-stager.token`, and `mac-node-artifact-fetch.token` through `ensure_disjoint_token`, each disjoint from the older credentials and from the other new tokens. Both `forge-agent-runner.service` and `forge-agent-runner-dispatch.service` `LoadCredential` those files and set `Environment=FORGE_RELEASE_GLOBAL_ROOT=/global-release`.
3. **Codex companion.** A Codex distribution manifest must contain `bin/codex` and `bin/codex-code-mode-host` as the 0.175.0 pair (`CODEX_PAIR_VERSION`). Staging refuses a client-only manifest and a tree whose companion file is missing. The proxy bundle fixtures stage both binaries of one version.
4. **Deleted-scope leftover.** `docs/proposals/postgres-queue-split.md` is removed, and `docs/proposals/README.md` no longer catalogs it.

## Verification

Recorded once, after the four substantive commits, on this tree.

| Check | Result |
| --- | --- |
| `cargo test --manifest-path src/rust/infrastructure/Cargo.toml --locked -p forge-k8s base_image` | 8 passed (`7` lib + `cli_plans_the_base_image_without_provisioning`). The rendered Containerfile contains `wasm32-unknown-unknown`, `rustfmt`, `bubblewrap`, `nats-server`, and `binutils`. |
| `no_hardcoded_shas_contract` and `iac_alignment_contract` | Static tests passed. Helm tests (`--ignored`) passed: `helm_renders_tag_only_mission_control_releases_without_hardcoded_shas`, `helm_renders_tag_identified_mission_control_declarations_and_rejects_foreign_latest`. |
| `bash -n src/resources/deploy/mission-control/agent-runner/setup-runner.sh` | Passed. |
| `runner_release_credentials_contract` | Passed. The disjoint helper mints all three tokens; both units load them and set `FORGE_RELEASE_GLOBAL_ROOT`. |
| `codex_staging_rejects_a_client_without_the_matched_companion` | Passed. Pair version locked at `0.175.0`. |
| Proposal file and catalog line | File absent. `docs/proposals/README.md` has no `postgres-queue-split` reference. |

Touched files stay under 999 lines. `rustfmt` was applied only to files this lane edited.

`forge-scene` proxy staging (`proxy_starts_from_local_bundle_and_shared_files_refuse_writes`, `production_init_selects_one_version_and_executes_the_local_copy`) passed with the companion in the bundle. `static_assignment_contains_only_identity_and_branch` still fails because `forge-muse-proxy-smoke.yaml` already has a third key (`proxyInfrastructure`); that overlay was not part of this lane.

Verdict: PASS
