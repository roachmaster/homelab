# Forge IDE inline edit

> Historical implementation checkpoint. The Portal Workbench guide tracks current editing and source behavior. [Current reference](../../src/rust/applications/forge-portal-web/WORKBENCH.md)

**Implemented repository slice — reviewed 18 November 2026.** The Workbench prompt, structured single-file diff, direct textarea editing and managed Apply/Undo/status path exist in the current Rust model, host and source agent. The live source project remains read-only unless explicitly opted in. The UML below records the implemented responsibility/recovery flow; conceptual role names in the data table are not a claim of exact exported Rust types. Chat remains the place for longer conversations. The [editable wireframe](../design/forge-ide-wireframes/forge-ide-inline-edit-mobile.svg) preserves the earlier prompt/review sketch; current captures are in the [layout reference](../design/forge-ide-wireframes/README.md).

![Proposed mobile Workbench prompt and diff review](../design/forge-ide-wireframes/forge-ide-inline-edit-mobile.svg)

## Workbench layout

| State | Source pane | Bottom dock |
| --- | --- | --- |
| Reading | Verified source, existing line numbers and Wrap | One row with **Ask Forge to edit Makefile…** and **Send** |
| Preparing | Verified source stays readable | **Preparing proposal…** with an optional **Stop waiting** action |
| Reviewing | Inline diff shows unchanged context and separate **−** and **+** rows with old and new line numbers | **Discard** and **Apply** beside a short change summary |
| Base changed | Proposal remains reviewable with a conflict banner | **Refresh source** and **Discard**. Apply is unavailable. |
| Applied | Freshly verified source after inspection and read complete | **Undo edit** while the applied revision is eligible for reversal |

On desktop, dock the row under the central File pane and leave Explorer and secondary panes in place. On phones, put the dock below the scrollable source area. Reserve space for it and the safe-area inset so it never covers the last line. Use a roughly 48 px idle row and a 44 px minimum touch target. Measure visible lines on the same Makefile fixture at 390 × 844. The earlier numeric line-count target was a design measurement, not a current guarantee. The acceptance fixture checks visible source, dock reachability and focus at the rendered viewport.

Keep **Wrap**, the selected pane, and keyboard focus behavior. A named **Ask Forge** action can open the dock. An optional desktop shortcut should use the same action and remain configurable where it conflicts with a browser shortcut. Make the diff review accessible by keyboard. Announce proposal ready, conflict, and applied states without moving focus out of the user's current control. Use text markers and line numbers alongside diff colors. A preview may reuse the renderer's numbered text rows, but it needs distinct diff row types so a source highlight retains its current meaning.

## Implemented delivery checkpoints

1. **Contextual prompt.** Put the dock on the existing generated Workbench. WASM owns the active conversation and captures the selected file reference, accepted report identity, digest, line window, and bounded excerpt at submit time. Show the attached window in the UI. A change of file while a reply is pending must leave that reply in its originating Chat thread. The implemented **Send** action returns a conversational answer; **Propose edit** requests a structured candidate. Neither action publishes a file change.
2. **Stage and apply a diff.** Structured proposal/review and Discard operate without writes. Apply/Undo/status and direct textarea saves use the separate admitted managed-write capability, native revision fence and durable operation journal. Deployment must opt in to a managed project.

Forge supports digest-checked source reads through `ide.source`, a bounded `PreparedChat` transcript through `ide.chat`, and a generated source viewer with line highlights. Chat and Workbench share the active conversation. When saved history is enabled, a contextual send uses the conversation ID and expected revision. The host separately verifies the excerpt for inference. Reopening a conversation shows the recorded file path, revision, and line range alongside the saved prompt. [Source behavior](../../src/rust/applications/forge-portal-web/WORKBENCH.md#source-and-request-ownership) · [Current wire protocol](../../src/rust/applications/forge-portal-web/src/protocol/mod.rs) · [Runner persistence](../../src/resources/deploy/mission-control/agent-runner/README.md)

The implementation stages proposals in the native web host. The browser uses `ide.edit_write` for Apply, Undo, and status. The host forwards the authorized operation through `ide.managed_write@1`, and the agent owns publication and the durable journal. Browser reload recovery uses the current web host session's latest operation. [Managed workspace configuration](../../src/rust/authoring/forge-agent/README.md#managed-inline-writes)

## Design roles and implemented ownership

| Contract | Contents and authority |
| --- | --- |
| `EditContext` | Admitted node, project, report token and entry ID. Base SHA-256 and exact line-window coordinates. Display path and a bounded excerpt for inference. The display path carries no filesystem authority. |
| `EditProposal` | Native-issued opaque proposal ID, owner/session binding, base identity, expiry, and a bounded diff projection. The native service keeps the canonical candidate bytes. A conversation message can reference the proposal ID for navigation. |
| `ApplyPatch` | Proposal ID and client operation ID. The browser sends no path or replacement bytes. The native host resolves the staged file and replacement. The agent checks its project grant, operation ID, expiry, and base revision. |
| `UndoPatch` | Applied operation ID and a new operation ID. Requires the current file digest to match the recorded applied digest and an available before-image. |
| `WriteReceipt` | Operation ID, typed outcome, and resulting digest on success. Status lookup by operation ID reconciles a lost response without starting a second write. |

The generated main thread owns the prompt input, focus, dock geometry, and safe text rendering. WASM owns conversation routing, file and report identity, proposal lifecycle, and typed effects. The generated worker sends only admitted effects. The native host independently checks session, CSRF token, destination, deadline, and per-project policy. The write agent independently checks project and operation authority before accessing disk. The model returns a candidate and has no write or shell capability in this design.

## UML sequence — propose and apply

```mermaid
sequenceDiagram
    actor User
    participant UI as Workbench
    participant W as Rust WASM
    participant H as Native host
    participant M as Inference runner
    participant A as Native project agent

    User->>UI: Submit prompt for selected window
    UI->>W: Typed propose intent
    W->>H: ide.propose_edit with bound context
    H->>H: Admit session, route and project
    H->>M: Request bounded structured candidate
    M-->>H: Candidate edits
    H->>A: Verify the digest and obtain a native revision
    A-->>H: Native base revision
    H->>H: Stage replacement and issue proposal ID
    H-->>W: Correlated proposal result
    W-->>UI: Preview if context still matches
    User->>UI: Apply reviewed proposal
    UI->>W: Apply intent with proposal ID
    W->>H: ide.edit_write with proposal and operation IDs
    H->>A: ide.managed_write with admitted replacement
    alt Base and authorization valid
        A->>A: Publish guarded change and record receipt
        A-->>H: Applied receipt with new digest
        H-->>W: Applied receipt
        W->>H: Refresh inspection and source
        H-->>W: Verified source or refresh error
        W-->>UI: Show verified source or applied with refresh pending
    else Conflict or denial
        A-->>H: Typed rejection
        H-->>W: Conflict or denial
        W-->>UI: Keep preview and show recovery action
    end
```

## UML state — one edit proposal

```mermaid
stateDiagram-v2
    [*] --> Reading
    Reading --> Preparing: Submit contextual edit request
    Preparing --> Reading: Rejected or stop waiting
    Preparing --> Reviewing: Valid result with matching context
    Reviewing --> Reading: Discard or invalidate context
    Reviewing --> Applying: Explicit Apply and live proposal
    Applying --> Conflict: Base digest changed
    Applying --> Reviewing: Definite denial before publication
    Applying --> Reconciling: No authoritative receipt
    Applying --> Applied: Native applied receipt
    Reconciling --> Applied: Status confirms publication
    Reconciling --> Conflict: Status confirms base changed
    Reconciling --> Reviewing: Status confirms no publication
    Conflict --> Reading: Refresh or discard
    Applied --> Undoing: Explicit Undo and retained before-image
    Undoing --> Reading: Reverted receipt then reinspection
    Undoing --> Applied: Definite rejection
    Undoing --> ReconcilingUndo: No authoritative receipt
    ReconcilingUndo --> Reading: Status confirms reversal
    ReconcilingUndo --> Applied: Status confirms no reversal
```

**Discard** clears the staged review without touching disk. **Undo edit** is a separate guarded write after Apply. Switching from Workbench to Chat alone preserves the proposal. Selecting another file or refreshing its base detaches the review from the current pane and rejects late replies against that context. An in-flight write remains tracked by operation ID until its outcome is known.

## Chat follow-ups after a file changes

Keep file excerpts as structured attachments with a file identity, full digest, and line-window coordinates. Keep the visible conversation history intact. When Apply or Undo succeeds, retire prior attachments for that file across open threads and update the proposal message with a short digest label, such as **Applied · rev a1b2c3d4** or **Reverted · rev e5f6a7b8**. The native receipt supplies the digest. A successful inspection and source read supply the excerpt and its new line numbers.

Each inference request can carry the latest verified file window for that turn. PostgreSQL reconstructs later prompts from the saved conversation text and returns past attachment references only when reopening the conversation. Their revision records preserve the original context. Suspend attachments for the affected file as soon as Apply or Undo starts. For a file-specific follow-up, attach a fresh verified window from the same admitted file and show its revision and line range. While the write outcome is being reconciled or after a failed refresh, show the status and offer source refresh when available. General Chat turns can continue without a file attachment.

## Native write and recovery rules

- Start with one existing regular text file in a write-enabled project. The staged replacement must match exact base bytes, remain within source limits, and preserve line endings and bytes outside the authorized edit. Reject invalid, ambiguous, expired, or oversized candidates before creating an actionable preview.
- Recheck the file identity and current digest at the publication boundary. Use a native-owned write workspace that can enforce the writer fence from validation through atomic replacement. A digest check followed by an atomic rename alone leaves a race with other writers. Keep Apply unavailable where that fence cannot be enforced.
- Persist the operation ID, base and expected result digests, and a bounded before-image in the native write journal. Make the receipt recoverable across a lost response or process restart. A replay of the same request returns or reconciles the original operation. A reused ID with different input is rejected. Leave ambiguous recovery in **Reconciling**.
- On Apply or Undo success, invalidate the original inspected revision and re-read via the verified source path. If the user has opened another file or project, retain its current view and attach the receipt to the original operation. A refresh failure can follow a successful write. Show that distinction and offer refresh recovery. An intervening edit blocks Undo. Expired before-images remove the Undo action.

## Acceptance for configured managed writes

- The Workbench prompt and Chat show the same in-session turn. File switching and late replies preserve the originating thread. Send and proposal preparation send no file-write effect.
- Apply a change that shifts line numbers, switch to Chat, and inspect the next inference request. It must carry the fresh verified revision and line range for a file-specific follow-up, with no superseded attachment. Repeat after Undo, after a lost receipt, and when refresh fails. Verify the conversation retains its historical turns and the proposal displays the receipt revision.
- The diff accurately shows additions and deletions and preserves source text and Wrap. Discard performs no filesystem mutation. Mobile keyboard and touch checks cover the dock, focus, and bottom source visibility.
- Apply rejects wrong session, project, file identity, CSRF, expired proposal, base drift, and operation-ID mismatch before publication. Test concurrent Apply, response loss, restart, refresh failure, and Undo after a later edit.
- Run native contract tests, real-WASM tests, and the browser acceptance suite with owned fixtures. The sequence/state diagrams describe the implemented contract; the linked schematic preserves the earlier layout proposal.
