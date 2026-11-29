# Publication, native CI, and merge, end to end in memory,
# with the Jenkins double scripted to fail. Incident basis:
# the repair workflow for a failed main verification produced
# an attempt with no source changes and escalated as
# no_source_changes instead of repairing anything.
# Bindings: tests/bdd_saga_publication_repair.rs.

Feature: CI failure enters bounded delivery repair and exhaustion escalates
  A failed build is an event that triggers the repair branch of
  the saga, bounded by the retry budget. A repair attempt that
  changes nothing is recognised, and a spent budget escalates.

  Scenario: A failed build is repaired within budget and the delivery completes
    Given the saga harness can assemble an in-memory Forge from boot memory doubles
    And the reviewer can approve an implementation that awaits publication
    And the Jenkins double can fail the first build and pass the second
    When the publication worker ticks
    Then the event stream shows a CI failure checkpoint and a queued repair
    When the repair is published and the second build passes
    Then the delivery is merged and verified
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
    Then the workflow escalates with cause publication failed
    And the number of repair attempts equals the configured budget
