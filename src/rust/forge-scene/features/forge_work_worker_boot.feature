# Work-worker boot module registration, upstream ordering, and memory doubles.
# Bindings: tests/bdd_forge_work_worker_boot.rs.

Feature: Work-worker boot module wires process, workspace, and store doubles
  The work-worker boot module validates workspace paths without I/O, enforces
  upstream store and usage collector bindings at freeze, and executes over
  in-memory doubles.

  Scenario: Freezing work-worker without upstream store and usage bindings fails
    Given the work-worker boot group needs upstream store and usage bindings
    When work-worker is staged alone and frozen
    Then freeze fails because required bindings are absent

  Scenario: Component registration executes git, workspace FS, and store claims in memory
    Given the work-worker boot module can wire process, workspace, and store doubles
    When work-worker is registered with memory doubles and executes git, FS, and claim calls
    Then each port returns the expected in-memory result
