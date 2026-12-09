Feature: Bounded Cargo target cache reaping across persistent workspace volumes

  Scenario: Reaping redundant peer targets and stale coverage scratch directories
    Given a persistent workspace volume can accumulate redundant peer targets and stale coverage directories
    When the target reaper enforces cleanup with a canonical shared target
    Then redundant peer targets and stale coverage directories disappear while the canonical cache remains intact

  Scenario: Protecting tracked source modules and active builds within the grace window
    Given a Rust checkout may contain a tracked target source module alongside an active build
    When the target reaper scans the checkout during active compilation
    Then both the source module and the active build tree stay untouched with recorded skip reasons

  Scenario: Sweeping fat linked test executables and incremental caches before library artifacts
    Given a shared target cache needs periodic pruning of linked test binaries and incremental sessions
    When the target reaper prunes expired test executables and incremental caches
    Then fat test executables and incremental directories vanish while compiled library rlibs survive

  Scenario: Enforcing high-water and low-water byte ceilings deterministically
    Given a quiescent shared target cache can exceed its configured byte ceiling
    When the target reaper enforces the high-water byte budget
    Then oldest build artifacts evict down to the low-water mark while preserving warm core artifacts

  Scenario: Dry-run auditing reports planned reclamation without mutating the volume
    Given an operator may audit reclaimable Cargo cache bytes before enabling enforcement
    When the target reaper evaluates the workspace in dry-run mode
    Then the report totals every reclaimable byte while leaving all files on disk
