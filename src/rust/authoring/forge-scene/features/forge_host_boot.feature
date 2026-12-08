# Host L4 composition root registration, freeze ordering, and cross-crate memory swap.
# Bindings: infrastructure/forge-host/src/host/tests/bdd_boot.rs.

Feature: Host composition root freezes all seven crates and swaps storage doubles cleanly
  The forge-host boot module enforces upstream capability bindings at freeze
  and composes all five daemon plans over PostgreSQL memory doubles without I/O.

  Scenario: Freezing host without upstream capability groups fails
    Given the host boot group needs upstream storage, work, worker, publication, Jenkins, and usage bindings
    When host is staged alone and frozen
    Then freeze fails because upstream capability bindings are absent

  Scenario: Swapping PostgreSQL for memory doubles freezes the full seven-crate graph
    Given the host composition root can compose all seven crates over PostgreSQL memory doubles
    When host assembles the full workspace graph with memory storage doubles
    Then all seven groups freeze and every daemon plan and catalog resolves cleanly
