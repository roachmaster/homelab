# Forge IDE components and transitions

The [component catalog](components.md) and [transition notes](transitions.md)
record the 18 November 2026 design checkpoint. Chat and Mail entries describe
the earlier Portal. The current navigation exposes Agents, Workbench, Home
and Design. The [Portal source guide](../../../src/rust/applications/README.md#forge-portal-web)
maps the current model, host and asset-generation boundaries.

Rust/WASM owns application state and request correlation. Generated main-thread
code owns DOM projection and browser presentation. Generated workers run the
declared transport. The native host and source agent enforce their own
admission and authorization. Use the [UI workspace guide](../../../src/rust/ui/README.md)
for current framing, session and dispatch contracts.

The [Workbench guide](../../../src/rust/applications/forge-portal-web/WORKBENCH.md)
describes the file and inspection paths. The
[browser QA guide](../../../src/rust/applications/forge-portal-web/tests/browser/README.md)
documents the actual WASM and browser verification entry points.
