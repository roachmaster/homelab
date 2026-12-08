# forge-playtest-web

The default library exposes the fixed-layout FGS1 snapshot, FGT1 trace, FGP1 pose, FGC1 collision and FGR1 archive-read encoders. The replay journal, `replay::Session`, records title-defined input values in bounded, run-length encoded segments.

On WebAssembly, a title implements `PlaytestGame` over its engine simulation and invokes `export_playtest_wasm!(Game)` in its cdylib. The title supplies its asset slots in wire-ID order, level decoder, input mapping and publication views. The host owns its buffers, validates cooked and historical asset hashes, and activates verified levels at simulation tick boundaries.

The `build-assets` feature emits the Canvas adapter and bounded I/O worker from typed page bindings and endpoint declarations. The I/O worker loads the standalone game from `WASM_ROUTE`. The Scout binding and its wire compatibility fixture live in `applications/forge-game-scout`.
