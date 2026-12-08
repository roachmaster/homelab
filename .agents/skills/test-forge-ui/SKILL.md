---
name: test-forge-ui
description: Test or review the generated Forge IDE in a real browser, reuse its headless acceptance suite, and report visual, keyboard, request-lifetime and admission evidence. Use for Forge UI QA or regression verification, not browser setup or generic website automation.
---

# Test Forge UI

Test the actual generated application and real WASM, not a handwritten substitute.
The repository already has a sandboxed headless Chrome suite and structured reports.
Read its [current guide](../../../src/rust/applications/forge-portal-web/tests/browser/README.md)
before running or extending it; its catalog and evidence scopes are authoritative.
This skill adapts [Playwright MCP guidance](../../../docs/design/skill-sources.md)
to that existing workflow. It installs no server, extension, browser or service.

## Choose the evidence needed

- **Document/skill-only change:** validate links, metadata and claimed APIs/commands,
  and review realistic design scenarios against the guardrails. Report that no
  application was changed and browser execution was not required.
- **Model, generator or adapter change:** run the applicable native/schema/ABI and
  generation checks, plus actual browser acceptance when behavior or rendering is
  affected. `make ui-check` and `make ui-qa-check` are useful but neither proves
  browser-to-agent acceptance. Do not treat a focused run as the full gate.
- **Full browser acceptance:** use `make ui-qa` from the repository root with the
  documented prerequisites already present. It rebuilds atomic assets/WASM, uses
  owned localhost fixtures and ephemeral identities, and runs the fixed ordered
  suite. Do not narrow it with package flags or replace real-agent cases with mocks.
- **Exploratory investigation:** use an already available, authorized Playwright
  browser tool against a test-owned local instance when useful. It supplements the
  reproducible gate; successful manual exploration does not replace the suite.

If a prerequisite or sandbox blocks a run, report the exact failed stage and what
remains unrun. Do not auto-install packages, run an upstream launcher, add MCP
configuration, start an exposed server or change host security as a fallback.

## Assert the rendered deliverable

Review changed screens against
[Design Modern UI](../design-modern-ui/SKILL.md). Check the primary action,
launcher and documentation differentiation, readable surfaces, responsive
grouping, keyboard focus, and any reduced-motion behavior while the screen
is visible.

Native tests exercise the model and renderer. For changes to generated output,
also assert what the browser renders.

- Assert heading text, table headers and cells, emphasis, and links in their
  rendered order.
- Check that Markdown heading markers and table delimiters disappear from
  rendered prose. Preserve literal markers in code examples.
- Capture and inspect screenshots while the content under test is visible.
  For Chat, capture the reply before switching conversations.

## Explore without changing the architecture

Use fresh page/accessibility snapshots to identify current controls, and target
their roles, accessible names or current element references rather than guessing
coordinates or reusing stale references after a render. Check screenshots as well:
an accessibility snapshot cannot reveal clipping, spacing or visual focus quality.
Verify visible state and relevant effects after an action, not just click success.

Exercise meaningful paths for the requested change: keyboard focus versus selection,
tree/filter/pagination and pane controls, desktop/narrow layouts, empty/partial/
denied reports, long/HTML-like text, rapid repeated actions, late responses, local
cancel/retry, refresh and browser leave/return. Check that report-local actions do
not create inspection requests and obsolete report/file events cannot act on the
current view. Preserve session/revision/request/report guards and fail-closed DOM
clearing. Do not claim these paths passed if they were only inspected statically.

Keep the app's ownership split: YAML/Rust declarations generate web assets;
worker/WASM owns application policy; generated I/O glue uses admitted effects;
host and remote agent authorize independently. Test-driver JavaScript is permitted
test code, not permission to hand-author application JS. A fix belongs in the
declaration, Rust model or reusable generator/adapter primitive responsible for it.

## Chat layout checks

For visual changes to Chat, pair the full `make ui-qa` run with a focused
inspection of the generated page. Use the [Chat layout guidance](../design-forge-ide-ux/SKILL.md#shape-a-chat-layout)
and reuse test-owned loopback fixtures. A controlled reply is sufficient for
measuring layout and scroll behavior. Record it as controlled fixture evidence.

- Compare desktop and phone screenshots with a short prompt and reply. Below
  640px, verify no more than two header/navigation bars, a readable active
  title trigger, and a reachable New chat icon. Check a narrow portrait and
  short landscape viewport when the change affects width or height.
- Open Conversations from the title with keyboard and touch. Exercise local
  and saved selection, retention management, Escape, the close control and
  focus return. Confirm management stays in the drawer and changing threads
  closes it while preserving drafts. Keep search coverage honest about scope.
- Exercise empty and populated drafts. Check that the inline Send icon has a
  visible disabled shape, an accessible name and a 44px touch target. Verify
  Tab moves from Message to enabled Send, the placeholder is visible, and the
  accessible input label remains available without a separate visible row.
  Measure the idle composer border against its adjacent rendered colors and
  verify at least 3:1 contrast.
- Use a long reply to check that the transcript scrolls with Message and Send
  visible and that the page has no unintended horizontal overflow. Switch
  between Chat and Workbench to exercise each screen's layout independently.

Report viewport sizes and which checks ran. Treat conversation recovery after
reload as a separate behavior that requires its own test.

## Mail layout checks

Use the [Email view pattern](../design-modern-ui/SKILL.md#email-view-pattern)
with test-owned inbox, active thread, archived thread and compose states.

- Compare phone and desktop inbox screenshots with a long subject and a real
  bounded preview. Check edge-to-edge divider rows, sender/date hierarchy,
  preview clamping, a named Reply ready status, and no horizontal overflow.
  Check every rendered action's keyboard focus and 44px touch target.
- Keep global navigation visible. Verify the list has Inbox/Archive filters,
  Refresh and a floating Compose action, while an open thread has Back and
  the actions supported by its actual state. Check the desktop sidebar and
  the phone's single-pane reader independently.
- Inspect a populated thread before leaving it. Verify distinct email headers,
  actual per-message dates where supplied, expandable recipient details,
  safe Markdown bodies and hairline message dividers. Check metadata clears
  with protected content on teardown. Missing date/preview fields must retain
  a usable view without invented values.
- Open Reply to thread with the keyboard and touch. Verify the composer is
  reachable, draft and submission identity survive recovery, and pending or
  archived states preserve their existing guards. Exercise paging, refresh,
  retry, back navigation and draft-discard behavior. A visual Archive folder
  does not prove a manual archive mutation or unread persistence exists.

## Telemetry and dashboard checks

For changed task lists or usage cards, inspect the rendered phone and desktop
states and exercise their controls in the existing browser path:

- Check readable relative/short UTC dates in primary content, with exact times
  available through keyboard/touch-accessible details. Raw ISO strings belong
  in the tooltip/details rather than the visible summary.
- Check readable text and contrast for success, cancellation, busy, error and
  unknown/stale pills; state must remain understandable without color.
- Compare quota bars and accessible values with supplied percentages, including
  zero and full usage. Unknown/unsupported allowance must not display a fabricated
  value. Verify exact wide counters remain available when KPI labels abbreviate.
- Select a different provider and verify refresh and accounting details stay
  beside that card. Toggle details by keyboard, retain disclosure/focus across
  background updates, and confirm refresh targets that provider without starting
  a model turn. Check long titles and metric groups for phone overflow.

## Workbench acceptance checklist

Use [Design Forge IDE UX](../design-forge-ide-ux/SKILL.md) for the product hierarchy
and [Design Forge UI](../design-forge-ui/SKILL.md) for ownership. For a design-only
review, record these as static judgments and untested interactions. For runtime
acceptance, inspect fresh screenshots **and** exercise the affected controls:

- **Primary task:** from an admitted project, find and select a file/declaration.
  Explorer must read as file navigation; selected work must dominate the initial
  desktop view. A report/metrics grid with IDE labels fails this check even if all
  buttons work. Do not accept an invented source buffer as a substitute.
- **Supporting information:** inventory, counts, metadata and long caveats are
  behind discoverable disclosures/optional tools by default; opening/closing them
  preserves selection and does not issue inspection requests. Concise actionable
  partial/denied/stale status stays visible. Verify useful analysis remains reachable.
- **Input and layout:** complete the path with keyboard only, then touch/pointer.
  Test the affected desktop, phone/tablet and portrait layouts and zoom; keep names,
  context selectors and actions readable. Check focus versus selection, meaningful
  accessible names, scroll ownership, long text, and hide/reopen/reset of supporting
  panels without hover or drag-only actions. Narrow switches retain selected work
  and a visible focus target. Screenshots alone do not establish accessibility.
- **Truth and lifecycle:** check empty/partial/denied/stale data and repeated
  selection against the same accepted context. Current read-only inspection must
  not promise source editing, but it must not force a dashboard layout either.
  If a real editor is implemented, verify WASM-issued typed display/update/close,
  generated host lifecycle/change events, composition/edit acknowledgments,
  stale-instance rejection, focus return and protected-content disposal. Verify
  source/save admission separately; widget callbacks alone are not save evidence.

Report which criteria passed, failed or were not exercised. Keep product hierarchy
findings separate from functional test results; neither proves the other.

## Mobile Workbench chrome checks

Inspect the actual generated Workbench at phone and short landscape sizes.
Measure the compact identity breadcrumb header, global view strip, and pane
strip. Verify there are no additional idle options/status/pane-title bars
between navigation and the file tree or source. A meaningful loading, partial,
stale, or error state remains visible when it affects the next action.

- Open project and layout sheets by keyboard and touch. Check Node/Project,
  pane controls, Reset, Escape, close buttons, backdrop behavior, focus return,
  and no unintended inspection/source request when only showing a sheet.
- Exercise the single search field in file/symbol and entry-filter modes. Check
  mode naming/pressed state, query preservation, bounded input, report guards,
  pagination, focused versus selected rows, and full-name disclosure.
- Open an actual file and verify Back and filename share a row. Check mobile
  pane headings/collapse controls do not repeat the active tab. Confirm File
  cannot navigate to invented source when no file is selected.
- Check Problems counts against supplied report diagnostics and inspect complete,
  partial, unavailable and no-file empty states. Keep count labels distinct from
  compiler/test claims. Verify useful content begins high enough in the phone
  viewport to read several rows or source lines without scrolling the page.

## Mobile source checks

Open an actual inspected file with long lines, such as the Homelab Makefile
in an owned loopback fixture. Capture the initial view at 390 × 844 and
compare the source's top edge and the number of fully visible lines with the
baseline. Check narrower and short landscape viewports when changing layout.

- Open the project breadcrumb sheet with the keyboard and confirm the selectors
  and View options sheet are reachable. Exercise Back to files and the pane tabs. Check that
  the main controls retain their touch hit areas and remain on screen.
- Tab to Wrap and toggle it with Space. Inspect both pressed states and
  verify the solid ring follows the visible pill with a gap and remains
  distinguishable from the pressed fill. Measure the visual pill and the
  44 px mobile hit area independently.
- Check that a long line fits when wrapped and that line numbers stay
  visible. With Wrap off, scroll right and confirm the edge cue disappears
  at the end. Check the single-window footer and paging on a multi-window
  file. Wrap and opening project controls should leave source and inspection
  request counts unchanged.

## Keep browser evidence bounded and private

Use only disposable fixtures and test-owned data for this suite. For optional MCP
exploration, require an isolated test context/profile, no real logged-in browser,
personal storage state or extension attachment. If the available tool cannot
provide that context, use the existing harness or report the limitation. Origin
allow/block lists are guardrails, not an authorization or isolation boundary.
Never enable unrestricted file access, disable the browser sandbox, ignore TLS
errors or expose a browser debugging port to make a test pass.

Follow the harness's artifact allowlist and masking rules. Do not dump credentials,
pairing/session tokens, source reports, raw console/network output, browser storage,
traces or fixture logs into reports or attachments. Inspect screenshots before
sharing; capture only known safe fixture states. Close only resources owned by the
run, and report cleanup failure separately from the original test failure.

## Report what actually ran

The current suite has 28 ordered groups, including ten phone/tablet viewport cases.
Read fresh `QA_OUTPUT` reports and inspect
its generated screenshots. A stopped sequence leaves later groups `not_run`, not
passed. Keep real-agent, actual-WASM probes and controlled fault injection labeled
separately. Local cancellation does not prove remote task termination; a synthetic
page-lifetime event does not prove real browser bfcache use.

Record revision and dirty/source fingerprint, command, stage/scenario outcomes,
screenshot findings, cleanup and remaining gaps. Do not reuse old run directories
as current evidence. If publishing a tested change is authorized, verify the exact
remote commit and its applicable CI separately from local results. Invocation does
not itself authorize fixes, publication, deployment or environment setup.
