# Design-forge boot module normalization and in-memory FS/LLM doubles.
# Bindings: forge-design-forge/tests/bdd_boot.rs.

Feature: Design-forge boot module wires FS, LLM, and service factories cleanly
  The design-forge boot module validates endpoints purely without I/O and
  serves filesystem and LLM completions over in-memory doubles.

  Scenario: Invalid endpoint configuration is rejected during registration
    Given the design-forge boot module can validate configuration without network I/O
    When design-forge is staged with a non-HTTP endpoint URL
    Then registration rejects the configuration before freeze

  Scenario: Component registration serves seeded files and LLM replies in memory
    Given the design-forge boot module can wire FS and LLM doubles
    When design-forge is registered with memory doubles and reads a card and completion
    Then the card text and completion reply are returned
