# Publication, native CI, and merge: the delivery half of the saga.
# Bound as an executable, voice-checked BDD suite by
# tests/bdd_saga_publication_repair.rs over MergeWorker::process,
# PublicationWorker + ReviewWorker + GitRepositoryProvider
# (ProcessCommandExecutor<MemoryProcessClient>), and WorkflowCoordinator
# sharing saga_harness::SagaDb, pinning current production behavior.

Feature: CI failure enters bounded delivery repair and exhaustion escalates
  A failed build is an event that triggers the repair branch of
  the saga, bounded by the retry budget. A repair attempt that
  changes nothing is recognised, a spent budget escalates as
  handoff, and a mutable merge conflict stops with needs reconcile.

  Scenario: A failed build is repaired within budget and the delivery completes
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the reviewer can approve an implementation that awaits publication
    And the Jenkins double can fail the first build and pass the second
    When the publication worker ticks through the failed build and its repair
    Then the event stream shows a CI failure checkpoint and a queued repair
    And the delivery is merged and verified
    And the workflow is completed

  Scenario: A repair attempt with no source changes escalates
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the reviewer can approve an implementation that awaits publication
    And the Jenkins double can fail the build
    And the repair worker can produce no source changes
    When the publication worker ticks through the repair attempt
    Then the workflow escalates with cause no source changes
    And no further repair is queued

  Scenario: Repeated build failures exhaust the budget and escalate
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the reviewer can approve an implementation that awaits publication
    And the Jenkins double can fail every build
    When the publication worker ticks through the repair budget
    Then the merge finishes as handoff and the workflow escalates with budget exhausted
    And the number of repair attempts equals the configured budget

  Scenario: Merge conflict records needs reconcile and escalates without silent merge
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the reviewer can approve an implementation that awaits publication
    And the merge provider can report a mutable merge conflict
    When the merge worker processes the approved publication
    Then the merge finishes as needs reconcile and the workflow escalates without silent merge
    And no automatic repair or retry is queued past the conflict
