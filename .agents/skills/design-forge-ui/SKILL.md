---
name: design-forge-ui
description: "Design, implement or review Forge UI authoring and execution boundaries: declarative generated web assets, main-thread presentation, and worker/WASM application logic. Use for Forge components, styling, UI generation or browser effects; not generic hand-written frontend work."
---

# Design Forge UI

Before changing UI declarations, use
[Design Modern UI](../design-modern-ui/SKILL.md) to establish the primary
action, content hierarchy, surfaces, responsive spacing, and interaction
states. Apply its quality checks to the rendered page alongside this skill's
authoring and execution rules.

**Application authors do not hand-write HTML, CSS or JavaScript.** This is the
user's Forge authoring constraint, not a universal web-development rule. Read the
[current UI proposal](../../../docs/proposals/forge-ide-ui.md#5-build-output-is-not-runtime-behavior)
for context. Its older PDF/diagram snapshot does not override this rule. The [initial implementation](../../../src/rust/applications/forge-portal-web/README.md) now supplies
`component!`, strict YAML tokens and generated assets, with a portable Rust model
and native host. The [workbench](../../../src/rust/applications/forge-portal-web/WORKBENCH.md) also
provides typed filters, pane geometry/narrow switches and guarded local actions;
inspect actual exports instead of inventing broader docking/widget APIs. Native/Node tests do not substitute for actual browser acceptance.

For Forge IDE layout, implementation or review, also use
[Design Forge IDE UX](../design-forge-ide-ux/SKILL.md). Keep a recognizable Explorer
and dominant selected-file/work area; inspection reports, metrics and detailed
caveats are supporting tools disclosed progressively, not the primary UI. That
skill owns interaction and visual hierarchy; this skill retains the authoring/
execution boundary. Design-only SVG documentation does not become a hand-authored
runtime asset.

For visual quality, read the UX skill's
[workbench craft reference](../design-forge-ide-ux/references/workbench-craft.md).
For transitions, animation or perceived-speed work, read
[generated motion](references/motion.md). These are
[pinned local adaptations](../../../docs/design/skill-sources.md), not permission
to introduce a handwritten frontend or install upstream tools. Use
[Test Forge UI](../test-forge-ui/SKILL.md) for real-browser acceptance.

## Author declarations, generate web assets

- Styles come from **YAML style/theme declarations** or **Rust UI-component macro
  declarations**. Prefer validated properties/tokens and typed component attributes.
- Generate simple semantic HTML from the component model: stable mount regions,
  accessible controls and text slots. Do not author application HTML pages/templates.
- Generate minimal JS glue for messages, browser APIs, DOM presentation and worker
  lifecycle. Application computation and business decisions belong in Rust/WASM,
  not hand-written listeners, fetch handlers or JS state reducers.
- Hiding CSS/HTML/JS in Rust strings, `.forge` blobs, YAML raw-code fields or macro
  string arguments is **not** declarative authoring. Do not use that escape hatch.
  Low-level generator emitters may contain audited reusable primitives, owned and
  tested as generator implementation—not a place to stash each application's code.
- Keep declarations, generator implementation and generated output visibly separate.
  Missing generator support is a scoped implementation/design gap, not permission
  to hand-write the output or invent an entire macro framework without a request.
  Do not delete/migrate existing assets merely because this skill is invoked.

## Divide state and execution deliberately

```text
main thread: display + browser lifecycle / presentation state
  → typed application event → worker: WASM model / computation
  → typed prepared effect → generated worker I/O glue → admitted backend gateway
  → typed result → WASM acceptance / view projection → main-thread display
```

| Owner | Owns | Must not become |
| --- | --- | --- |
| Main thread | DOM, focus, accessibility, scroll, mount/unmount, worker startup/teardown and local presentation/projection state | Backend fetch route, business computation or a second authoritative domain/request-state store |
| Rust/WASM in worker | Application intent, domain/request semantics, selection/revision policy, computations, effect preparation, stale-result acceptance and typed views | Native filesystem/TLS code imported into the browser or untyped JSON state |
| Generated worker glue | Bounded event/result codecs, WASM ABI/buffer plumbing, async network I/O from approved WASM effects, abort/cleanup | A JS business controller, service locator or arbitrary URL proxy |
| Native host / remote agent | Session admission, retained credentials, configured destinations, independent operation/project authorization and typed shared-bridge dispatch | Trust in browser identity headers or unrestricted relay |

The “WASM backend” is local to the worker; it is not the remote Forge agent.
Forward **application-relevant inputs and results** through WASM as typed messages.
That does not mean shipping every mousemove, DOM object, credential or unrelated
page data to WASM or the remote server. Browser-required local presentation work
remains on the main thread. Application data reaches a remote backend only when
WASM emits the corresponding permitted effect. Main-thread asset loading/worker
startup is not a business API call.

## When an editor host is requested

The generated Workbench already has a bounded textarea editor. Use its
[direct-edit contract](../../../src/rust/applications/forge-portal-web/WORKBENCH.md#direct-file-editing),
[typed declarations](../../../src/rust/applications/forge-portal-web/src/generate/application/mod.rs)
and [Rust editor model](../../../src/rust/applications/forge-portal-web/src/model/edit.rs) as the
implementation reference. Do not describe all source writes or editor bindings
as unimplemented merely because a third-party widget is not installed.

- `OpenDocument` binds the accepted report and file. `SetDocument`,
  `SaveDocument` and `CloseDocument` carry the editor instance identity. The
  current editor accepts verified nonempty text up to 4 KiB with consistent
  newline conventions; Rust owns its original text, draft, dirty/conflict state
  and write intent. Existing input/button/visibility bindings project that
  lifecycle; there is no need to invent a widget-mount `UiEffect` for it.
- Main-thread glue owns textarea DOM, caret, composition and bounded unacknowledged
  presentation input. Rust accepts the edits and ignores stale identity/context.
  Dirty or pending file work blocks changing its file/project/report. Agents ↔
  Workbench switching retains the editor; the generated portal handoff blocks
  leaving while a file draft is unsaved. Do not claim unsaved file drafts are durable
  across page navigation. Protected DOM clears on teardown and fatal/resume
  recovery.
- Saving prepares the typed browser `ide.edit_write` effect. The native host
  revalidates source and translates it to the agent's `ide.managed_write` contract.
  The agent requires explicit read/write project grants and a provisioned managed
  workspace, then enforces revision/journal guards. A local draft or optimistic
  callback is not proof of a committed save. Keep conflicts and uncertain operation
  outcomes available for review/status checks; preserve actual Undo limits.

A future CodeMirror/Monaco-style widget or LSP integration needs its own declared
presentation/lifecycle contract. A generated adapter would mount/update/dispose
that widget and own DOM focus, caret and composition; Rust would retain document
identity, accepted revision, dirty/conflict/save policy and stale-result checks.
Keep widget presentation separate from native I/O. Define instance/context guards,
non-echoing programmatic updates and cleanup before calling new widget APIs
implemented. Author configuration/actions through typed declarations and audited
reusable generator primitives, following the same boundary as the current
textarea. Widget/LSP work is a separate scope from documenting or refining the
shipped editor.

## Review a proposed change

1. **Locate its authored source.** Identify YAML/component declarations, generator
   ownership and outputs. Verify macro/schema/API availability; mark illustrative
   names proposed. No editable application HTML/CSS/JS source may hide in templates.
2. **Trace the interaction.** Name input DTO → WASM event → typed effect → worker
   client → host/agent gate → result event → accepted view. Keep native `Task` and
   `IoClient` boundaries; an async JS promise is not the current synchronous Rust
   IoClient implementation. Pure model logic needs no empty registrar or ABI DI container.
3. **Assign state and lifetime.** Name main-thread presentation state versus WASM
   domain/request state. Bound messages, reports and buffers; preserve session epoch,
   revision, request ID and deadline. Retain the accepted report token and guard
   every local selection/toggle/filter/pagination/diagnostic event; file-local
   outline actions also require the current entry. Ignore stale replies. Cancel/unmount stops local
   ownership and fetch where possible, not proof of remote task cancellation.
4. **Preserve admission.** Use the [front-door skill](../design-forge-front-door/SKILL.md)
   and [command trace](../trace-forge-command/SKILL.md): one command path,
   header-selected typed destination/variant agreement, no main-thread bypass.
   Session-filtered selectors are not authority. Keys stay native; host and agent
   permissions remain independent. Render source-derived text safely, never as HTML.
5. **Prove the generated contract.** During authorized implementation, test schema
   rejection, deterministic generation/drift, no overwritten authored files, real
   WASM ABI compatibility, dependency omission and actual browser interactions.
   Cover repeated clicks, stale replies, partial/error views, focus/accessibility,
   mount/unmount, protected-DOM clearing before resume/fatal recovery, bounds and
   zero backend calls on rejected admission. Public local-event changes require
   explicit ABI compatibility and atomic assets/WASM; unchanged native HTTP schemas
   do not imply unchanged public UI APIs. Export real
   public config/factory/registrar integration where a reusable native capability
   is delivered; use [capability delivery](../expose-forge-capability/SKILL.md).

## Catch these shortcuts

| Proposed shortcut | Correct direction |
| --- | --- |
| Add `app.css` and an inline click/fetch handler | Declare component styles/actions; generate the CSS and message glue |
| Move that handler into a Rust raw string or YAML `script` field | Keep application semantics in Rust; extend an audited generator primitive only when needed |
| Main thread computes the tree summary or calls `/inspect` | Worker/WASM computes; worker effect uses the configured single command gateway |
| Worker JS chooses the newest response and rewrites domain state | WASM validates the typed result/token; main thread applies only accepted views |
| “Everything in WASM” removes DOM focus/lifecycle handling | Keep browser presentation/lifecycle on the main thread; distinguish it from domain authority |

Return **authored declarations → generated artifacts; state/worker ownership;
request/admission trace; existing versus proposed APIs; checks and gaps**. For a
docs-only change, validate links/scenarios and report that no browser runtime was
built or tested. This skill adds no deployment, installation or unrelated rewrite
authority.
