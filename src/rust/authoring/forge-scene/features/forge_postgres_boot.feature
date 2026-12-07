# Postgres boot module registration, upstream store bindings, and ProofFs double.
# Bindings: authoring/forge-scene/tests/bdd_forge_postgres_boot.rs.

Feature: Postgres boot module provides all store bindings without eager I/O
  The Postgres boot module validates connection parameters purely, provides all
  upstream domain store bindings, and exposes an in-memory ProofFs double.

  Scenario: Registration defers proof directory checks until factory creation
    Given the Postgres boot module can validate paths without connecting or touching disk
    When Postgres is staged with a nonexistent proof directory
    Then staging succeeds while proof filesystem creation reports a construction error

  Scenario: Component registration serves proof reads and writes in memory
    Given the Postgres boot module can wire an in-memory proof filesystem double
    When Postgres is registered with a memory proof double and writes then reads a proof
    Then the exact proof bytes are returned
