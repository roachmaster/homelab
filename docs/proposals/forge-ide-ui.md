# Forge IDE UI browser boundary

The [Portal application guide](../../src/rust/applications/README.md)
describes the current model, host and asset generation. The original
[proposal PDF](forge-ide-ui.pdf) and [Mermaid gallery](../diagrams/mermaid/README.md)
retain the earlier design.

## Current application

Portal navigation exposes Agents, Workbench, Home and Design. Workbench
projects verified inspection reports and source. Managed editing depends on the
configured project grant, revision checks and write journal. Studio and
Playtest use separate feature-selected mounts. See the
[Workbench guide](../../src/rust/applications/forge-portal-web/WORKBENCH.md).

## Cohesive packages and ownership

The [UI workspace](../../src/rust/ui/README.md) owns reusable framing, generated
presentation and native web hosting. The Portal application owns its Rust
model, typed requests, route admission and host composition. Rust/WASM keeps
application state, generated main-thread code handles presentation, and the
generated worker performs the declared transport. Native source capabilities
are documented in the [IDE guide](../../src/rust/ide/README.md).

Use the [browser QA guide](../../src/rust/applications/forge-portal-web/tests/browser/README.md)
for verification. Host, generated assets and WASM belong to the same compatible
release.
