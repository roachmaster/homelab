Feature: Native worker reconciliation, deadline stop proof, and terminal failure settling
  A native coding worker refuses to reconcile an attempt whose systemd scope
  still reports a live process, writes a reconciliation receipt only after stop
  proof is verified, recovers expired leases into needs reconcile, and lets the
  coordinator settle open retry events when a fatal attempt fails.

  Scenario: Deadline stop reconciliation waits for verified systemd stop proof before re-queuing
    Given a native worker with a live systemd supervisor can share state with the workflow store
    And an implement task with an approved plan can hit its attempt deadline while its scope remains live
    When the worker runs the task and records an unverified deadline stop
    And reconciliation runs on tick one while the process identifier is still active
    And the scope exits with empty cgroup and reconciliation runs on tick two followed by resumption and re-execution
    Then tick one records zero reconciliation receipts and zero duplicate claims
    And tick two writes a reconciliation receipt at the exact task revision and preserves the approved plan
    And the ordered event stream records deadline needs reconcile then resumed then awaiting review under one correlation id

  Scenario: An expired worker lease transitions to needs reconcile with a structured cause
    Given a native worker with a live systemd supervisor can share state with the workflow store
    And a running attempt can lose its lease after a worker crash
    When the recovery worker runs pending reconciliation
    Then the task settles into needs reconcile with a structured lease lost cause
    And a reconciliation receipt is written at the current revision under one correlation id

  Scenario: A fatal attempt failure settles open retry events and escalates the workflow
    Given a native worker with a live systemd supervisor can share state with the workflow store
    And the workflow can hold an open retry event when the runner returns a fatal error
    When the worker runs the fatal attempt and the coordinator ticks
    Then the task lands in failed with a structured failure cause under one correlation id
    And the open retry event is resolved and the workflow phase becomes escalated with zero leaked leases
