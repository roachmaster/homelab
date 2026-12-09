Feature: Thin Mac node executes Google Drive git-bundle egress tasks

  Scenario: Assembly freezes only when both process and rooted filesystem bindings exist
    Given composition can stage Mac node configuration without side effects
    When bootstrap freezes Mac node registration without a filesystem client
    Then registry freeze fails with a missing filesystem requirement

  Scenario: Assigned Mac egress pod publishes verified bundles and mappings atomically
    Given the Mac node server can claim its tainted node and rooted Drive outbox
    And each configured repository needs an explicit Mac-local SSH deploy key
    When an assigned Mac egress pod runs alongside a foreign Linux pod
    Then the node advertises Ready with Google Drive egress labels and lease renewal
    And verified bundles and mappings appear in the outbox while the foreign pod stays untouched

  Scenario: Forced bundle verification failure deletes staged bytes and preserves the outbox
    Given the Mac node server can protect an existing Drive outbox baseline
    When bundle verification fails during an assigned Mac egress pod run
    Then the staged bundle is deleted and the existing outbox stays byte-identical
    And the pod status transitions to Failed with the verification error reason

  Scenario: Server restart recovers Ready lease state and fails interrupted in-flight pods honestly
    Given the Mac node server can recover after a lease lapse and mid-flight crash
    When the server restarts with an orphaned staging artifact and a Running pod
    Then the node returns to Ready and the interrupted pod is marked Failed

  Scenario: Scoped Mac node identity refuses mutations targeting other cluster nodes
    Given the Mac node credential can act only on its own node and egress namespace
    When a status patch targets a pod assigned to mission-control
    Then the Kubernetes port rejects the cross-node status mutation
