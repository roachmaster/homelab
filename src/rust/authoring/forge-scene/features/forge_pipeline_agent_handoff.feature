Feature: An idle eligible agent can take over released feature work
  The work event is durable and agent ownership is a renewable lease.
  Reassignment preserves the event, its history, and its retry budget.

  Scenario: An agent releases work it cannot complete
    Given the current agent can record why it cannot complete its work and checkpoint its progress
    When the agent releases its assignment through Forge
    Then Forge records the reason and releases the lease on the original event in one transaction
    And an eligible idle agent can claim the event without operator input

  Scenario: Forge recovers work when its owner becomes unavailable
    Given Forge can distinguish a live lease from an expired one
    When an agent stops renewing its lease after becoming unavailable
    Then Forge returns the event to the eligible queue with its last durable checkpoint
    And the previous owner can no longer publish progress or complete the work

  Scenario: Authorized release revokes the old owner's authority
    Given an authorized caller can free an assigned event through Forge
    When a caller releases the event and the previous agent later reports completion
    Then Forge records the release and queues the event for reassignment
    And the stale completion cannot settle the event or publish its result
    And any in-flight publication is reconciled before a replacement publishes

  Scenario: Only one eligible idle agent claims a released event
    Given Forge can evaluate capability, access, and independent review requirements before claiming work
    When multiple idle agents try to claim the same released event
    Then one qualified agent acquires a new lease and the others receive no ownership
    And the original event identity and retry history are preserved

  Scenario: A durable checkpoint carries task changes independently of an agent's PVC
    Given an agent can save task-scoped changes and progress in a Forge work artifact
    When the agent saves a checkpoint or relinquishes the event with unpublished changes
    Then Forge records a portable checkpoint with the base context, task file changes, completed work, and remaining steps
    And only authorized owners can retrieve the checkpoint and its evidence references
    And credentials and local build caches are excluded from the checkpoint

  Scenario: The next agent resumes on its own branch and volume
    Given Forge can supply the task brief, review history, and a portable checkpoint to the new owner
    When a different agent claims the released feature event
    Then the agent applies the checkpoint's task changes on its own assigned feature branch using its own PVC and binary cache
    And conflicts enter the existing reconciliation path while the previous owner's branch and volume stay isolated
    And the new candidate must pass the required review and feature CI before merge

  Scenario: A successor can recover after an agent disappears before saving progress
    Given Forge can recover the last complete checkpoint and retained task artifacts after a lease expires
    When the previous agent leaves only unsaved work in its private workspace
    Then the successor resumes from the last complete checkpoint or reconstructs the work from the accepted brief and retained evidence
    And the event records which progress could not be recovered and keeps its existing retry history
    And the successor runs the required checks on its own candidate

  Scenario: Temporarily unavailable capacity leaves the event unowned
    Given Forge can retry assignment within a bounded recovery policy
    When no eligible agent is currently idle
    Then the event waits unowned while other eligible work can proceed
    And an eligible agent can claim it when capacity returns within the allowed window
    And exhausted reassignment recovery puts the event and its history in the dead-letter queue
