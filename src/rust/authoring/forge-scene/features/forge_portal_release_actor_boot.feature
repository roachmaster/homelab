# Portal release actor boot module registration and FakeSystem/MemoryProbe doubles.
# Bindings: infrastructure/forge-host/src/portal_release_actor/tests/bdd_boot.rs.

Feature: Portal release actor boot module enforces facade process ordering and doubles
  The portal release actor boot module validates release roots purely, enforces
  forge.clients.process at facade freeze, and executes system and probe calls in memory.

  Scenario: Freezing facade release actor without process client binding fails
    Given the release actor facade boot group needs the process client binding
    When the facade release actor is staged alone and frozen
    Then freeze fails because the process client binding is absent

  Scenario: Component registration executes FakeSystem and MemoryProbe cleanly
    Given the release actor boot module can wire FakeSystem and MemoryProbe doubles
    When the release actor is registered with memory doubles and runs reload and health probe
    Then FakeSystem records the reload and MemoryProbe reports healthy status
