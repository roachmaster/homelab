# The workspace synchronization architecture for agent proxies.
# Feature branches do not need identical source trees to main: they
# incorporate main's Git history while retaining their independent
# feature changes. Synchronization is a rebase onto main performed by
# the proxy at startup and between tasks when main advances; a conflict
# is work for the proxy's own agent, never a blocked pod and never the
# orchestrator's default job. Source revisions are recorded for
# verification and traceability only — they gate nothing. Bindings:
# none yet — this file is the specification the workspace sync work
# must satisfy.

Feature: A proxy keeps its feature branch rebased on main and repairs its own conflicts
  At startup and between tasks when main advances, the proxy fetches
  the latest main and its assigned feature branch and attempts to
  rebase the feature branch onto main in its persistent PVC workspace.
  A clean rebase publishes with lease-checked semantics that never
  overwrite a concurrent remote change. A conflicted rebase is assigned
  to the proxy's own agent while new feature claims wait, and other
  agents' proxies remain unaffected.

  Scenario: A clean rebase incorporates main and keeps the feature changes
    Given the proxy can fetch remote refs and rebase its persistent workspace
    When main has advanced and the assigned feature branch carries compatible independent commits
    Then the proxy fetches the latest main and the latest assigned feature branch
    And the feature branch is rebased cleanly onto main preserving the independent feature commits on top
    And the resulting source tree is allowed to differ from main by the agent's feature changes

  Scenario: Dirty working tree changes are checkpointed before synchronization starts
    Given the proxy can inspect its persistent workspace for uncommitted edits and stale Git lockfiles
    When the proxy starts synchronization after an interrupted attempt left uncommitted edits or a stale index lock
    Then the proxy clears any orphaned lockfile under its single-pod PVC authority and checkpoints the dirty edits first
    And rebase begins only after the working tree is clean so no feature work is lost

  Scenario: A conflict is assigned to the proxy's own agent while ordinary work waits
    Given a rebase onto main can stop on a source conflict in the agent's workspace
    When the proxy detects a rebase conflict during synchronization
    Then the proxy pod stays healthy for status, heartbeats, and repair execution
    And exactly one conflict-resolution assignment is queued for the proxy's own agent rather than the orchestrator
    And the workspace remains in the conflicted rebase state while new ordinary feature claims for that branch are deferred

  Scenario: The owning agent completes a single- or multi-commit rebase repair
    Given the owning agent can resolve conflicted paths and continue an active rebase
    When the agent resolves each conflicted commit in the rebase sequence and completes the repair
    Then the rebase continues across any remaining feature commits to completion
    And the offline hermetic branch checks and coverage gate run on the rebased branch
    And the rebased branch is published only after those checks pass

  Scenario: A failed repair is retried once and then aborts back to the pre-rebase checkout
    Given the proxy can bound automatic conflict repair to one retry and record the pre-rebase branch tip
    When the owning agent's initial conflict repair fails and the single retry also fails
    Then the proxy aborts the in-progress rebase and restores the clean pre-rebase branch checkout
    And the proxy stays running with the repair surfaced in a terminal failed state
    And ordinary feature publication on that branch remains held with no further automatic retry

  Scenario: A restart during repair resumes the same assignment without restarting sync
    Given the proxy can persist active conflict-repair state across pod restarts
    When the proxy pod restarts while a conflict repair is already in progress
    Then the replacement pod comes up healthy and resumes the existing repair assignment for the owning agent
    And synchronization does not restart from scratch or create a duplicate repair assignment

  Scenario: Active task cancellation during repair aborts the rebase cleanly
    Given an operator can cancel an active repair or pending task on the proxy's branch
    When cancellation arrives while the workspace is mid-rebase or running conflict repair
    Then the proxy stops the repair worker, aborts the rebase back to the pre-rebase tip, and settles cancellation cleanly

  Scenario: Other proxies operate independently during a repair
    Given each agent proxy can synchronize on its own isolated PVC and assigned branch
    When one proxy's workspace is in a conflicted rebase under repair and another proxy synchronizes
    Then the second proxy fetches, rebases, verifies, and publishes its own branch normally
    And the second proxy's workspace, branch, and build caches remain untouched

  Scenario: Publication uses lease-checked push and never overwrites a concurrent remote change
    Given the proxy can publish a verified rebased branch using Git force-with-lease semantics
    When the remote feature branch advances after fetch and before the proxy pushes its verified rebase
    Then the lease-checked push is refused without overwriting the remote commit
    And the proxy fetches the updated remote branch and synchronizes again before publishing

  Scenario: Runtime main updates trigger synchronization between tasks without pod restart
    Given a running proxy can receive main-updated notifications from JetStream or poll durable desired state
    When main advances while the proxy pod is already running
    Then the proxy finishes or checkpoints any active attempt before synchronizing its branch onto the new main
    And the deployment configuration remains unchanged naming only the agent and its assigned branch

  Scenario: Source revisions are recorded for traceability only
    Given the proxy can record synchronized main and feature commit digests for audit
    When a workspace synchronization completes
    Then the synced revisions are persisted for verification receipts and traceability
    And no later pod startup or chart check consults a recorded revision to gate execution
