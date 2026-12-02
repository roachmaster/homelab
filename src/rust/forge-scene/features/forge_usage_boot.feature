# Usage boot module registration, store binding check, and collector memory doubles.
# Bindings: tests/bdd_forge_usage_boot.rs.

Feature: Usage boot module wires collector over in-memory store and RPC doubles
  The usage boot module validates configuration purely, enforces the upstream
  usage store binding at freeze, and records collected snapshots in memory.

  Scenario: Freezing usage without the store binding fails
    Given the usage boot group needs an upstream usage store binding
    When usage is staged alone and frozen
    Then freeze fails because the store binding is absent

  Scenario: Collector records a provider snapshot over memory doubles
    Given the usage boot group can bind memory store and RPC doubles after freeze
    When usage is staged after memory doubles and runs a collection pass
    Then the collected snapshot is stored and readable in memory
