Feature: PostgreSQL persists workspace sync and repair transitions
  The PostgreSQL saga owns transactions, leases and durable outcomes.
  Matching WS scenario IDs identify the same lifecycle case in both crates.

  Scenario: WS-01 Confirmed merge survives broker outage
    Given PostgreSQL can accept a confirmed merge receipt and write outbox entries
    When the main merge is recorded while JetStream is unavailable
    Then one transaction commits the receipt, each assigned agent's desired revision, and pending wakeups

  Scenario: WS-02 Newer merge overtakes delayed wakeups
    Given PostgreSQL can order accepted merges and record sync results against a specific target
    When a second merge commits before an old wakeup or sync result arrives
    Then the newer revision stays desired and completion of the superseded revision leaves sync pending

  Scenario: WS-03 Feature work checkpoints before sync
    Given feature work and sync can request write authority for the same assigned PVC
    When sync requests the lease while feature work owns it
    Then PostgreSQL leaves feature work in control and keeps sync eligible after release

  Scenario: WS-04 Concurrent proxy attempts and late results
    Given PostgreSQL can identify the current workspace lease holder and lease identity
    When two proxies request write authority and a replaced holder later reports completion
    Then exactly one current lease is granted and the late completion leaves that lease intact

  Scenario: WS-05 Expired lease with unknown writer state
    Given PostgreSQL can hold an expired lease in reconciliation pending termination evidence
    When the previous writer's lease expires while that Pod's status remains unknown
    Then a replacement writer cannot acquire the PVC until termination is confirmed

  Scenario: WS-06 Duplicate conflict creates one owner repair
    Given PostgreSQL can store conflict evidence and assign repair to the branch owner
    When the same conflict is reported twice for the same branch tip and main revision
    Then one repair task records the owner, both revisions and exact paths
    And only the affected branch's delivery stays held

  Scenario: WS-07 Infrastructure failures retry
    Given PostgreSQL can distinguish an operational result from confirmed conflict evidence
    When a fetch or Pod failure is recorded for the current attempt
    Then the target stays pending for retry and no conflict repair is created

  Scenario: WS-08 Repair completes against current main
    Given PostgreSQL can match a repair verdict to the active workspace lease and desired revision
    When the owner reports a verified repair for the current target
    Then the matching sync is completed and the branch becomes eligible for its required checks

  Scenario: WS-09 Repair completes against superseded main
    Given PostgreSQL can preserve a newer sync when an older repair reports success
    When the repaired checkout is confirmed only against an earlier desired revision
    Then the current target stays pending and the earlier result cannot unblock delivery

  Scenario: WS-10 One branch conflict leaves other work independent
    Given PostgreSQL can track each workspace separately from protected main verification
    When one branch records a conflict while another completes its sync and main passes
    Then only the conflicted branch stays held and main can record its release candidate

  Scenario: WS-11 Current workspaces cannot qualify a failed release
    Given PostgreSQL can record workspace completion independently of a main verification result
    When a protected main check fails after all agents complete sync
    Then the main revision remains ineligible for release and deployment
