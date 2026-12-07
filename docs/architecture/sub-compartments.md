# Rust sub-compartment status

PR #108 completed the Studio persistence move. PR #109 then merged the two
authoring pairs into `main` at `8fb995df`, leaving 41 workspace packages.
This Wave 2B branch consolidates the remaining five groups into Work, CI,
Local, MCP and Host. Together the seven mergers are present in the proposed
tree, with 32 workspace packages. The game extraction and retirement of the
UI and portal compatibility packages account for the last net reduction
to the plan's target of 31.
[Main after PR #109](https://github.com/roachmaster/homelab/tree/8fb995df78c281830f44ed1dd3a5931d2717f745/src/rust)
· [PR #109](https://github.com/roachmaster/homelab/pull/109)
· [Master plan](https://docs.google.com/document/d/1zBJfKS6j4k4ojddw8qufLsuYXlNMA5WfQFZ-NM1JV08/edit?usp=drivesdk)
· [Target dependency policy](https://drive.google.com/file/d/1Mf7Mva6Y4tU0HX1AyfpqzyKtHA7OHsIz/view?usp=drivesdk)

## Workspace inventory

Paths are relative to `src/rust/`. The main column records PR #109's merge
revision. A dash indicates an empty or placeholder compartment.

| Compartment | Packages on reviewed main | Changes in this PR | Work remaining for the planned layout |
| --- | --- | --- | --- |
| `kernel/` | — | — | Move `forge-core`, `forge-foundation`, `forge-template`, `forge-macros`, `forge-clients` |
| `runtime/` | — | Add consolidated `forge-work` | Move `forge-jobs`, `forge-usage`, `forge-ci-common`, `forge-postgres` |
| `ui/` | `forge-ui`, `forge-ui-web`, `forge-web-host` | — | Directory membership complete |
| `game/` | — | — | Extract `forge-game-engine`, `forge-asset-pipeline`, `forge-playtest-web` |
| `games/` | — | — | Extract `forge-game-scout` |
| `studio/` | `forge-studio` | — | Wire the compiled Studio WASM artifact |
| `portal/` | `forge-remote`, `forge-remote-https`, `forge-ide`, `forge-portal-web`, `forge-ide-web-host` | — | Fold the separate host into `forge-portal-web/host` and switch release consumers |
| `control-plane/` | — | Add consolidated `forge-ci`, `forge-local`, `forge-mcp`, `forge-host` | Move `forge-k8s` |
| `authoring/` | `forge-doc-tools`, `forge-agent` | — | Move `forge-scene`, `forge-repo-tools` |

| Source graph | Workspace packages | Distinct internal normal/build edges | Deepest level, roots at L0 |
| --- | ---: | ---: | ---: |
| Plan baseline `293f0178` (plan figures) | 39 | 110 | L8 |
| Main after #108 | 43 | 126 | L9 |
| Main after #109 (two authoring mergers) | 41 | 123 | L9 |
| This branch (all seven mergers) | 32 | 95 | L8 |
| Plan target | 31 | 99 | L7 |

The measured rows include optional and target-specific manifest edges,
count each ordered package pair once and exclude dev dependencies. The measured package
graphs are acyclic. Cargo metadata lists 47 binary targets with their original
names, 281 integration targets and eight examples on both #109 and this branch.
Four Host test targets gained component prefixes to resolve duplicate names. A separate direct dev-dependency check finds no overlap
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

## Wave 2B mergers

| Order | Surviving package | Source and caller changes | First included |
| --- | --- | --- | --- |
| 1 | [`runtime/forge-work`](../../src/rust/runtime/forge-work/Cargo.toml) | Admission remains at the crate root. `forge_work::worker` owns execution and its four binaries. `forge_work::publication` owns publishing. Cargo enables those components with `worker` and `publication`. | This PR |
| 2 | [`control-plane/forge-ci`](../../src/rust/control-plane/forge-ci/Cargo.toml) | `service` and `verifier` share one package. The service, native verifier, verifier CLI and build-child keep their binary names. Two CI BDD targets live with CI so Forge Scene can remain a dev dependency in one direction. | This PR |
| 3 | [`control-plane/forge-local`](../../src/rust/control-plane/forge-local/Cargo.toml) | The library, terminal parser and `forge` CLI share one package. The library Jenkins API, terminal Jenkins HTTP support and durable jobs retain separate feature selections. | This PR |
| 4 | [`control-plane/forge-mcp`](../../src/rust/control-plane/forge-mcp/Cargo.toml) | The default library exposes the portable contract. `db` adds the database gateway, token and OAuth binaries. `host` adds the stdio/HTTP server. Protected capture selects package `forge-mcp`, binary `forge-mcp-db`, feature `db`. | This PR |
| 5 | [`control-plane/forge-host`](../../src/rust/control-plane/forge-host/Cargo.toml) | Host processes, the portal release actor, service management and the hello service share one package. Four features preserve focused builds. The package retains ten binaries and sixteen integration targets. | This PR |
| 6 | [`authoring/forge-doc-tools`](../../src/rust/authoring/forge-doc-tools/Cargo.toml) | `forge_doc_tools::design_forge` hosts Design Forge. Both CLI names remain, with `forge-design-forge` gated by `http`. | Main, #109 |
| 7 | [`authoring/forge-agent`](../../src/rust/authoring/forge-agent/Cargo.toml) | The source agent remains the default binary. Feature `driver` exposes `forge_agent::driver` and the Unix benchmark CLI. | Main, #109 |

The verified release descriptor binds the protected paths, role definitions
and phase recipes. The source now names the consolidated packages for CI and
MCP, covers the moved Work, verifier and release-actor sources, and identifies
the Local and terminal verification scopes. The changed descriptor has a new
digest. Historical receipts belong to the verifier, actor and policy version
that produced them. Matching trusted installations and an N-to-N+1 archive
receipt remain operator work.
[Protected paths and variants](../../src/rust/forge-ci-common/resources/native_policy.yaml)
· [Release roles](../../src/resources/deploy/k8s/charts/forge-jetstream/files/release-roles.json)
· [Capture arguments](../../src/rust/forge-ci-common/src/release_inputs.rs)
· [Policy descriptor](../../src/rust/forge-ci-common/src/native_policy.rs)
· [Installed pin checks](../../src/rust/control-plane/forge-ci/src/verifier/host/lifecycle.rs)

## Dependency policy reconciliation

The master document calls for **28** consumer profiles. Its companion YAML
contains **29 distinct** `(package, extra_args)` entries. The unchanged live policy has **18** active entries. Ten
identities occur in both files and four have identical check kinds and crate
sets. Nineteen target identities are absent from the active list and eight
active identities are outside the target list.

An offline Cargo dependency-tree comparison on this branch evaluated each
entry's package, features and target with normal edges and proc macros
excluded. Thirteen profiles match. Five resolve with different crate sets.
Nine profiles require the four future game packages, and two require the
future Portal host or playtest-mount features.

| Resolved profile with a difference | Observed difference from the companion YAML |
| --- | --- |
| `forge-web-host` | The target requires `forge-ui`, `forge-ui-web`, `hyper` and `tokio`. All four are absent. |
| `forge-studio/server` | The target requires `forge-web-host`. The two absorbed Work package names have dropped out as intended. |
| `forge-portal-web` default, WASM and asset-builder | All three retain the extra `forge-ide-ui` facade. |

The master plan places the asset pipeline in `game/`.
The live policy's staged comments still refer to an authoring cooker, place
the reusable web host under `runtime/`, and describe both that host and
`forge-portal-web` as absent. The actual crates live in `ui/` and `portal/`. The policy membership list
had 41 entries against the 43-package #108 workspace. The policy still names
absorbed packages. Membership, dependency edges and consumer selectors need
the separate Wave 2C sync against this 32-package tree.
The separate WASM expansion rule already names the portal web package.
[Live policy](../../src/rust/forge-repo-tools/resources/dep_policy.yaml)
· [WASM rules](../../src/rust/forge-repo-tools/src/check_dependencies/check.rs)

## Remaining work in dependency order

1. **Review the five source mergers and prepare the policy sync.** Compare
   the merged targets, feature sets, source ownership and package selectors
   with their old definitions. Apply a separate dependency-policy update for
   the 32-package layout so the package inventory and mandatory gates can
   resolve the survivors. Record build, test and lint results on the integrated
   source before issuing release evidence.
2. **Qualify the protected transition.** Keep the previous trusted verifier,
   actor and descriptor available for historical receipts. Install a matching
   new verifier and actor, update their expected descriptor digest, and exercise
   their fixed CI, MCP and portal build recipes and the revised terminal phases.
   Independently rebuild the selected binaries and compare them with protected
   capture. Record a sealed `release-assets` bundle and a successful N-to-N+1
   archive before the next protected promotion.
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
5. **Move the remaining flat packages.** Move the five kernel members,
   `forge-jobs`, `forge-usage`, `forge-ci-common`, `forge-postgres`,
   `forge-k8s`, `forge-scene` and `forge-repo-tools` to the inventory's
   target directories. Update source-path ownership, boot inventory, policy
   paths and build consumers in the same changes. Review binary entry points
   against the plan's thin-wrapper convention.
6. **Complete Wave 2C for the final feature and package set.** Reconcile the 28/29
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
