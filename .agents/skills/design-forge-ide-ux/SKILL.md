---
name: design-forge-ide-ux
description: Design or review Forge IDE Agents and Workbench UX, file navigation, information hierarchy and keyboard/touch flows. Retained Chat/Mail guidance applies only to historical references or an explicitly requested future UI.
---

# Design Forge IDE UX

Current navigation is Agents, Workbench, Home and Design, using ABI13. Chat is
inactive and Mail is retired. Their layout guidance below is historical/future
reference, not permission to restore controls or inference requests. Preserve
inert legacy snapshots and backend history. Distinguish implemented optional
capabilities from the last verified live configuration in the
[implementation reference](../../../docs/design/implementation-status.md).

Use [Design Modern UI](../design-modern-ui/SKILL.md) before layout changes
to choose the action hierarchy, typography, surfaces, and responsive spacing.
Keep those choices centered on the IDE task described below.

Build a **task-oriented IDE**. In Workbench, start with the user's work in an
authorized project. Help them find a file, select it, and use the dominant work
area. Inspection, source-shape analysis, metrics and
explanations support that work; they do not define the product's identity.
The current read-only capability is a delivery limit, not a permanent design goal.
Do not compensate for missing editing with a fake editor or a report-heavy screen.

Use [Design Forge UI](../design-forge-ui/SKILL.md) for authoring/execution rules:
application assets come from YAML/typed Rust components; main-thread presentation
stays separate from worker/WASM application state. This skill owns the experience,
not a competing frontend architecture. Its [source notes](references/sources.md)
and [pinned adaptation record](../../../docs/design/skill-sources.md) distinguish
local guidance from upstream material. No upstream skill suite is installed.

For Workbench visual critique, polish or design direction, read
[Workbench craft](references/workbench-craft.md): it adapts design-taste and
Impeccable guidance to an operational IDE, not a landing page. For implementation
acceptance, use [Test Forge UI](../test-forge-ui/SKILL.md); wireframes and aesthetic
rules are not usability or browser-test evidence.

## Shape a Chat layout

Use the existing [component declarations](../../../src/rust/applications/forge-portal-web/src/generate/application/mod.rs)
as the source of labels, actions and order. For visual polish, start with the
[YAML theme](../../../src/rust/applications/forge-portal-web/ui/theme.yaml) and the reusable
[style generator](../../../src/rust/ui/forge-ui-web/src/generate/css.rs). Scope
viewport and overflow rules to active Chat so Workbench keeps its own scrolling.

- **Give the transcript the remaining height.** Fit the active Chat shell to the
  dynamic viewport. Keep navigation and conversation controls compact. Let the
  transcript scroll within a flexible middle track and dock Message and Send
  below it. Use a shorter composer and tighter spacing on short viewports while
  preserving touch targets.
- **Budget mobile chrome.** Use at most two header/navigation bars below 640px:
  identity, a current-conversation trigger and New chat share the first; the
  view tabs occupy the second. Put history selection and retention management
  inside one accessible drawer. Preserve keyboard dismissal and focus return.
- **Align the reading column.** Align the open transcript and composer to the
  same edges. Let Forge replies use the full readable width without an outer
  bordered box. Keep user prompts in bounded right-aligned, borderless bubbles
  and wrap long content. Conversation management must not shrink the idle feed.
- **Keep controls recognizable.** Place the Send icon inside the composer's
  trailing edge with a visible disabled shape. Use a placeholder instead of a
  visible Message label while retaining its accessible name. Disclose model,
  file and run controls through Chat options. Check the composer boundary
  against adjacent colors and preserve visible keyboard focus and tab order.

Use the [Chat layout checks](../test-forge-ui/SKILL.md#chat-layout-checks) to
verify the generated screen.

## Shape a Mail client

Follow the [Email view pattern](../design-modern-ui/SKILL.md#email-view-pattern).
The inbox should read as a scannable list: sender and date, subject, then a
bounded body preview, separated by hairline dividers. Keep status distinct from
read/unread state. Use a labeled floating Compose action in the list, and give
the active thread a focused Back/action bar.

Use open email bodies with sender monograms, sender/date headers and a native
recipient disclosure. Preserve rendered Markdown and make long messages scroll
within the reader while the reply action stays reachable. On phones, display
the selected thread as one pane; on wider screens, retain its inbox beside it.
Keep global identity and navigation compact and visible in both cases.

Move to the existing composer through Reply to thread. Preserve generation,
archive, draft, revision and retry semantics rather than adding decorative
controls that promise unsupported actions. Show only actual preview and date
data; the absence of metadata is preferable to a made-up email cue.

Use the [Mail layout checks](../test-forge-ui/SKILL.md#mail-layout-checks) to
verify the generated states and their keyboard/touch interactions.

## Shape a mobile Workbench

Follow the [IDE and tooling workspace rule](../design-modern-ui/SKILL.md#ide-and-tooling-workspace-rule).
Use the current node/project breadcrumb in the identity header to open a native
project sheet; put View options beside it. Below that header, retain only the
global view strip and the local pane strip before the file area. Keep the idle
ready message in inspection details and display actionable/loading state when
needed. Hide repeated mobile pane headings and collapse controls; the pane tabs
already identify the active tool.

Combine file/symbol search and entry filtering into one named field with an
inline mode button. Keep its meaning and scope explicit and preserve accepted
report keys. Use compact tree rows, clear folder/file glyphs, subtle indentation,
and restrained selection. Display actual supplied diagnostic counts on Problems
and concise truthful empty states. Keep File disabled or present an honest empty
state until a file is available. Project and layout sheets must preserve source,
scroll, focus, and drafts unless the user actually changes the admitted context.

## Workbench guardrails

- **Recognizable Explorer.** Use familiar folder/file hierarchy, distinct expansion
  and selection, meaningful file/symbol glyphs and readable names. Do not replace
  navigation with a generic report table or require reading statistics first.
- **One dominant work area.** The selected file/declaration, or a real editor when
  supported, is the visual and interaction center. Keep project/connection/actions
  compact; keep Outline, Problems and analysis as supporting tools. Do not keep
  every supporting tool permanently visible or give it equal visual weight.
- **Progressive disclosure.** Put inventory, counts, metadata, implementation detail
  and long caveats behind named, keyboard/touch-accessible disclosures or optional
  tools, closed by default unless the task requires them. Keep a concise visible
  status for partial/denied/stale data and anything that changes the next action;
  do not hide a consequential limit or repeat the same warning in every pane.
- **IDE conventions with truthful behavior.** Prefer familiar navigation and pane
  patterns over novelty or a dashboard aesthetic. Do not add decorative editor
  tabs, invented source, unimplemented Run/Debug chrome or controls without a contract.
  Real inspection and analysis features remain welcome as contextual tools.

Use the [workbench acceptance checklist](../test-forge-ui/SKILL.md#workbench-acceptance-checklist)
for design review and implementation verification. Aesthetic polish and passing
interaction tests cannot excuse the wrong primary product shape.

## Make source the main work area on phones

- **Keep the file area close to navigation.** Put node/project and View choices
  in the compact identity header. Keep the global and pane tabs as the only two
  control strips before source. Open project/layout choices in native sheets.
  Put Back to files beside the filename, retain one short source status, and
  keep actionable warnings visible.
- **Give each control a recognizable role.** Use underline tabs for the active
  view and pane, and a named Back icon beside the filename. Use the primary
  accent fill and dark text for the pressed Wrap pill. Preserve the 44 px
  mobile hit area with a smaller visible pill and draw a solid keyboard focus
  ring around that pill. Selection and keyboard focus need distinct cues.
- **Keep source readable in either mode.** Make Wrap a browser presentation
  toggle that preserves source text, line numbers and the accepted window.
  When unwrapped, show the right-edge cue only while more content can be
  scrolled to the right. Show source pagination when a neighboring window
  exists. Keep source scrolling bounded so short landscape layouts retain
  usable focus and scroll positions.

Use the [mobile source checks](../test-forge-ui/SKILL.md#mobile-source-checks)
with a real inspected file.

## Establish what the screen can truthfully show

Inspect the actual [portable protocol](../../../src/rust/applications/forge-portal-web/src/protocol/mod.rs),
[view bindings](../../../src/rust/applications/forge-portal-web/src/view.rs),
[component declarations](../../../src/rust/applications/forge-portal-web/src/generate/application/mod.rs)
and a current screenshot when available. Record **existing data/actions**, **new
presentation**, and **new capability requirements** separately.

- Verify the current implementation, not just this description. At the documented
  baseline it returns read-only file metadata and Rust declarations, not full source
  bodies, resolved types, edits or run/debug results. Do not invent source text,
  signatures, compiler diagnostics or an editable tab. Plan real missing capability
  explicitly rather than treating today's read-only state as the desired endpoint.
- Node/project choices come from the admitted session catalog, not arbitrary
  addresses/paths. A visible option is not authorization.
- Existing diagnostics may be plain strings. The Problems view must not
  invent compiler severity or line locations. Missing/unreadable/binary analysis
  is not an empty successful file. Derived counts describe inspected data only.
- Label every proposed action and widget. A wireframe demonstrates a design, not
  implemented resizing, search, browser behavior or accessibility conformance.

## Shape a workbench, then test its interactions

1. **Prioritize the journey.** Keep node/project, connection status and Inspect
   together in compact context chrome. Pairing is an entry state, not a permanent
   oversized panel after admission. Give the selected file/declaration most of the
   workspace; place Explorer, optional Outline and Problems around it. Omit
   unrelated Run/Debug/Terminal controls instead of presenting pretend features.
2. **Use readable density.** Align names, kinds and spans; use consistent row and
   spacing tokens. Use familiar original file/symbol/status glyphs with text or
   accessible labels, never color alone. Reserve emphasis for selection, focus,
   actionable failure and the primary action. Long/native-encoded names need a
   discoverable complete representation; truncation alone loses information.
3. **Specify navigation.** Distinguish focused from selected rows. Define tree
   expansion versus selection, a non-pointer route through each pane, and focus
   restoration after collapse, results and errors. Pane resizing needs keyboard,
   visible non-drag and reset alternatives; touch targets cannot rely on hover.
   Narrow phone/tablet/portrait windows switch supporting panes without losing the
   selected work or focus, rather than shrinking every pane into unreadable columns.
   Keep project selectors, names and actions readable at zoom. Avoid browser-shortcut
   conflicts and do not equate compact desktop density with touch usability.
4. **Design adverse states.** Cover unpaired, no allowed project, no report,
   loading, complete, partial, unavailable/denied, timeout and local cancellation.
   Keep accepted content tied to its node/project and request revision. A changed
   selection or late response must not display another project's report. Retry is
   explicit; no fake progress percentage or claim that Cancel stopped the agent.
5. **Keep new tools honest.** The implemented file/symbol filter operates on the bounded
   accepted report unless a separate backend contract is requested. It is not
   full-repository or source-content search. Specify what pagination, exclusions
   and partial data mean for matches. Do not add backend effects just to make a
   pictured control appear functional.

## A real editor fits the architecture

When source display/editing is requested, use the UI skill's
[editor-host boundary](../design-forge-ui/SKILL.md#when-an-editor-host-is-requested)
and the [future lifecycle contract](../../../src/rust/applications/forge-portal-web/WORKBENCH.md#proposed-unimplemented-editor-host-lifecycle).
WASM orchestrates the document and requests display through typed effects/view
bindings; a generated main-thread JavaScript host mounts the real widget and
returns typed events. This is compatible with Forge, not a reason to stay an
inspection UI. Source operations, bindings and widget integration remain proposed
until actually implemented and verified; a skill update does not implement them.

## Wireframe first

For a wireframe request, produce editable design-only SVGs and readable previews,
plus a short interaction/status legend. The SVG is documentation, **not** a raw
runtime asset/template or a loophole for hand-authored application HTML/CSS/JS.
Use fictional data shaped like actual DTOs. Start with the main task, one partial
or failure view and a narrower layout when they clarify real decisions; do not
generate arbitrary visual variants as a substitute for a coherent flow.

Annotate ownership: main thread owns pane/focus/scroll presentation; WASM owns
selected project/file/declaration, filters and request/result policy; worker glue
performs only approved effects; host/agent retain admission. Map any later change
to typed declarations/tokens or a reusable generator primitive. Missing primitives
are implementation gaps—not permission to hide app-specific JS in an emitter.

Use the [first workbench wireframes](../../../docs/design/forge-ide-wireframes/README.md)
as a concrete status-labeled example, not a permanent pixel specification.
For a component/page breakdown, consult the [decomposition](../../../docs/design/forge-ide-components/README.md): separate screen compositions from local panes and asynchronous states, identify typed inputs/events and their owner, and make navigation/history policy explicit without inventing stable report IDs or backend routes.
The [current workbench guide](../../../src/rust/applications/forge-portal-web/WORKBENCH.md) distinguishes
implemented controls from the earlier wireframe notation. Verify actual desktop
and narrow browser behavior when implementing; do not call new layout accepted
from native model tests or static visuals alone. Keep focus distinct from selection,
all report-local actions keyed, and pagination bounded and reversible.

## Review and handoff

- Can a user recognize an IDE/workbench and find/select a file immediately,
  without reading metrics or an explanation? Does the selected work dominate?
- Can the user identify the current project, selected file/symbol and concise data
  status? Are analysis, metadata and long limits discoverable without dominating?
- Can the same task be completed with keyboard and touch? Are selection, focus,
  loading and error distinct, controls meaningfully named, and optional panels
  reopenable without dragging or hover?
- Do long names, safe text, empty/partial reports, repeated clicks, stale replies
  and narrow windows retain context without fake data or automatic retry?
- Does each proposed control identify existing support versus required model,
  generator or backend work? Is the authoring/worker/admission boundary preserved?
- Inspect rendered pixels for clipping/legibility and verify file links. Static
  wireframe review is not a browser, assistive-technology or backend test.

Return **journey; status/data inventory; visuals; interaction/state contract;
implementation gaps; checks; decisions needed before implementation**. When asked
for wireframes first, stop at that design deliverable. Skill invocation grants no
runtime redesign, new capability, deployment or unrelated refactor authority.
