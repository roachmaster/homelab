Feature: Per-service owned PVC staging and restart request emission

  Scenario: Verified global release stages into owned versions, rotates symlinks, and emits a restart request
    Given the service stager can stage verified global releases onto its owned claim
    When a newer release announcement arrives on the durable release stream
    Then the owned claim holds the verified version with previous and latest rotated before one orchestrator restart event is emitted and acknowledged

  Scenario: Tampered global artifact is refused without mutating owned release versions or selectors
    Given the service stager can stage verified global releases onto its owned claim
    When a newer global release artifact has been tampered with before staging
    Then the owned release versions and selectors stay unchanged with no restart event and the broker delivery remains unacknowledged

  Scenario: Cross-node Mac mini streams verified chunks and stages onto owned storage
    Given a cross-node service stager can stream verified artifact chunks from the front-door fetch service
    When the cross-node stager consumes a newer release announcement over chunked fetch
    Then the owned claim points latest at the verified streamed version and records one orchestrator restart event

  Scenario: Lost restart request confirmation replays idempotently without duplicating orchestrator events
    Given the service stager can stage verified global releases onto its owned claim
    When the durable restart confirmation response is lost and the release delivery is redelivered
    Then one orchestrator restart event exists for the rotated version and the redelivery is acknowledged
