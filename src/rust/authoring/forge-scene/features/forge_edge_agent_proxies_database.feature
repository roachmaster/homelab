Feature: Agent proxies manage task leases in PostgreSQL
  Source = Agent proxy microservices
  Destination = Private PostgreSQL
  Direction = Unidirectional

  Proxies initiate claims, renewals, releases, and progress updates
  through the task store. PostgreSQL owns lease authority and retry state.

  Scenario: One eligible idle agent claims an available task
    Given the task store can grant a lease through an atomic claim
    When two eligible idle proxies try to claim the same task
    Then exactly one proxy receives authority to work on the task

  Scenario: Another idle agent can claim a released task
    Given a proxy can relinquish an active lease and retain its checkpoint
    When the owning proxy releases a task it cannot perform
    Then PostgreSQL records an eligible dispatch event for the original task ID
    And the durable checkpoint and retry history carry into the next attempt

  Scenario: An expired owner loses write authority
    Given the task store can validate the active lease for a state update
    When a former owner submits a progress update after reassignment
    Then PostgreSQL rejects the stale update and retains the current assignment
