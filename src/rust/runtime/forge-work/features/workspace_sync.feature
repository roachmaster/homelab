Feature: JetStream delivers durable workspace sync wakeups
  PostgreSQL owns the desired revision, workspace write authority, repair tasks,
  and release decisions. JetStream delivers scoped wakeups and redelivers them
  when acceptance is uncertain.

  Scenario: WS-01 Confirmed merge survives broker outage
    Given the relay can read committed workspace wakeups from the outbox
    When JetStream is unavailable after Forge confirms a main merge
    Then each wakeup remains pending until JetStream acknowledges its publication
    And each retry uses the original message identity

  Scenario: WS-02 Newer merge overtakes delayed wakeups
    Given a proxy can resolve its desired revision from durable state
    When JetStream delivers a superseded wakeup twice after a newer merge
    Then the proxy reconciles the current desired revision and may acknowledge either delivery after durable acceptance
    And neither delivery creates a second sync Job for the same active workspace lease

  Scenario: WS-03 Feature work checkpoints before sync
    Given a proxy can record a pending wakeup while feature work holds the PVC
    When the broker delivers the sync notification during feature work
    Then the proxy acknowledges after durable deferral or leaves the delivery available for retry
    And broker delivery changes no workspace write authority

  Scenario: WS-04 Concurrent proxy attempts and late results
    Given JetStream can redeliver a wakeup while another proxy is handling it
    When two proxy attempts receive a notification for the same workspace
    Then acknowledgments settle only the bound broker deliveries
    And a redelivery or late acknowledgment cannot alter the current workspace lease

  Scenario: WS-05 Expired lease with unknown writer state
    Given the broker can redeliver after a consumer loses contact with its Pod
    When the wakeup is redelivered while termination remains unconfirmed
    Then the consumer defers reconciliation and the previous writer retains the exclusion
    And the broker delivery cannot authorize a replacement Job to write

  Scenario: WS-06 Duplicate conflict creates one owner repair
    Given the relay can publish committed repair dispatches to the assigned owner
    When the same conflict is reported again or the repair publish acknowledgment is lost
    Then the relay retries the same committed repair dispatch with its original message identity
    And repair is delivered only to the assigned agent scope

  Scenario: WS-07 Infrastructure failures retry
    Given the proxy can resume sync after an operational failure
    When a fetched wakeup encounters a failed fetch or unavailable Pod
    Then the proxy records a durable retry before acknowledging or leaves the wakeup available for redelivery
    And no repair notification is published for that failure

  Scenario: WS-08 Repair completes against current main
    Given Forge can accept a verified repair result for the current target
    When a committed follow-up wakes the assigned proxy after repair
    Then the proxy acknowledges after reading the completed sync state
    And redelivery cannot start branch verification more than once for the same repair

  Scenario: WS-09 Repair completes against superseded main
    Given a proxy can receive a follow-up after a newer merge is accepted
    When JetStream delivers follow-up for a repair of the older revision
    Then the proxy reconciles the current target and the older repair cannot settle it
    And the latest workspace wakeup stays independently deliverable

  Scenario: WS-10 One branch conflict leaves other work independent
    Given JetStream can deliver independently scoped workspace and release notifications
    When one agent's repair notification remains pending
    Then the synced agent's wakeups and a verified release notification remain deliverable

  Scenario: WS-11 Current workspaces cannot qualify a failed release
    Given the relay can publish release notifications from committed release records
    When all workspace wakeups are settled and protected main verification fails
    Then JetStream receives no release-ready notification for that revision
