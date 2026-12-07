# Repo-tools boot module normalization and FS/process/QA memory doubles.
# Bindings: authoring/forge-scene/tests/bdd_forge_repo_boot.rs.

Feature: Repo-tools boot module wires FS, process, and QA driver doubles cleanly
  The repo-tools boot module defers repository directory checks until factory
  creation and executes repo guard and QA requests over in-memory doubles.

  Scenario: Registration defers repository directory checks until factory creation
    Given the repo-tools boot module can validate paths without touching disk
    When repo-tools is staged with a nonexistent repository root
    Then staging succeeds while filesystem factory creation reports a construction error

  Scenario: Component registration serves seeded files and QA driver outcomes in memory
    Given the repo-tools boot module can wire FS, process, and QA driver doubles
    When repo-tools is registered with memory doubles and reads a manifest and QA outcome
    Then the manifest bytes and passed QA status are returned
