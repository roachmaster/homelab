Feature: Loopback CI verifier microservice replaces Jenkins safely
  The verifier microservice accepts authenticated loopback dispatches, validates real
  gate manifest SHA-256 digests, enforces a durable single-slot FIFO ledger across restarts,
  and fails closed whenever verifier exit status or cleanup confirmation is unhealthy.

  Scenario: Submitting an action validates the manifest SHA-256 and passes cleanly
    Given composition can wire the verifier supervisor over a passing memory process double
    When a caller submits an action over the loopback dispatch bridge with the real manifest digest
    Then the single execution slot completes the run with a passed verdict and matching digest
    And literal profile strings fail admission before touching the durable queue

  Scenario: Unconfirmed cleanup fails closed even when the verifier process exits zero
    Given composition needs to wire a verifier double whose receipt omits cleanup confirmation
    When the single-slot supervisor executes two submissions back to back
    Then an exit zero with unconfirmed cleanup records a failed verdict
    And a non-zero verifier process exit records its code as a failed run

  Scenario: Restarting mid-queue recovers interrupted work without reusing run numbers
    Given composition needs to persist two queued actions after marking run one running on disk
    When a fresh durable ledger starts from the persisted state directory
    Then recovery marks the interrupted active run failed while preserving pending queue order
    And the next run number advances monotonically without reusing prior numbers

  Scenario: Shadow verdict comparison highlights parity matches and divergences against Jenkins
    Given composition can record a completed verifier run against Jenkins shadow builds
    When callers report both a matching Jenkins success build and a diverging build result
    Then the matched comparison stays recorded alongside the original run summary
    And any Jenkins result or scope difference captures an explicit divergence list

  Scenario: Publisher dispatches a branch verification through the loopback service and carries run identity
    Given composition can wire the publication Jenkins port to a live loopback verifier service
    When the publisher submits and polls a branch scope build through the client port
    Then lifecycle event tracking records queue and build completion against the run number

  Scenario: Publisher main build fails closed when the verifier receipt is missing
    Given composition needs to leave the main verifier receipt absent when the script exits zero
    When the publisher submits and polls the main build against the verifier service
    Then the port reports a failed build result without accepting an unreceipted pass
