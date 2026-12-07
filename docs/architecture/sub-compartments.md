# Rust sub-compartment status

PR #108 merged into `main` on 7 December 2026 at `1e37983e`. That revision has
43 workspace packages. This Wave 2B change consolidates two pairs under
`authoring/`, bringing the proposed workspace to 41. Five mergers require a
verification or release-policy transition. The master plan's 31-package target
also depends on the game extraction and retirement of compatibility packages.
[Reviewed main tree](https://github.com/roachmaster/homelab/tree/1e37983ee54ad0616e15476de0956ac3fbb14f8a/src/rust)
· [Master plan](https://docs.google.com/document/d/1zBJfKS6j4k4ojddw8qufLsuYXlNMA5WfQFZ-NM1JV08/edit?usp=drivesdk)
· [Target dependency policy](https://drive.google.com/file/d/1Mf7Mva6Y4tU0HX1AyfpqzyKtHA7OHsIz/view?usp=drivesdk)

## Workspace inventory

All directories below are relative to `src/rust/`. A dash means the directory
contains only a placeholder on the reviewed main revision. The last column
lists the packages the plan assigns to each directory.

| Directory | On main after #108 | This Wave 2B branch | Target membership |
| --- | --- | --- | --- |
| `kernel/` | — | Pending | `forge-core`, `forge-foundation`, `forge-template`, `forge-macros`, `forge-clients` |
| `runtime/` | — | Work merger deferred | `forge-jobs`, `forge-usage`, `forge-ci-common`, `forge-work`, `forge-postgres` |
| `ui/` | `forge-ui`, `forge-ui-web`, `forge-web-host` | Same three members | All three current members |
| `game/` | — | Pending | `forge-game-engine`, `forge-asset-pipeline`, `forge-playtest-web` |
| `games/` | — | Pending | `forge-game-scout` |
| `studio/` | `forge-studio` | Same member | `forge-studio` |
| `portal/` | `forge-remote`, `forge-remote-https`, `forge-ide`, `forge-portal-web`, `forge-ide-web-host` | Same five members | The first four packages. Portal hosting moves behind the proposed `forge-portal-web/host` feature. |
| `control-plane/` | — | Four mergers deferred | `forge-ci`, `forge-k8s`, `forge-local`, `forge-mcp`, `forge-host` |
| `authoring/` | — | `forge-doc-tools` and `forge-agent` | These two packages plus `forge-scene` and `forge-repo-tools` |

| Source graph | Workspace packages | Distinct internal normal/build edges | Deepest level, roots at L0 |
| --- | ---: | ---: | ---: |
| Plan baseline `293f0178` (plan figures) | 39 | 110 | L8 |
| Main after #108 | 43 | 126 | L9 |
| With the two authoring mergers | 41 | 123 | L9 |
| Plan target | 31 | 99 | L7 |

The two measured rows include optional and target-specific manifest edges,
count each ordered package pair once and exclude dev dependencies. Both package
graphs are acyclic. A separate direct dev-dependency check finds no overlap
between the packages Forge Scene uses in its tests and those that use Forge
Scene in theirs. [Workspace manifest](../../src/rust/Cargo.toml)

## What has landed on main

- **Wave 0 and 0.1.** The dependency guard resolves local paths from Cargo
  metadata, the boot inventory discovers crates one compartment deep, and
  cooking has its own command. Protected capture records the fixed
  `/usr/bin/make release-assets`, combining UI verification with cooking.
  Sealing requires the cooked manifest and both level files and fails with
  `artifact_assets_incomplete` if any are missing. The Wave 0.1 record
  describes source changes and defers execution. The installed verifier/actor
  pair and an N-to-N+1 archive handoff still need release evidence.
  [Guard changes](../../FORGE_WAVE0_DONE.md) · [Release capture](../../FORGE_WAVE0_1_DONE.md)
- **Wave 1A, reusable UI and portal.** `forge-ui` owns the generic `ViewModel`,
  `WasmModel` framing and sanitized Markdown. `forge-ui-web` owns declarative
  emitters and `SiteRoute`, and `forge-web-host` owns loopback HTTP, sessions
  and the dispatch bridge. The portal crate's default WASM dependency tree
  excludes `forge-game-runtime` and `sha2`. The UI build still selects
  `forge_ide_web.wasm` from the flat compatibility crate, which carries both
  dependencies for playtest. The released application needs its own artifact
  and dependency receipt. [UI extraction](../../FORGE_WAVE1A_UI_DONE.md)
  · [Host extraction](../../FORGE_WAVE1A_WEBHOST_DONE.md)
  · [Portal moves](../../FORGE_WAVE1A_PORTAL_DONE.md)
  · [Asset build selection](../../src/rust/forge-repo-tools/src/ui_tools.rs)
- **Wave 1A, Studio.** PR #106 moved `forge-studio`, put the relay behind
  `server`, and replaced the handwritten `design/studio.rs` with declarative
  UI source. PR #108 routed persistence through the role-specific
  `forge-postgres` session factory. The portal host embeds the generated HTML,
  CSS and JavaScript from a bundle constructed with a minimal WASM header.
  A compiled, served Studio worker and browser acceptance remain open.
  [PR #106](https://github.com/roachmaster/homelab/pull/106)
  · [PR #108](https://github.com/roachmaster/homelab/pull/108)
  · [Studio asset construction](../../src/rust/studio/forge-studio/src/ui/page.rs)
  · [Host embedding](../../src/rust/portal/forge-ide-web-host/build.rs)
- **Wave 1B and 1C.** The game runtime and asset cooker are still flat, and
  playtest remains in `forge-ide-web`. At this review, the published `feature/grok` branch had
  no commits ahead of main and no Wave 1B PR was open. The negative dependency
  fixtures and all three saga specifications are on main. Each saga defines four scenarios
  awaiting bindings and execution receipts. [Wave 1C record](../../FORGE_WAVE1C_DONE.md)
  · [Twelve scenario receipt criteria](forge-bdd-saga-receipts.md)

## Wave 2B merger decisions

| Order and destination | Disposition | Evidence or prerequisite |
| --- | --- | --- |
| 1. `runtime/forge-work` | Deferred | `forge-work`, `forge-work-worker` and `forge-work-publication` are three literal protected source prefixes. The installed verifier hashes those prefixes into its policy. A move alone would leave the new files outside those path checks. |
| 2. `control-plane/forge-ci` | Deferred | Protected capture invokes Cargo directly with `-p forge-ci-service --bin forge-ci-service`. The installed verifier also protects the old `forge-ci-verifier/` path. Both the trusted builder and the path policy need a transition. |
| 3. `control-plane/forge-local` | Deferred | The protected terminal and local recipes select separate packages. Terminal-only Clippy currently treats the local library as a dependency. The same package-scoped `cargo clippy --all-targets -- -D warnings` invocation would lint the local library as a primary target after the merge, changing what the receipt proves. The operator CLI's Jenkins HTTP feature also has a wider dependency set than the local Jenkins contract. |
| 4. `control-plane/forge-mcp` | Deferred | The installed capture and independent rebuild select `-p forge-mcp-db --bin forge-mcp-db`. Keeping the executable name alone cannot satisfy that package selector. The hosted, database and portable consumers also need distinct feature profiles. |
| 5. `control-plane/forge-host` | Deferred | The release actor has its own digest-bound protected prefix. Its new module needs equivalent protection while older verifier and actor policy generations can still validate existing receipts. This affects the proposed four-way merger with `forge-services` and `forge-hello-service`. |
| 6. `authoring/forge-doc-tools` | Implemented on this branch | Design Forge is available as `forge_doc_tools::design_forge`. Both CLI names remain, with `forge-design-forge` gated by `http`. The ten integration-test targets are retained. |
| 7. `authoring/forge-agent` | Implemented on this branch | The source agent remains the default executable. The Unix benchmark is available as `forge_agent::driver` and the `forge-agent-driver` binary behind `driver`. The protected source-agent role keeps its package and binary names. |

The role list feeds both Cargo build arguments and the native policy digest.
The verifier checks its installed descriptor against its configured and
compiled digests. Changes to paths, role selectors or the meaning of a
verification phase therefore need an explicit compatibility and rollout plan.
[Protected paths and terminal variants](../../src/rust/forge-ci-common/resources/native_policy.yaml)
· [Release roles](../../src/resources/deploy/k8s/charts/forge-jetstream/files/release-roles.json)
· [Build selectors](../../src/rust/forge-ci-common/src/release_inputs.rs)
· [Policy descriptor](../../src/rust/forge-ci-common/src/native_policy.rs)
· [Installed pin checks](../../src/rust/forge-ci-verifier/src/host/lifecycle.rs)

## Dependency policy reconciliation

The master document calls for **28** consumer profiles. Its companion YAML
contains **29 distinct** `(package, extra_args)` entries. Main has **18**
active entries. Ten identities occur in both files, of which four have the
same check kinds and crate sets. Nineteen target identities are absent from
the active list and eight active identities are outside the target list.
A separate metadata comparison on the reviewed main revision resolved 13
target profiles with the requested crate sets. Five differed across the reusable host, Studio server, and
the default, WASM and asset-builder portal profiles. Two portal profiles request missing host features, and nine
target profiles require the four future game packages. This comparison used
Cargo's normal edges with proc macros excluded and did not execute the guard.
For example, the live portal profiles include the flat `forge-ide-ui` facade,
and the Studio server still pulls the separate Work worker and publication
crates. The web-host target also requires `hyper` and `tokio`, which are
absent from the current reusable host's normal tree.

The master plan places the asset pipeline in `game/`.
The live policy's staged comments still refer to an authoring cooker, place
the reusable web host under `runtime/`, and describe both that host and
`forge-portal-web` as absent. The actual crates live in `ui/` and `portal/`. The policy membership list
has 41 entries and omits both from the 43-package main workspace.
The separate WASM expansion rule already names the portal web package.
[Live policy](../../src/rust/forge-repo-tools/resources/dep_policy.yaml)
· [WASM rules](../../src/rust/forge-repo-tools/src/check_dependencies/check.rs)

## Remaining work in dependency order

1. **Qualify the existing release boundary.** Record the protected verifier
   and release actor versions, confirm the exact `release-assets` command in
   both, and capture a sealed release followed by a successful N-to-N+1
   archive. Review the two authoring mergers and their package, binary,
   feature, boot and component-coverage selections before merging this PR.
2. **Prepare the protected-policy transition.** Specify the old and new
   protected Work, verifier and release-actor paths, the old/new CI and MCP
   package selectors, and the replacement terminal/local evidence scopes.
   Version the descriptor and role recipes, retain validation of historical
   receipts under their original identity, and exercise the current and next
   candidate with the matching verifier, actor and independent rebuild. Roll
   out compatible protected tooling before removing the old selectors.
3. **Complete Wave 1B in order.** Extract a native/WASM dependency-free
   `forge-game-engine` with deterministic 60 Hz Q16 stepping, configurable
   motion, entities and clips. Extract the string-ID manifest cooker into
   `game/forge-asset-pipeline`, then the playtest loader, debugger and replay
   ABI into `game/forge-playtest-web`. Move Room One, Traversal Yard, Scout's
   motion table and atlas into `games/forge-game-scout`. Check the default,
   `playtest-wasm` and `cook` profiles and compare FGS1, FGT1, FGP1, FGC1 and
   FGR1 bytes and archived replays against the originals.
4. **Finish portal and Studio artifact wiring.** Select the dedicated portal
   worker in the UI/release builder. Gate the native host and optional
   `playtest-mount` so the portable portal payload stays game- and
   digest-library-free. Wire the real Studio worker ABI, package its WASM,
   serve it, and run the standalone and browser journeys. Retire the flat
   `forge-ide-ui` and `forge-ide-web` shims and the separate portal host
   package only after their callers, release role and artifacts have moved.
5. **Resume the five deferred mergers in assignment order.** Move Work, CI,
   Local, MCP and Host after step 2. Preserve operator commands, boot
   registrars, per-role features, narrowly writable agent assignments and
   independently measured scopes. For Local, retain the lean Jenkins contract
   and the opt-in terminal HTTP and durable-jobs profiles. Move the remaining flat members to the
   target directories in the inventory table, including `forge-k8s`, the
   five kernel crates and the remaining runtime and authoring tools.
   Reconcile thin binary entry points with the plan's 5–15 line convention
   by delegating through injected `IoClient` entry points.
6. **Apply Wave 2C as a separate policy change.** Reconcile the 28/29
   discrepancy against the companion YAML, including all five portal
   configurations. Decide which legacy profiles must continue protecting
   existing consumers. Sync package membership, local and external edges,
   and explicit feature checks. Switch the WASM delta from the
   `forge-ide-web` fallback to `forge-playtest-web` and from
   `forge-game-runtime` to `forge-game-engine`. Check actual web-host and
   Studio-server dependency sets against their target rows. Require each
   negative fixture to fail for its intended edge or cycle. Recount the
   package DAG, check all nine compartment boundaries and recheck Forge
   Scene dev-dependency disjointness.
7. **Bind and record the three sagas.** Execute the non-IDE dispatch round
   trip, the independent second game's cook/replay, and the signed Studio
   preview over boot memory doubles. Retain one `FORGE_BDD` record per
   scenario, with the source revision and the observed assertions. After
   Studio browser QA passes, update `GEMINI.md`'s retirement note and this
   inventory. [Scenario-by-scenario closure](forge-bdd-saga-receipts.md)
8. **Close Wave 3 on the integrated revision.** On Linux and macOS collect
   offline formatting, import, dependency, process-exec, 999-line and boot
   checks, UI compile/check and browser QA, branch backend suites, and locked
   workspace tests with `FORGE_DISABLE_DISPOSABLE_POSTGRES=1`. Exercise unit
   contracts, then components with boot doubles, then BDD. Preserve the
   workspace unsafe-code ban and the documented WASM export boundary. Eleven existing
   Rust files under `src/rust/` on the base exceed 999 physical lines.
   Record the AST line guard result and investigate unexpected skips. Retain the exact commit, profile outputs, BDD receipts,
   replay comparisons and graph counts for independent review. Deployment
   and protected release receipts are separate from those branch results.
