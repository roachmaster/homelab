Feature: K3s pod supervisor verifies container termination and fences wedged nodes
  In Kubernetes deployments, task cancellation, deadline stops, and PVC
  reassignment require verified Pod termination by UID rather than host
  systemd cgroups, with a bounded escape hatch when a node goes dark.

  Scenario: A succeeded or failed Pod with zero running containers proves stopped
    Given the K3s supervisor can inspect Pod phase, container statuses, and UID over the Kubernetes API
    When the tracked task Job reports phase Failed or Succeeded with all containers terminated for the matching UID
    Then the stop proof confirms the attempt has stopped and allows reconciliation receipt creation

  Scenario: A terminating Pod with a live container prevents a stop proof
    Given the K3s supervisor can observe deletion timestamps alongside running container states
    When a Pod has been asked to delete while its worker container is still running
    Then the stop proof reports the attempt is still active and withholds PVC reassignment

  Scenario: A Pod UID mismatch refuses to certify stop proof for an older attempt
    Given the K3s supervisor can bind each attempt lease to the exact launched Pod UID
    When Kubernetes reports a stopped Pod carrying a different UID under the same Job name
    Then the supervisor rejects the mismatched evidence and keeps the prior lease fenced

  Scenario: Active cancellation deletes the Job and waits for confirmed Pod termination
    Given the K3s supervisor can issue foreground deletion for a leased task Job
    When an owner cancellation arrives for a running K3s attempt
    Then deletion precedes stop-proof verification and the PVC lease releases only after container exit is confirmed

  Scenario: Prolonged unknown Pod state on an unreachable node triggers bounded operator escalation
    Given the K3s supervisor can enforce a maximum unknown-termination observation window
    When a node partition leaves an expired writer Pod's status unknown past the observation deadline
    Then Forge keeps write authority fenced to prevent split-brain corruption
    And Forge emits a single stall alert and dead-letter diagnostic so the branch cannot starve silently

  Scenario: Confirmed Pod OOMKill cleans up stale workspace locks on the next lease
    Given the K3s supervisor can detect container termination reason OOMKilled for a prior Pod UID
    When the replacement attempt acquires the PVC after OOMKill termination is confirmed
    Then stale Git lockfiles left by the killed container are removed safely before checkout work begins
