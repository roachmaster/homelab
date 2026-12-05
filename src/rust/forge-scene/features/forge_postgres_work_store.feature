Feature: Work admission and repair preserve scoped PostgreSQL receipts
  The work store submits and repairs work within one owner and project.
  The database script checks the order, arguments, and result of each statement.

  Scenario: Submission replay preserves the original receipt after the task advances
    Given the PostgreSQL work store can admit work for owner "alice" in project "homelab"
    And the work database can find a matching first-event submission receipt and a running task at revision "3"
    When the operator submits the same work again
    Then the original queued receipt is returned with the current running task
    And the database commits "4" statements without another write or notification

  Scenario: A frozen workflow policy preserves replay after the request fence changes
    Given the PostgreSQL work store can admit work for owner "alice" in project "homelab"
    And the work database can find the submission receipt under its frozen policy and a running task at revision "3"
    When the operator submits the same work again
    Then the original queued receipt is returned with the current running task
    And the database commits "5" statements without another write or notification

  Scenario: Reusing a submission key for changed work rejects the new intent
    Given the PostgreSQL work store can admit work for owner "alice" in project "homelab"
    And the work database can find a conflicting submission receipt with no matching policy evidence
    When the operator submits changed work with the same key
    Then the work store rejects status "409" with code "idempotency_conflict"
    And the database rolls back after "3" statements

  Scenario: A full queue refuses new work
    Given the PostgreSQL work store can admit work for owner "alice" in project "homelab"
    And the work database can find no submission receipt and "2" pending tasks
    When the operator submits new work
    Then the work store rejects status "503" with code "queue_full"
    And the database rolls back after "3" statements

  Scenario: A workflow submission with a stale base revision is refused
    Given the PostgreSQL work store can admit work for owner "alice" in project "homelab"
    And the work database can report one pending task and a newer completed merge
    When the operator submits workflow work against the old base
    Then the work store rejects status "409" with code "result_mismatch"
    And the database rolls back after "4" statements

  Scenario: A blank submission is rejected before opening a transaction
    Given the PostgreSQL work store can admit work for owner "alice" in project "homelab"
    When the operator submits an empty prompt
    Then the work store rejects status "400" with code "invalid_request"
    And the work database sees no acquisitions or statements

  Scenario: Repair schedules only open findings and restores the parent recipe pin
    Given the PostgreSQL work store can admit work for owner "alice" in project "homelab"
    And the work database can schedule repair from an existing review with open and resolved findings
    When the operator requests a repair for task revision "7"
    Then the completed parent advances to revision "8" with a recorded child task receipt
    And the database commits "15" statements with one receipt and checkpoint notification

  Scenario: A failed repair schedule rolls back the temporary parent recipe pin
    Given the PostgreSQL work store can admit work for owner "alice" in project "homelab"
    And the work database can refuse a repair schedule after the recipe pin and feedback writes
    When the operator requests a repair for task revision "7"
    Then the work store reports the database schedule error
    And the database rolls back after "8" statements

  Scenario: An existing repair receipt is replayed without a duplicate child task
    Given the PostgreSQL work store can admit work for owner "alice" in project "homelab"
    And the work database can find the matching repair receipt at revision "8"
    When the operator requests a repair for task revision "7"
    Then the saved repair receipt is returned with its original event identity
    And the database commits "4" statements without another write or notification

  Scenario: A stale repair request is rejected before looking up a recipe
    Given the PostgreSQL work store can admit work for owner "alice" in project "homelab"
    And the work database can lock task revision "8" and find no repair receipt
    When the operator requests a repair for task revision "7"
    Then the work store rejects status "409" with code "revision_conflict"
    And the database rolls back after "2" statements

  Scenario: An existing pending source review prevents another repair review
    Given the PostgreSQL work store can admit work for owner "alice" in project "homelab"
    And the work database can find a pending source review without a usable candidate review
    When the operator requests a repair for task revision "7"
    Then the work store rejects status "409" with code "reconcile_required"
    And the database rolls back after "5" statements
