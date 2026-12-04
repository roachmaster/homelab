Feature: An agent proxy acts on workspace sync and repair events
  The proxy reconciles durable state and owns Job launch, observation and reporting. A sync Job performs Git on the assigned PVC. An agent repair Job is started for confirmed conflicts.
  Matching WS scenario IDs identify the same lifecycle case in both crates.

  Scenario: WS-01 Confirmed merge survives broker outage
    Given the proxy can read its assigned desired revision from PostgreSQL
    When the proxy starts or reconnects before a wakeup arrives
    Then the proxy queries desired state and requests a sync lease for its assigned workspace

  Scenario: WS-02 Newer merge overtakes delayed wakeups
    Given the proxy can reconcile a wakeup with the latest desired state
    When JetStream delivers the older notification twice after the newer merge
    Then the proxy fetches the current target and starts at most one Job for that workspace and active lease

  Scenario: WS-03 Feature work checkpoints before sync
    Given the proxy can checkpoint the current feature attempt
    When the sync wakeup arrives while the feature worker has unsaved edits
    Then the proxy defers the Git Job and checkpoints the attempt before releasing write authority

  Scenario: WS-04 Concurrent proxy attempts and late results
    Given a proxy can attach the workspace lease identity to a sync Job and its result
    When another proxy already owns the write lease
    Then the denied proxy starts no writable Pod and the current proxy reports using its own lease identity

  Scenario: WS-05 Expired lease with unknown writer state
    Given the proxy can inspect the prior writer by its Pod UID
    When the previous lease expires and termination cannot be confirmed
    Then the proxy retries observation without mounting the checkout for writing

  Scenario: WS-06 Duplicate conflict creates one owner repair
    Given a sync Job can preview the merge on its assigned PVC
    When Git reports conflicted paths for the pinned main and feature revisions
    Then the Job stops before the merge and reports those revisions and paths
    And the proxy wakes the branch owner from the committed repair task

  Scenario: WS-07 Infrastructure failures retry
    Given the proxy can classify a failed fetch or unavailable sync Pod
    When the attempt fails before Git reports a conflict
    Then the proxy records an operational failure and uses retry without invoking the agent CLI

  Scenario: WS-08 Repair completes against current main
    Given the owner can run a repair Job with the assigned workspace lease
    When the repair task identifies the affected paths and both tips
    Then the proxy starts the repair Job under that lease and verifies current main ancestry
    And the proxy reports the verified result before starting branch verification

  Scenario: WS-09 Repair completes against superseded main
    Given a repair Job can report its target while main advances
    When the proxy receives a repaired checkout for the superseded target
    Then the proxy retains the checkpoint and reconciles against the newer desired revision before delivery

  Scenario: WS-10 One branch conflict leaves other work independent
    Given each proxy can work from its own PVC and observe its own desired state
    When one proxy opens a repair while another finishes a clean sync
    Then the synced proxy can resume its branch work and the repair runs in the affected workspace

  Scenario: WS-11 Current workspaces cannot qualify a failed release
    Given the proxy can report workspace sync while protected verification is pending
    When all agents report current checkouts and a required main test fails
    Then the proxies report their workspace outcomes independently of release qualification
