Feature: The task event stream and agent proxies exchange work and lease updates
  Source = Task event stream
  Destination = Agent proxy microservices
  Direction = Bidirectional

  The stream supplies eligible work to proxies. Proxies submit claims,
  renewals, progress, and releases to the stream.

  Scenario: One eligible idle agent claims an available event
    Given the stream can offer eligible work and proxies can claim it with a lease
    When two idle eligible proxies try to claim the same event
    Then exactly one proxy receives authority to work on that task

  Scenario: Another idle agent claims work released by its previous owner
    Given a proxy can relinquish an active lease and retain its checkpoint
    When the owning proxy releases a task it cannot perform
    Then a different eligible idle proxy can claim the original task ID
    And the durable checkpoint and retry history carry into the next attempt

  Scenario: An expired owner loses write authority
    Given the task event stream can validate the active lease for a state update
    When a previous owner submits a progress update after reassignment
    Then the event stream rejects the stale update and retains the current assignment
