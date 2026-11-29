# Doc-tools boot module normalization and FS/process memory doubles.
# Bindings: forge-doc-tools/tests/bdd_boot.rs.

Feature: Doc-tools boot module wires FS, process, and service factories cleanly
  The doc-tools boot module defers repository directory checks until factory
  creation and executes document operations over in-memory doubles.

  Scenario: Registration defers repository directory checks until factory creation
    Given the doc-tools boot module can validate paths without touching disk
    When doc-tools is staged with a nonexistent repository directory
    Then staging succeeds while filesystem factory creation reports a construction error

  Scenario: Component registration serves seeded documents and process output in memory
    Given the doc-tools boot module can wire FS and process doubles
    When doc-tools is registered with memory doubles and reads a diagram and tool output
    Then the diagram bytes and renderer output are returned
