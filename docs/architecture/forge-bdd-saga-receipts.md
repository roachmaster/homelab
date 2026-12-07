# FORGE_BDD receipts for the three Wave 1C sagas

All three feature files on [main at `a6f6d985`](https://github.com/roachmaster/homelab/tree/a6f6d98589b3fa43bf72c8701f62a76234afa533/src/rust/forge-scene/features)
are specifications awaiting step bindings. Each defines four scenarios.
Closure requires a successful bound run for each of the twelve scenarios
and its matching `FORGE_BDD` receipt.

The Forge Scene runner emits one `FORGE_BDD` JSON line to stderr per executed
scenario when `FORGE_SCENE_BDD_EVIDENCE=1` and the selected steps succeed.
The record contains `feature`, `scenario`, `line`, `test` (the test thread
name) and `assertions` (the declared outcome text). Retain the run's commit
and feature path alongside the receipts so reviewers can locate the binding
and the exact scenario. A run using `verify_scenarios` covers only the
selected titles. The bindings must assert the values below against the system
under test and its doubles. [Receipt emitter](../../src/rust/authoring/forge-scene/src/bdd/execution.rs)

## Standalone web dispatch

A standalone page uses the reusable UI and in-memory dispatch double to
complete a typed request without an IDE session. [Feature specification](../../src/rust/authoring/forge-scene/features/saga_standalone_web_dispatch.feature)

| Scenario | Evidence the binding must assert |
| --- | --- |
| The standalone page renders seeded content without IDE surfaces | Opening the page displays the seeded heading and primary action. Agents, Workbench, Home and Design are all absent. |
| One primary action completes a correlated dispatch round-trip | One activation records exactly one `POST /forge/v1/dispatch` request. Its header destination agrees with its typed payload. The visible reply has the recorded request ID and outcome. |
| A mismatched payload is refused before any completed effect | Submitting a mismatched variant displays a refusal for that request. The double records zero completed effects for it, and the page retains its previously settled content. |
| A full visit completes in memory with zero external effects | From first render through visible reply, the doubles count zero network, database and filesystem calls. |

## Second game replay

A minimal second 2D game uses its own entities and clips with the shared engine,
in-memory cooker and FGR1 replay reader. [Feature specification](../../src/rust/authoring/forge-scene/features/saga_second_game_replay.feature)

| Scenario | Evidence the binding must assert |
| --- | --- |
| Fixed 60 Hz stepping advances test entities deterministically | Hold movement input for 120 ticks at 60 Hz. Check the completed tick count, expected entity position and expected clip frame at tick 120. |
| Cooking publishes a string-ID manifest for the test game | Cook the unchanged sources. Each string asset ID resolves to its cooked bytes, and the manifest contains zero Scout identifiers. |
| FGR1 replay reproduces the recorded test session tick for tick | Replay the recorded session from the first tick. Compare the clip frame at each checked tick and the final position and outcome at tick 120. Reuse the cooked assets throughout. |
| The test game runs on game/ with no Scout dependency | Boot and replay from cooked bytes and input. The dependency inventory includes the shared engine and doubles and excludes `forge-game-scout`. Only test entities appear, and the replay manifest has zero Scout clip IDs. |

## Studio signed preview

A typed Studio project declaration produces a build and an expiring, signed
preview using the store and artifact doubles wired at boot. [Feature specification](../../src/rust/authoring/forge-scene/features/saga_studio_signed_preview.feature)

| Scenario | Evidence the binding must assert |
| --- | --- |
| A declared build completes from typed declarations alone | Submit the declaration. The memory store records the declared project name and completed outcome. Inspect the resulting bundle for generated assets and the absence of handwritten scripts. |
| A completed build opens under a signed preview link | The issued link binds the completed build's digest and expiry. The viewer receives bytes matching that digest and sees the expiry beside the preview. |
| An altered or expired preview link is refused without preview bytes | Exercise an altered digest and a past expiry separately. Each yields a visible refusal and zero bytes released by the artifact double. A fresh signed link still opens the same completed build. |
| The full build and preview workflow stays in boot memory | From build submission through the visible preview, the doubles count zero disk and network calls. |
