# The workspace synchronization architecture for agent proxies.
# Feature branches do not need identical source trees to main: they
# incorporate main's Git history while retaining their independent
# feature changes. Synchronization is a rebase, attempted by the
# proxy at startup; a conflict is work for the proxy's own agent,
# never a blocked pod and never the orchestrator's default job.
# Source revisions are recorded for verification and traceability
# only — they gate nothing. Bindings: none yet — this file is the
# specification the workspace sync work must satisfy.

Feature: A proxy keeps its feature branch rebased on main and repairs its own conflicts
  At startup the proxy fetches the latest main and the latest of its
  assigned feature branch and attempts to rebase the feature branch
  onto main. A clean rebase is published with publication semantics
  that can never overwrite a concurrent remote change. A conflicted
  rebase is assigned to the proxy's own agent as repair work while
  the proxy stays operational, and the other agents' proxies are
  unaffected either way.

  Background:
    Given a proxy pod is running its agent's persistent workspace
    And the workspace preserves the agent's feature changes and build caches

  Scenario: A clean rebase incorporates main and keeps the feature changes
    Given main has advanced since the last synchronization
    And the feature branch carries independent feature changes
    When the proxy synchronizes the workspace
    Then the proxy fetches the latest main and the latest feature branch
    And the feature branch is rebased onto main without conflicts
    And main's history is incorporated into the feature branch
    And the independent feature changes are preserved on top of main
    And the resulting source tree is not required to be identical to main's

  Scenario: A conflict is assigned to the proxy's own agent
    Given the rebase onto main conflicts
    When the proxy detects the conflict
    Then the proxy stays operational
    And the conflict resolution is assigned to the proxy's own agent
    And the orchestrator is not assigned the resolution
    And the workspace remains in the conflicted rebase state for the repair

  Scenario: The owning agent completes the rebase after repair
    Given a conflict assigned to the proxy's own agent is resolved
    When the agent completes the repair
    Then the rebase is continued to completion
    And the unit tests and the in-memory tests run as the verification checks
    And the rebased branch is published only after the checks pass

  Scenario: A failed repair is retried once, then surfaced
    Given a conflict repair attempt fails
    When the repair is retried
    Then the owning agent attempts the repair once more
    And a second failure leaves the branch unrebased
    And the proxy keeps running on its pre-rebase checkout
    And the failure is surfaced as the repair's terminal state
    And no further automatic retry follows

  Scenario: A restart during repair resumes the same assignment
    Given a conflict repair is in progress
    When the proxy pod restarts
    Then the pod comes up operational
    And the same repair assignment is resumed for the owning agent
    And the synchronization does not restart from scratch
    And no duplicate repair assignment is created

  Scenario: Other proxies operate independently during a repair
    Given one proxy's workspace is in a conflicted rebase under repair
    When another agent's proxy synchronizes its own workspace
    Then the other proxy fetches, rebases, and publishes normally
    And the other proxy's workspace, branch, and caches are untouched by the repair

  Scenario: Publication never overwrites a concurrent remote change
    Given a rebase has completed and its checks pass
    And the remote feature branch has advanced since the proxy fetched it
    When the proxy publishes the rebased branch
    Then the publication is refused rather than overwriting the remote change
    And the proxy fetches the new remote state and synchronizes again
    And a lease-checked push of the agent's own branch is the only rewrite publication performs

  Scenario: The branch advances with no configuration change
    Given the feature branch tip advances on the remote
    When the proxy next synchronizes
    Then the workspace incorporates the new tip
    And the deployment configuration is unchanged
    And the configuration still names only the agent and its assigned branch

  Scenario: Source revisions are recorded for traceability only
    Given a synchronization completes
    When the proxy records the source revisions it synced
    Then the revisions are kept for verification and traceability
    And no later startup consults a recorded revision to approve a move
