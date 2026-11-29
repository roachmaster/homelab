Feature: Native worker execution lifecycle
  A task admitted through the work service is claimed by a native coding
  worker over the shared store, checkpointed before execution, published as
  awaiting review with a verified stop proof, and reconciled without leaking
  its workspace lease.

  Scenario: An admitted task runs through the native worker to awaiting review
    Given a native coding worker can claim tasks admitted to the shared store
    And the scripted coding runner can return a completed plan reply
    When a plan task is submitted through the work service
    And the native coding worker runs one poll cycle
    Then the task reaches awaiting review with a verified result manifest
    And the ordered event stream records queued started checkpoint and awaiting review under one correlation id
    And the workspace lease is released cleanly with a reconciliation receipt at the current revision
