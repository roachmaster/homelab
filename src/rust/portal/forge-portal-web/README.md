# Forge Portal web application

`forge-portal-web` owns the Portal IDE model, the browser worker and the native
loopback host. The default library exposes `UiModel` and the portable IDE
protocol. When compiled for `wasm32-unknown-unknown`, it exports the ABI 19
worker for `/app.wasm`. Browser rendering and generic worker plumbing live in
[`forge-ui-web`](../../ui/forge-ui-web/README.md).

| Feature | What it enables |
| --- | --- |
| `build-assets` | Routes, editor and transport declarations, theme validation, and the native `forge-portal-assets` and `forge-ui-assets` generators. |
| `host` | The loopback HTTP service and its `forge-ide-web-host` executable. |
| `playtest-mount` | The playtest page, verified game WASM at `/playtest/game.wasm`, and the cooked and archived Scout assets. |
| `studio-mount` | Generated Studio pages and the loopback dispatch client (`forge-studio/relay`). The Studio server owns the PostgreSQL connection. |

From the repository root, `make ui-build` generates the Portal bundle and
packages the separate Scout playtest WASM. `make game-cook` cooks the title's
authored levels and art. The protected `make release-assets` recipe performs
the UI checks and includes the cooked files. The deployed executable is still
`forge-ide-web-host`; its Cargo package is `forge-portal-web`.

[IDE model](MODEL.md) · [Host configuration](HOST.md) · [Workbench](WORKBENCH.md)
