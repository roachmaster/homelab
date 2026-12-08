# Portal release actor boot module registration and FakeSystem/MemoryProbe doubles.
# Bindings: infrastructure/forge-host/src/portal_release_actor/tests/bdd_boot.rs.

Feature: Portal release actor boot module enforces Jenkins client ordering and doubles
  The portal release actor boot module validates release roots purely, enforces
  forge.jenkins.client at freeze, and executes system and probe calls in memory.

  Scenario: Freezing release actor without Jenkins client binding fails
    Given the release actor boot group needs the Jenkins client binding
    When the release actor is staged alone and frozen
    Then freeze fails because the Jenkins client binding is absent

  Scenario: Component registration executes FakeSystem and MemoryProbe cleanly
    Given the release actor boot module can wire FakeSystem and MemoryProbe doubles
    When the release actor is registered with memory doubles and runs reload and health probe
    Then FakeSystem records the reload and MemoryProbe reports healthy status
