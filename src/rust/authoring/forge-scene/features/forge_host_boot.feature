# Host L4 composition root registration, freeze ordering, and cross-crate memory swap.
# Bindings: infrastructure/forge-host/src/host/tests/bdd_boot.rs.

Feature: Host composition root freezes all six groups and swaps storage doubles cleanly
  The forge-host boot module enforces upstream capability bindings at freeze
  and composes all four active daemon plans over PostgreSQL memory doubles without I/O.

  Scenario: Freezing host without upstream capability groups fails
    Given the host boot group needs upstream storage, work, worker, publication, and usage bindings
    When host is staged alone and frozen
    Then freeze fails because upstream capability bindings are absent

  Scenario: Swapping PostgreSQL for memory doubles freezes the full six-group graph
    Given the host composition root can compose all six groups over PostgreSQL memory doubles
    When host assembles the full workspace graph with memory storage doubles
    Then all six groups freeze and every daemon plan and catalog resolves cleanly
