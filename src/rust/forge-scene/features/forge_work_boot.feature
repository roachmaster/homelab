# Work boot module registration, 2-stage Recipe::bind, and Bridge separation.
# Bindings: forge-work/tests/bdd_boot.rs.

Feature: Work boot module stages catalog and service recipes cleanly
  The work boot module validates project catalogs without I/O, requires upstream
  store and external bindings at freeze, and keeps Bridge route mounting separate.

  Scenario: Freezing work without store and external bindings fails
    Given the work boot group needs upstream store and external bindings
    When work is staged alone and frozen
    Then freeze fails because upstream bindings are absent

  Scenario: Staging after memory doubles freezes and serves catalog and store requests
    Given the work boot group can bind upstream memory doubles after freeze
    When work is staged after memory doubles and its factories are acquired
    Then the catalog resolves the project and the store returns the seeded task

  Scenario: Registration defers store readiness checks until factory creation
    Given the work boot module can validate configuration without touching upstream clients
    When work is registered with a failing store double
    Then staging succeeds with zero calls while creation reports a construction error
