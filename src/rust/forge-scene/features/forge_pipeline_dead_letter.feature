Feature: Dead-lettered work returns to the durable retry path
  Forge stores failed attempts in PostgreSQL alongside the task event
  log. A dead-letter record releases the active slot and preserves the
  original task for reassessment under its retry policy. An eligible retry
  creates a committed dispatch event for the JetStream outbox relay.

  Scenario: Recoverable work stays on the retry path
    Given Forge can classify a failure against the stage's retry policy
    When a recoverable attempt fails and has retries remaining
    Then Forge records the failed attempt and schedules the next eligible retry under the same event
    And that attempt stays in the ordinary retry history

  Scenario: A dead-lettered attempt records the evidence and frees its slot
    Given Forge can release an attempt and record its dead-letter entry in one PostgreSQL transaction
    When a failure qualifies for dead-letter handling under the stage policy
    Then Forge records the event identity, agent or owning stage, failure reason, attempt history, and evidence references
    And the attempt leaves the active queue and the next eligible event can proceed without operator input

  Scenario: Restart after a dead-letter write preserves one record per attempt
    Given Forge can identify the failure by its event and stage attempt
    When a replacement worker receives the same report after the failure transaction commits
    Then the original failure is visible and only one dead-letter entry exists for that attempt
    And the task remains available for retry evaluation

  Scenario: An expired worker cannot settle an event it no longer owns
    Given Forge can validate ownership of the active attempt before settlement
    When an earlier worker reports failure after another worker takes ownership
    Then the late report creates no dead-letter entry and the current attempt keeps its queue position

  Scenario: An authorized agent can inspect its failed work
    Given Forge can expose dead-letter records and retained evidence to callers with permission for the work
    When an agent requests failed work from Forge
    Then the agent sees eligible records and can inspect why each event stopped
    And another agent's restricted records and evidence remain inaccessible

  Scenario: A persisted failure enters the retry path
    Given Forge can load a dead-lettered task and its retry state from PostgreSQL
    When the retry worker observes the committed failure
    Then Forge evaluates the original task with its existing attempt history and retry budget
    And other eligible work can proceed while this task waits for a retry

  Scenario: An eligible retry preserves event identity and prior evidence
    Given Forge can schedule an attempt when the task satisfies its retry and admission rules
    When the dead-lettered task becomes eligible to run again
    Then Forge makes the same event available to an eligible agent and the required gates apply to the new attempt
    And repeating retry evaluation leaves exactly one scheduled attempt
    And the prior dead-letter record and attempt history remain available for inspection
