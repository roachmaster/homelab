# CI verifier boot module registration and process/stage/fs doubles.
# Bindings: control-plane/forge-ci/src/verifier/tests/bdd_boot.rs.

Feature: CI verifier boot module wires process, stage, and filesystem doubles
  The CI verifier boot module validates configuration purely, defers directory
  checks until factory creation, and executes over in-memory doubles.

  Scenario: Registration defers work directory checks until factory creation
    Given the CI verifier boot module can validate paths without touching disk
    When the verifier is staged with a nonexistent work root
    Then staging succeeds while filesystem factory creation reports a construction error

  Scenario: Component registration drives process, stage, and filesystem doubles
    Given the CI verifier boot module can wire process, stage, and filesystem doubles
    When the verifier is registered with memory doubles and runs a process, stage, and file check
    Then all three doubles return the expected in-memory outcomes
