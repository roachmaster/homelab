# Rust sub-compartment status

On 7 December 2026, `ui/` held three workspace members and `portal/` held five. The other seven directories each
held only a `.gitkeep`. The workspace declared 43 members in total, with 35
still directly under `src/rust/`. The proposed 39-to-31 crate consolidation
remains pending. [Main snapshot](https://github.com/roachmaster/homelab/tree/a6f6d98589b3fa43bf72c8701f62a76234afa533/src/rust)
· [Workspace member list](../../src/rust/Cargo.toml)

| Directory under `src/rust/` | Landed workspace members there | Current ownership or pending work |
| --- | --- | --- |
| `kernel/` | None | Placeholder. Core packages such as `forge-core` and `forge-foundation` still have flat paths. |
| `runtime/` | None | Placeholder. The extracted loopback web host lives under `ui/`. |
| `ui/` | `forge-ui`, `forge-ui-web`, `forge-web-host` | Generic view and worker contracts, declarative web generation, and reusable native HTTP hosting. |
| `game/` | None | Shared engine extraction pending. The current runtime is `src/rust/forge-game-runtime`. |
| `games/` | None | Game-specific crates pending, including the proposed `forge-game-scout`. |
| `studio/` | None | Migration in review. The native service still lives at `src/rust/forge-studio`. |
| `portal/` | `forge-remote`, `forge-remote-https`, `forge-ide`, `forge-portal-web`, `forge-ide-web-host` | Remote clients, IDE, portal web application and portal host. |
| `control-plane/` | None | Placeholder. Service crates such as `forge-ci-service` still have flat paths. |
| `authoring/` | None | Placeholder. The asset cooker remains at `src/rust/forge-asset-cook`. |

## UI and portal ownership

`forge-ui` owns the generic `ViewModel`, `WasmModel` worker framing and
sanitized Markdown renderer. `forge-ui-web` owns the declarative emitters and
`SiteRoute` behind `build-assets`. The flat `forge-ide-ui` and `forge-ide-web`
crates preserve their application-facing APIs through aliases and re-exports.
`forge-web-host` provides loopback HTTP, sessions and the
`/forge/v1/dispatch` bridge used by the portal host.
[UI extraction](../../FORGE_WAVE1A_UI_DONE.md) · [Web host extraction](../../FORGE_WAVE1A_WEBHOST_DONE.md)

`forge-portal-web` owns the portal worker and the portal-specific routes and
transport declarations. Its default WASM profile excludes `forge-game-runtime`
and `sha2`. Playtest still lives in `forge-ide-web/src/playtest/`.
[Portal web dependency contract](../../src/rust/portal/forge-portal-web/README.md) · [Portal moves](../../FORGE_WAVE1A_PORTAL_DONE.md)

## Studio migration in review

The flat Studio manifest declares only the `test-doubles` feature. The portal
host still owns `StudioRelay` and the handwritten JavaScript controller in
`design/studio.rs`. [Studio manifest](../../src/rust/forge-studio/Cargo.toml)
· [Relay](../../src/rust/portal/forge-ide-web-host/src/relays/studio.rs)
· [Controller](../../src/rust/portal/forge-ide-web-host/src/design/studio.rs)

At this snapshot, PR #106 had moved the crate to `studio/forge-studio` on its
feature branch, with `default = []` and the relay behind `server`. The same
PR tracks the declarative replacement for the controller. [Studio migration PR](https://github.com/roachmaster/homelab/pull/106)

## Dependency policy during the move

`dep_policy.yaml` lists 18 active consumer profiles. These include `forge-ui`
and both the default and `build-assets` profiles for `forge-ui-web`. The
commented `STAGED / PENDING` section reserves checks for future packages such
as `forge-game-engine`, `forge-playtest-web` and `forge-game-scout`. It also
still lists `forge-web-host` and `forge-portal-web` as absent. Their manifests
have landed, but their individual YAML consumer profiles are still staged.
The generic WASM rule for `forge-portal-web` is defined separately in Rust.
[Consumer policy](../../src/rust/forge-repo-tools/resources/dep_policy.yaml)
· [WASM expansion rules](../../src/rust/forge-repo-tools/src/check_dependencies/check.rs)
