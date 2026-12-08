# Rust sub-compartment status

The single Cargo workspace under `src/rust/` owns **31 packages in ten directories**.
Twelve packages have moved since the PR #113 baseline. The root manifest
and lockfile still govern every shipping package.
The directory index records the ten intended workspace roots. Step 4 of the
migration plan gives each root its own manifest and lockfile.

[Directory index](../../src/rust/workspaces.yaml) · [Migration plan](peer-workspace-migration-plan.md)

[Workspace manifest](../../src/rust/Cargo.toml) · [Master plan](https://docs.google.com/document/d/1zBJfKS6j4k4ojddw8qufLsuYXlNMA5WfQFZ-NM1JV08/edit?usp=drivesdk) · [Target dependency profiles](https://drive.google.com/file/d/1Mf7Mva6Y4tU0HX1AyfpqzyKtHA7OHsIz/view?usp=drivesdk)

## Workspace inventory

| Directory | Shipping packages | Count |
| --- | --- | ---: |
| `kernel/` | `forge-core`, `forge-foundation`, `forge-template`, `forge-macros`, `forge-clients` | 5 |
| `ci/` | `forge-ci-common`, `forge-ci` | 2 |
| `ui/` | `forge-ui`, `forge-ui-web`, `forge-web-host` | 3 |
| `ide/` | `forge-remote`, `forge-ide`, `forge-remote-https` | 3 |
| `runtime/` | `forge-work`, `forge-jobs`, `forge-usage`, `forge-postgres` | 4 |
| `game/` | `forge-game-engine`, `forge-asset-pipeline`, `forge-playtest-web` | 3 |
| `authoring/` | `forge-doc-tools`, `forge-agent`, `forge-scene`, `forge-repo-tools` | 4 |
| `infrastructure/` | `forge-host`, `forge-k8s` | 2 |
| `interfaces/` | `forge-local`, `forge-mcp` | 2 |
| `applications/` | `forge-portal-web`, `forge-studio`, `forge-game-scout` | 3 |

## Package consolidation history

- Wave 0 and 0.1 established manifest-relative dependency checks, recursive boot discovery, separate UI and cooking commands, and protected release capture that requires the cooked manifest and both level files. [Wave 0](../../FORGE_WAVE0_DONE.md) · [Fixed release capture](../../FORGE_WAVE0_1_DONE.md)
- Wave 1A extracted the reusable UI, worker and loopback host crates. Studio gained a server-side relay and declarative page sources. PR #108 connects Studio persistence to its role-specific PostgreSQL session factory. The separate compiled Studio worker remains outstanding. [UI extraction](../../FORGE_WAVE1A_UI_DONE.md) · [PR #106](https://github.com/roachmaster/homelab/pull/106) · [PR #108](https://github.com/roachmaster/homelab/pull/108)
- PRs #109 and #110 completed the seven Wave 2B mergers. PR #111 placed twelve existing packages in their planned compartments. Main at `7840ace7` had 32 packages, four flat members and two placeholder-only game directories. [PR #109](https://github.com/roachmaster/homelab/pull/109) · [PR #110](https://github.com/roachmaster/homelab/pull/110) · [PR #111](https://github.com/roachmaster/homelab/pull/111)

## Game and Portal package split in PR #112

| Retired package | Where its responsibilities go |
| --- | --- |
| `forge-game-runtime` | `game/forge-game-engine` provides dependency-free fixed-step timing, Q16 physics, entities, queries and clip advancement. `applications/forge-game-scout` owns the authored rooms, Scout rules, patrols and animation choices. |
| `forge-asset-cook` | `game/forge-asset-pipeline` accepts a caller-supplied cooking plan. Scout owns its recipe, art and levels, plus the `forge-scout-cook` binary under its `cook` feature. |
| `forge-ide-ui` | The Portal model and protocol move into `applications/forge-portal-web`. Shared framing and Markdown stay in `ui/forge-ui`. |
| `forge-ide-web` | Portal exports the application worker for `/app.wasm`. The generic playtest host, browser emitters and replay machinery live in `game/forge-playtest-web`. Scout binds the exported game ABI behind `playtest-wasm`. |
| `forge-ide-web-host` | `applications/forge-portal-web` owns the native host. The executable retains the name `forge-ide-web-host`. The `playtest-mount` and `studio-mount` features select the production integrations. |

The UI builder packages the two WASM files independently. The playtest mount
checks the Scout file against its digest before serving `/playtest/game.wasm`.
Protected release capture also requires the Scout module, its digest and the
three cooked files. The fixed production role selects the native host and both
mounts. [UI and cook commands](../../src/rust/authoring/forge-repo-tools/src/ui_tools.rs) · [Portal package](../../src/rust/applications/forge-portal-web/README.md) · [Sealing requirements](../../src/rust/ci/forge-ci/src/verifier/artifacts/seal.rs)

| Revision | Workspace packages | Internal normal/build edges | Deepest level, roots at L0 |
| --- | ---: | ---: | ---: |
| Plan baseline | 39 | 110 | L8 |
| Main after #108 | 43 | 126 | L9 |
| Main after #109 | 41 | 123 | L9 |
| Main after #110 and #111 | 32 | 95 | L8 |
| Main after #112 and #113, and the directory-move step | 31 | 93 | L8 |
| Plan estimate | 31 | 99 | L7 |

The inventory counts each declared local normal/build package pair once,
including optional and target-specific edges. Grouping those pairs by the ten
current directories yields 20 production edges across directories, of which 15
are required and five are exclusively optional. Both graphs are acyclic.
The two directions of Forge Scene's direct
dev dependencies are disjoint. The plan's package count is reached. The
measured edge count and depth differ from its estimates.

## Wave 2B mergers

| Order | Surviving package | Source and caller changes | First included |
| --- | --- | --- | --- |
| 1 | [`runtime/forge-work`](../../src/rust/runtime/forge-work/Cargo.toml) | Admission remains at the crate root. `forge_work::worker` owns execution and its four binaries. `forge_work::publication` owns publishing. Cargo enables those components with `worker` and `publication`. | Main, [#110](https://github.com/roachmaster/homelab/pull/110) |
| 2 | [`ci/forge-ci`](../../src/rust/ci/forge-ci/Cargo.toml) | `service` and `verifier` share one package. The service, native verifier, verifier CLI and build-child keep their binary names. Two CI BDD targets live with CI so Forge Scene can remain a dev dependency in one direction. | Main, [#110](https://github.com/roachmaster/homelab/pull/110) |
| 3 | [`interfaces/forge-local`](../../src/rust/interfaces/forge-local/Cargo.toml) | The library, terminal parser and `forge` CLI share one package. The library Jenkins API, terminal Jenkins HTTP support and durable jobs retain separate feature selections. | Main, [#110](https://github.com/roachmaster/homelab/pull/110) |
| 4 | [`interfaces/forge-mcp`](../../src/rust/interfaces/forge-mcp/Cargo.toml) | The default library exposes the portable contract. `db` adds the database gateway, token and OAuth binaries. `host` adds the stdio/HTTP server. Protected capture selects package `forge-mcp`, binary `forge-mcp-db`, feature `db`. | Main, [#110](https://github.com/roachmaster/homelab/pull/110) |
| 5 | [`infrastructure/forge-host`](../../src/rust/infrastructure/forge-host/Cargo.toml) | Host processes, the portal release actor, service management and the hello service share one package. Four features preserve focused builds. The package retains ten binaries and sixteen integration targets. | Main, [#110](https://github.com/roachmaster/homelab/pull/110) |
| 6 | [`authoring/forge-doc-tools`](../../src/rust/authoring/forge-doc-tools/Cargo.toml) | `forge_doc_tools::design_forge` hosts Design Forge. Both CLI names remain, with `forge-design-forge` gated by `http`. | Main, [#109](https://github.com/roachmaster/homelab/pull/109) |
| 7 | [`authoring/forge-agent`](../../src/rust/authoring/forge-agent/Cargo.toml) | The source agent remains the default binary. Feature `driver` exposes `forge_agent::driver` and the Unix benchmark CLI. | Main, [#109](https://github.com/roachmaster/homelab/pull/109) |

The verified release descriptor binds the protected paths, role definitions
and phase recipes. The source now names the consolidated packages for CI and
MCP, covers the moved Work, verifier and release-actor sources, and identifies
the Local and terminal verification scopes. The changed descriptor has a new
digest. Historical receipts belong to the verifier, actor and policy version
that produced them. Matching trusted installations and an N-to-N+1 archive
receipt remain operator work.
[Protected paths and variants](../../src/rust/ci/forge-ci-common/resources/native_policy.yaml)
· [Release roles](../../src/resources/deploy/k8s/charts/forge-jetstream/files/release-roles.json)
· [Capture arguments](../../src/rust/ci/forge-ci-common/src/release_inputs.rs)
· [Policy descriptor](../../src/rust/ci/forge-ci-common/src/native_policy.rs)
· [Installed pin checks](../../src/rust/ci/forge-ci/src/verifier/host/lifecycle.rs)

## Verification recorded for PR #112

- Locked, offline Cargo metadata resolves all 31 members. Native all-feature, all-target type checks passed for the four game packages and `forge-portal-web`, including their test and example targets. The default Portal and host-only configurations also passed.
- The Portal and Scout libraries both type-check for `wasm32-unknown-unknown` with Scout's `playtest-wasm` feature. The portable Portal normal-dependency graph contains neither a game crate nor `sha2`. All 52 legacy `forge_playtest_*` export declarations retain their names, arguments and return types.
- The repository tools, CI common, verifier and portal release actor test targets passed offline type checking. Eighteen changed JavaScript modules passed syntax checks. Every changed Rust file is within the 999-line limit. The repository still contains five pre-existing oversized Rust files outside the changed set.
- These checks executed no test bodies, emitted no release WASM bundle and produced no production receipt. The behavioral and release evidence still needed is listed below.

## Dependency policy and remaining acceptance work

1. **Reconcile Wave 2C against the actual graph.** The master plan says 28 consumer profiles. Its companion YAML defines 29 distinct configurations. All 29 now resolve in locked, offline Cargo trees. Twenty-five satisfy their target assertions. In `forge-web-host`, the target expects `forge-ui`, `forge-ui-web`, Hyper and Tokio. In `forge-studio/server`, it expects `forge-web-host`. In both Portal native configurations (`host` and `host,playtest-mount`), it expects `forge-template` as a normal dependency. Those dependencies are absent in the measured profiles. Decide whether each belongs in its consumer, then update membership, edges, consumer checks and the playtest WASM delta in the separately maintained live policy. Its old membership currently prevents the repository dependency gate from passing. Re-run the negative fixtures and record the resulting graph. [Live dependency policy](../../src/rust/authoring/forge-repo-tools/resources/dep_policy.yaml)
2. **Prove game and browser compatibility.** Run both independent WASM harnesses and the browser journey, compare FGS1, FGT1, FGP1, FGC1 and FGR1 output and replay behavior with the pre-split implementation, and exercise the independent title through cooking and replay. The eight relocated Scout art and level inputs have identical Git blob contents to main. Static type checks and identical inputs do not establish replay parity. [Scout wire harness](../../src/rust/applications/forge-game-scout/tests/playtest-wire.mjs) · [Portal worker harness](../../src/rust/applications/forge-portal-web/tests/wasm_abi.mjs)
3. **Complete the Studio worker and bind the three sagas.** Package and serve the compiled Studio WASM alongside its generated page, then exercise its browser flows. Record the standalone web dispatch, second-game replay and signed Studio preview scenarios against the same revision, with their observed assertions. [Studio bundle](../../src/rust/applications/forge-studio/src/ui/page.rs) · [FORGE_BDD receipt criteria](forge-bdd-saga-receipts.md)
4. **Collect integrated Wave 3 evidence.** Run the offline Linux and macOS gates, locked workspace tests, dependency and boot checks, UI QA and branch backend suites. Record the source revision, flags, platform, failures or skips and artifacts for each run. PR #112 recorded type checks for selected targets.
5. **Qualify the protected transition.** Retain the previous verifier, actor and descriptor for historical receipts. Install the matching verifier and actor through the protected release process, compare their rebuilt binaries and packet inventories with protected main, then exercise an N-to-N+1 promotion that can still read the prior cooked levels. Capture the sealed release and archive receipts before recording production acceptance. [Release procedure](release-procedure.md)
