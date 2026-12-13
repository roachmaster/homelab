# Ten peer Cargo workspaces

> Completed migration record. Use the Rust index for current workspace membership and build entry points. [Current reference](../../src/rust/README.md)

**Status.** PR #116 activated the ten independently locked workspaces on main. The Studio worker and twelve executable scenario bindings are the Phase 5 implementation. The integrated browser, platform and protected operator runs qualify the candidate in their respective environments. [Cargo cutover](https://github.com/roachmaster/homelab/pull/116) · [Current inventory](sub-compartments.md)

## Target and ownership

Keep one Git repository and one top-level Makefile. Each shipping project owns `src/rust/<set>/Cargo.toml`, its member packages and a committed `Cargo.lock`. Retire the shipping manifest and lockfile directly under `src/rust/` at cutover. Keep shared inputs such as `src/rust/contracts/` at the repository level. Preserve package names, binary names, feature contracts and workspace lint inheritance, including the established WASM export exceptions.

| Tier | Peer workspace | Member packages | Direct providers | Exclusively optional providers |
| ---: | --- | --- | --- | --- |
| 0 | `kernel` | `forge-core`, `forge-foundation`, `forge-template`, `forge-macros`, `forge-clients` | — | — |
| 1 | `ci` | `forge-ci-common`, `forge-ci` | kernel | — |
| 1 | `ui` | `forge-ui`, `forge-ui-web`, `forge-web-host` | kernel | — |
| 1 | `ide` | `forge-remote`, `forge-ide`, `forge-remote-https` | kernel | — |
| 2 | `runtime` | `forge-jobs`, `forge-usage`, `forge-work`, `forge-postgres` | kernel, ci | — |
| 2 | `game` | `forge-game-engine`, `forge-asset-pipeline`, `forge-playtest-web` | kernel, ui | — |
| 2 | `authoring` | `forge-scene`, `forge-repo-tools`, `forge-doc-tools`, `forge-agent` | kernel, ide | — |
| 3 | `infrastructure` | `forge-host`, `forge-k8s` | kernel, ci | runtime |
| 3 | `interfaces` | `forge-local`, `forge-mcp` | kernel | ci, runtime |
| 3 | `applications` | `forge-portal-web`, `forge-studio`, `forge-game-scout` | kernel, ui, game | ide, runtime |

“Direct providers” means at least one member declares a nonoptional normal or build dependency, including target-specific declarations. “Exclusively optional” means every declaration for that pair is optional. A default feature can activate an optional edge. This gives 20 cross-set pairs, 15 required and five exclusively optional. Scout's default dependency on the engine accounts for the required applications-to-game edge. Portable Portal has its own stricter profile. Track dev dependencies separately for test selection and preserve Forge Scene's direct dev-dependency disjointness.

Exactly **12 package directories move**. Move both CI packages into `ci/`, the three IDE packages from `portal/` into `ide/`, the host and Kubernetes packages into `infrastructure/`, and the local and MCP packages into `interfaces/`. Move Portal Web, Studio and Scout from `portal/`, `studio/` and `games/` into `applications/`. The other 19 packages keep their paths.

## PR 1 — Isolate the Studio relay

Start at Portal's native `studio-mount`. Give `forge-studio` a `relay` feature for its existing relay module and include it in `server`. Select `relay` on Portal's normal Studio dependency and keep the separate `build-assets` build dependency. Keep the existing relay factory, transport, registrar and wire protocol. Leave `forge-host` defaults as they are.

**Acceptance.** Compare locked, offline dependency trees for portable Portal on WASM, Portal host alone, Portal with both mounts, and Studio server. The mounted Portal must exclude `forge-postgres`, `forge-work` and `forge-usage` from its normal tree. Studio server must retain its store. Exercise relay registration, dispatch and errors through the current host entry point and memory doubles. Record this PR as the intentional profile change for the migration.

**Rollback.** Revert the feature and its two consumers together. No package paths or receipts change in this PR. [Studio package](https://github.com/roachmaster/homelab/blob/fca9cba6e2d777ffda1136a00e5909bfc04ccb26/src/rust/studio/forge-studio/Cargo.toml) · [Portal package](https://github.com/roachmaster/homelab/blob/fca9cba6e2d777ffda1136a00e5909bfc04ccb26/src/rust/portal/forge-portal-web/Cargo.toml)

## PR 2 — Move directories while the original Cargo root is active

Introduce `src/rust/workspaces.yaml` as an index of the ten shipping roots. During this PR the root manifest still supplies package membership. Move the twelve packages in small commits. Update live path dependencies, template arguments, Make and browser paths, compile-time includes, boot, coverage and source ownership rules. Update protected path classification before or with each move. Preserve historical receipts and commands that describe historical revisions.

Resolve macro inputs using the nearest Cargo workspace. For an indexed shipping workspace or the transitional shipping root, use `src/rust/` as the base for shared inputs. For an independent consumer, use its own workspace root. At the baseline, 28 of 67 direct package-source `render_template!` calls contain moving prefixes. Preserve incremental tracking for all three macro inputs. Exercise a real macro consumer and the existing `trybuild` fixtures with a target directory both inside and outside the checkout.

**Acceptance.** The root manifest still resolves all 31 packages. Compare normal/build edges, dev edges, public targets and feature selections with PR 1. All live template, boot and release paths resolve, and both the old and new paths receive the intended protection during the transition.

**Rollback.** Revert the path moves and their consumers as one change while the root workspace remains usable. [Template lookup](https://github.com/roachmaster/homelab/blob/fca9cba6e2d777ffda1136a00e5909bfc04ccb26/src/rust/kernel/forge-macros/src/expand/workspace.rs) · [Macro fixture setup](https://github.com/roachmaster/homelab/blob/fca9cba6e2d777ffda1136a00e5909bfc04ccb26/src/rust/kernel/forge-macros/tests/compile_fail.rs)

## PR 3 — Make both layouts verifiable

Prepare the peer-workspace mode on an isolated fixture or candidate checkout. Keep the existing root as the active input on main. The following three workstreams can proceed in parallel against the same index and expected workspace names.

| Workstream | Deliverable | Acceptance fixture |
| --- | --- | --- |
| Repository tooling | Use the index for discovery and Cargo metadata for membership. Derive each package's unique owner from `workspace_members` and `manifest_path`. Preserve declared edge kinds, target predicates, and feature selections. Route Make, boot, affected checks, AST, UI/QA and CI jobs through the owning manifest. | Changing only `src/rust/contracts/work_api.yaml` selects at least `forge-work` and `forge-portal-web`. An unknown workspace, duplicate owner, forbidden production edge or required declaration on an optional-only pair fails with the responsible path. Test-only consumers remain selectable. |
| Release and smoke | Prepare a versioned inventory. Bind the authenticated source tree and a canonical map of all ten shipping manifest and lockfile digests. For each build step bind the invoking workspace, package or tool, target and feature selection. Update the verifier, actor, build and smoke charts, Docker callers and installed policy descriptor together. | A preserved v1 packet verifies under its historical descriptor. A v2 candidate verifies under the new descriptor. A substituted workspace, lockfile, binary or mixed-version receipt fails before activation. Include the `authoring` invocation of `forge-repo` during Portal asset generation. |
| Coverage | Keep the repository-wide line coverage metric. Collect fresh compatible profile data and instrumented-object identities across the ten roots. Merge them at LLVM level, or union executable and covered line identities per canonical source path, then calculate the percentage once. Bind manifests, report digest and source revision to the evidence. | In a shared kernel file, cover line A only from a consumer and line B from both the owner and consumer. The report counts two covered lines. Missing reports, foreign manifests or ambiguous source identities fail. |

The release roles are Portal in `applications`, MCP in `interfaces`, source agent in `authoring`, CI in `ci` and PostgreSQL proxy in `runtime`. The lockfile controlling a Cargo invocation belongs to the invoking workspace. Record the lock map digest in a versioned field with explicit semantics. Keep the archived command witness, the legacy descriptor and its v1 verification path. Use the installed policy to select the protected commands.

Coordinate the separately owned Wave 2C dependency-policy update before the cutover gate. The baseline audit found 25 of 29 target profiles matching. Record the disposition of `forge-web-host`, `forge-studio/server`, `forge-portal-web/host` and `forge-portal-web/host,playtest-mount`. Validate active profiles one at a time with full locked resolution. Treat the current graph as the comparison baseline and fail closed on unauthorized edges.

**Rollback.** Leave the original mode active if any fixture fails. The compatibility code can be reverted without deleting any active manifest. [Release inputs and role checks](https://github.com/roachmaster/homelab/blob/fca9cba6e2d777ffda1136a00e5909bfc04ccb26/src/rust/runtime/forge-ci-common/src/release_inputs.rs) · [Coverage collector](https://github.com/roachmaster/homelab/blob/fca9cba6e2d777ffda1136a00e5909bfc04ccb26/src/rust/control-plane/forge-ci/src/verifier/host/workspace_measurement.rs)

## PR 4 — Activate the ten peers in one cutover

1. Create the ten virtual manifests with explicit members, resolver settings, local path dependencies, inherited metadata and lints. Generate each shipping lockfile against the existing locked versions and cached sources. Compare versions, sources and checksums. Keep the four independent consumer-fixture locks outside shipping-workspace discovery.
2. Audit drift within compatible dependency versions. The baseline legitimately includes two versions each of `nix` and `sha2`. Use a dedicated Cargo lock audit. The existing `pin-check` and `pin-refresh` commands continue to describe Git/task and policy pins. Configure cache reuse without depending on reuse for correctness.
3. Switch local and protected callers and remove the root Cargo manifest and lockfile in the same integrated change. Keep the root Makefile as the entry point. Provide a single-set selector such as `make check SET=interfaces` while preserving the full scope of the protected gates. Update the checkout/build cache identity, artifact paths, agent coverage jobs, and architecture status.
4. Rehearse on a clean checkout with a fresh target directory. For every peer, capture locked offline metadata, resolve its feature and target profiles, and verify focused and repository-wide entry points. Produce a candidate five-role packet and run matching smoke verification. Activate the new descriptor through the normal protected process with the necessary verifier and actor available before the first peer-layout release.

**Cutover acceptance.** Ten shipping `workspace_root` values, ten committed shipping locks, 31 unique members, two or more packages per workspace, four tiers, and the approved 20 direct cross-set production edges. The root has no shipping Cargo manifest or lockfile. Confirm all five release roles and the Portal/Scout artifacts resolve via their intended invocations. The existing rule covers each changed Rust file under 1,000 lines. Track the five pre-existing over-limit files and other baseline gate failures explicitly in the integrated gate results.

**Rollback.** Revert the activation as a unit to the PR 3 layout and its compatible descriptor. Preserve previously issued v1 and v2 evidence and the verifier versions needed to read it. A protected N-to-N+1 rehearsal must demonstrate that the next release can still read the preceding cooked levels and replay archive before recording production qualification. [Release procedure](release-procedure.md)

## PR 5 — Complete Studio, browser and saga acceptance

Implement and serve the compiled Studio worker. Verify that Portal, Scout and Studio load their intended WASM artifacts through the real browser routes. Compare the five pre-split game wire formats and replay behavior with the pinned fixtures. Run the isolated-feature, boot, backend and UI checks on the applicable Linux/macOS configurations, then run the approved offline workspace test matrix. Keep production promotion as a distinct release operation.

Bind the standalone web dispatch, second-game cook/replay and signed Studio preview sagas. Each feature has four scenarios. Retain **12 passing `FORGE_BDD` receipts**, with commit, feature, scenario, test target and observed assertions. Record Studio/browser evidence and protected release/archive evidence separately. [Scenario closure criteria](forge-bdd-saga-receipts.md)

**Rollback.** Revert the Studio worker or its mount independently if product acceptance fails. Keep the verified workspace topology and its receipts available.

### Reproduce Phase 5 acceptance

Run from a clean checkout of the candidate commit. The game fixture records outputs from the playtest implementation at `7840ace7`. Its reproduction script builds the historical game module as the crate root with the pinned dependency versions. That historical revision's unrelated IDE UI has a missing import. The script documents the manifest and local lock entry adjustment, verifies the source assets and compares the regenerated fixture with the committed bytes.

```sh
make migration-sagas
src/rust/applications/forge-game-scout/tests/fixtures/check-pre-split.sh
make ui-check
```

On the Linux verification host, provision the locked Cargo and browser dependencies described in the browser runner, then execute the following commands on the same commit. Retain the status and output of each command independently. The full CI entry point can stop on pre-existing formatting failures before reaching the later gates. The separate invocations provide evidence for those gates. Run the applicable platform checks on a native macOS runner and identify its architecture, toolchain and feature selections in the handoff. [Browser prerequisites and reports](../../src/rust/applications/forge-portal-web/tests/browser/README.md)

```sh
make check-deps
make ci
FORGE_DISABLE_DISPOSABLE_POSTGRES=1 make test ALL_FEATURES=1
FORGE_DISABLE_DISPOSABLE_POSTGRES=1 make test-release ALL_FEATURES=1
cargo run --manifest-path src/rust/authoring/Cargo.toml --locked --offline \
  -p forge-repo-tools --bin forge-repo -- boot-check
make backend-suites SCOPE=branch
make ui-qa
```

The installed Studio-aware peer descriptor selects the `studio_worker` example in both WASM builds. The release packet includes `assets/studio.wasm` and its SHA-256 sidecar. Historical peer receipts verify against the cutover descriptor and its original two-module commands. The chart retains the original descriptor digest for rollback with the matching archived verifier. Both generations use the ten-lock inventory schema. Live activation, five-role Kubernetes smoke and replay of the previous release's cooked archive follow the protected release procedure.

## Verify the shipping checkout

The top-level Makefile runs Cargo against all ten owning manifests by default. The scoped build targets accept an indexed set and an optional package within it. Set `CARGO_TARGET_DIR` to an absolute path to reuse an existing build cache. With no override, Make shares `src/rust/target` across its invocations. Standalone Cargo commands use the owning peer’s target directory by default.

```sh
make fetch-locked
make check-deps
make check SET=interfaces
make check SET=kernel PACKAGE=forge-core
cargo test --manifest-path src/rust/authoring/Cargo.toml --offline --locked \
  -p forge-repo-tools --test consumer peer_layout::full_peer_checkout -- --ignored --exact
```

The checkout integration test clones the committed revision, checks locked offline metadata for every peer and asserts 31 distinct members. It tests valid and mismatched selectors on a fresh Cargo target. The protected `check-deps` entry point also runs workspace validation and `check-cargo-locks`. The latter requires one version, source and checksum per compatible release series across the ten shipping locks. Independent consumer-fixture locks remain under their fixture directories. `pin-check` and `pin-refresh` continue to operate on Git and task pins.

The cutover preserves the 392 package identities from the merged single-root lock, including the distinct compatible-release series for `nix` and `sha2`. Forty isolated Cargo profiles produced identical dependency and feature trees on the two layouts. The package policy covers 31 members and 138 direct local declarations by package pair and dependency kind, with 29 rejection cases. The four original profile discrepancies have the following dispositions.

| Profile | Shipping dependency contract |
| --- | --- |
| `forge-web-host` | The generic HTTP host uses synchronous networking and `httparse`. Its minimal profile excludes UI, Hyper and Tokio. |
| `forge-studio/server` | Studio owns its API and preview listeners. Its server retains its store and excludes the generic web host. |
| `forge-portal-web/host` | Portal’s direct renderer dependency is for markup tests. The native host’s normal graph excludes `forge-template`. |
| `forge-portal-web/host,playtest-mount` | The mount adds the game engine and digest verification. The normal runtime graph still excludes the renderer. Asset generation selects it separately through `forge-ui-web/build-assets`. |

The bytes of `workspaces.yaml`, including its transitional comment, preserve the identity authenticated by the v2 verifier shipped in #115. The ten sibling manifest and lockfile pairs define the current shipping layout. The installed verifier, actor, qualified binary/image pins, protected five-role smoke receipt and N-to-N+1 replay determine production readiness. [Release procedure](release-procedure.md)
