Feature: The workspace sync coordinator settles the result of a lease-bound Job

  Scenario: A confirmed merge conflict requests one durable repair
    Given the worker can observe a stopped Job with conflict evidence
    When the proxy reconciles the wakeup
    Then the store receives the exact conflict in a single fenced settlement

  Scenario: A failed fetch requests retry
    Given the worker can observe a stopped Job with an operational failure
    When the proxy reconciles the wakeup
    Then the store receives a retry settlement and no conflict evidence

  Scenario: An uncertain Pod state retains the lease
    Given the worker can lose contact with the Pod while it may still be writing
    When the proxy reconciles the wakeup
    Then the caller receives uncertainty without any settlement

  Scenario: A running Job remains attached to its lease
    Given the worker can observe an unfinished Job
    When the proxy reconciles the wakeup
    Then sync remains pending without any settlement

  Scenario: Feature work holds the PVC
    Given feature work can retain the workspace write lease
    When the proxy reconciles the wakeup
    Then the coordinator defers without starting a Job or settling a result

  Scenario: A newer target can supersede a completed attempt
    Given the worker can prove a clean sync whose target was superseded in the store
    When the proxy reconciles the wakeup
    Then the caller sees superseded and the older proof cannot complete the latest sync

  Scenario: Conflicting revisions must belong to the acquired attempt
    Given the worker can report a conflict for an unrelated main revision
    When the proxy reconciles the wakeup
    Then the caller receives a contract error without creating a repair or releasing the lease

  Scenario: A clean Job settles its exact target
    Given the worker can prove a clean sync for the acquired target
    When the proxy reconciles the wakeup
    Then the store receives a completed sync and the caller sees success

  Scenario: An unavailable store prevents starting a writable Job
    Given the store can be unavailable when the proxy requests the workspace lease
    When the proxy reconciles the wakeup
    Then the caller sees a store error and no Job is started
