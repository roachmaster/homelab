# Forge Wave 1C — Negative fixtures and BDD saga specifications (muse track)

- **Branch:** `feature/muse`
- **Scope:** Wave 1C ONLY — in-memory negative architecture fixtures in
  `forge-repo-tools` plus three specification-only Gherkin sagas in
  `forge-scene`. No crates created or moved, no `dep_policy.yaml` activation,
  no `ui/`, `portal/`, `studio/`, or `game/` source edits, no step bindings,
  and no build or test execution (restructure/spec only).

## What was authored per step

### Step 1 — Negative fixtures (a)–(d)

In `src/rust/forge-repo-tools/src/check_dependencies/fixtures.rs`, following
the file's clone-and-mutate style: each fixture clones the package map,
inserts the future source crate only if absent as a synthetic in-memory
package (`manifest_path` under its sub-compartment, empty `dependencies`,
`default: []`, lib target), then pushes exactly one forbidden edge. No
on-disk crate was created.

### Step 2 — Negative fixtures (e)–(h)

Same file and style. Wasm32 cases carry
`target = cfg(target_arch = "wasm32")`; local paths match the target's
synthetic `manifest_path` directory so the allowlist check is the operative
rejection once the future members exist. Case (h) places both directions in
one graph.

### Step 3 — Saga 1 specification

`src/rust/forge-scene/features/saga_standalone_web_dispatch.feature`:
a standalone non-IDE web page rendering seeded content (no Agents,
Workbench, Home, or Design IDE surface) and completing one
`POST /forge/v1/dispatch` round-trip over `ui/` in-memory doubles —
correlated happy path, header/payload-mismatch refusal with no completed
effect, and a zero-external-effects visit. Specification only.

### Step 4 — Saga 2 specification

`src/rust/forge-scene/features/saga_second_game_replay.feature`:
a minimal second 2D test game with non-Scout entities and clip lengths
stepping fixed 60 Hz ticks (120-tick deterministic run), cooking a
string-ID manifest with no Scout identifier, and replaying a recorded
FGR1 session tick-for-tick on `game/` with no `forge-game-scout`
dependency. Specification only.

### Step 5 — Saga 3 specification and this marker

`src/rust/forge-scene/features/saga_studio_signed_preview.feature`:
a declarative Studio build (typed declarations, no handwritten
JavaScript) completing over `boot::memory` store/artifact doubles, a
signed expiring preview link bound to the preview digest, refusal of an
altered or expired link with no preview bytes released, and a full
build-plus-preview workflow with zero disk/network calls. Specification
only. This file is the completion marker.

All three `.feature` files follow the existing pack voice and structure
(capability `Given`s with `can`/`may`/`needs`, state `When`s, observable
`Then`s) and carry a header stating no step bindings exist yet.

## Fixture case list

| Case | Forbidden edge | Form |
|---|---|---|
| (a) | `forge-ui` (`ui/`) → `forge-ide` | local path dep |
| (b) | `forge-web-host` (`runtime/`) → `forge-postgres` | local path dep |
| (c) | `forge-web-host` (`runtime/`) → `rustls` | registry dep |
| (d) | `forge-game-engine` (`game/`) → `serde` | registry dep |
| (e) | `forge-asset-pipeline` (`authoring/`) → `forge-game-scout` (`games/`) | local path dep |
| (f) | `forge-portal-web` (`portal/`) → `forge-game-engine` (`game/`) | local path dep, `cfg(target_arch = "wasm32")` |
| (g) | `forge-portal-web` (`portal/`) → `sha2` | registry dep, `cfg(target_arch = "wasm32")` |
| (h) | `forge-ui` (`ui/`) ↔ `forge-game-engine` (`game/`) | both directions in one graph |

Today `validate_packages` rejects these graphs at the
workspace-membership guard because the future crates are not yet in
`WORKSPACE_MEMBERS`; after Wave 2C activation the same fixtures reject
at the forbidden-dependency check (and the cycle check for (h)).

## Deferred to Wave 2C

- Activate the 28-profile `dep_policy.yaml` (new workspace members,
  allowed edges, external allowlists, and consumer/WASM profiles for the
  nine sub-compartments: `kernel/`, `runtime/`, `ui/`, `game/`,
  `games/`, `studio/`, `portal/`, `control-plane/`, `authoring/`).
- Create/move the real sub-compartment crates behind the synthetic
  fixture names (`forge-ui`, `forge-web-host`, `forge-game-engine`,
  `forge-asset-pipeline`, `forge-game-scout`, `forge-portal-web`, and
  peers) — owned by the other Wave tracks.
- Bind steps and execute the three saga specifications (saga 1 dispatch
  doubles, saga 2 engine/cooker/replay doubles, saga 3 Studio
  `boot::memory` doubles), including any `forge-scene` harness wiring.
- Run `check_dependencies` against the activated policy to confirm each
  fixture rejects for its edge-specific reason.

## Commit list

One wrapper commit per session on `feature/muse` (hashes assigned by the
wrapper after each session; not recorded in-session):

1. Step 1 — fixtures (a)–(d) in `check_dependencies/fixtures.rs`.
2. Step 2 — fixtures (e)–(h) in `check_dependencies/fixtures.rs`.
3. Step 3 — `saga_standalone_web_dispatch.feature`.
4. Step 4 — `saga_second_game_replay.feature`.
5. Step 5 — `saga_studio_signed_preview.feature` plus this
   `FORGE_WAVE1C_DONE.md` completion marker.
