Feature: Terminal failures move to a durable dead-letter queue
  Forge stores dead-letter records in PostgreSQL alongside the work event
  stream. Planning, branch CI, main verification, and deployment use the
  same terminal failure contract.

  Scenario: Recoverable work stays on the retry path
    Given Forge can classify a failure against the stage's retry policy
    When a recoverable attempt fails and has retries remaining
    Then Forge records the failed attempt and schedules the next eligible retry under the same event
    And the work has no dead-letter entry while recovery is active

  Scenario: Terminal failure records the evidence and frees the queue slot
    Given Forge can settle an event and record its dead-letter entry in one PostgreSQL transaction
    When a failure cannot be retried or the stage exhausts its retry budget
    Then Forge records the event identity, agent or owning stage, failure reason, attempt history, and evidence references
    And the failed event leaves the active queue and the next eligible event can proceed without operator input

  Scenario: Restart after settlement preserves one dead-letter entry
    Given Forge can identify a terminal failure by its event and stage attempt
    When a replacement worker receives the same event after the settlement transaction commits
    Then the original terminal result is visible and only one dead-letter entry exists
    And the settled work starts no additional build or deployment

  Scenario: An expired worker cannot settle an event it no longer owns
    Given Forge can validate ownership of the active attempt before settlement
    When an earlier worker reports failure after another worker takes ownership
    Then the late report creates no dead-letter entry and the current attempt keeps its queue position

  Scenario: An authorized agent can inspect its failed work
    Given Forge can expose dead-letter records and retained evidence to callers with permission for the work
    When an agent requests failed work from Forge
    Then the agent sees eligible records and can inspect why each event stopped
    And another agent's restricted records and evidence remain inaccessible

  Scenario: Replaying repaired work preserves the original failure
    Given Forge can submit an authorized replay linked to a dead-letter entry
    When a caller requests replay after correcting the failure
    Then Forge creates a linked work event that satisfies the current admission rules and reruns the required gates
    And the original dead-letter entry and its attempt history remain available
    And resubmitting the same replay request returns the same linked event
