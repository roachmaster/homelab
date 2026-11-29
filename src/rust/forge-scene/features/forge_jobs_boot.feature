# Jobs boot module registration, worker ordering, and MemoryJobStore double.
# Bindings: tests/bdd_forge_jobs_boot.rs.

Feature: Jobs boot module wires store and worker over MemoryJobStore
  The jobs boot module stages store and worker groups with freeze-time ordering,
  defers filesystem access until creation, and executes jobs over MemoryJobStore.

  Scenario: Worker group fails freeze without a store provider
    Given the jobs worker boot group needs a job store binding
    When the worker group is staged alone and frozen
    Then freeze fails because the store binding is absent

  Scenario: Store and worker execute a submitted sum job in memory
    Given the jobs boot module can wire the worker over MemoryJobStore
    When a sum job is submitted through the store client and processed by the worker
    Then the job reaches succeeded state with the computed total
