Feature: An agent proxy owns feature work for one assigned agent
  Each agent has a K3s proxy microservice running a released Forge binary.
  The proxy consumes task notifications from NATS JetStream, claims the
  task in PostgreSQL, and manages the agent's persistent workspace and
  feature-branch CI.

  Scenario: A declaration starts one logical proxy for an agent
    Given Forge can deploy a role from Git-tracked YAML using the shared base image
    When the declaration selects FORGE_ROLE=agent-proxy and supplies the agent identity
    Then the proxy runs the selected Forge release with that agent's identity and assigned feature branch
    And competing instances cannot both hold write authority for the same agent

  Scenario: The proxy claims work its agent is eligible to perform
    Given a proxy can use an authenticated PostgreSQL connection scoped to its agent's work
    When JetStream delivers a notification for released work that this agent is eligible to perform
    Then the idle proxy can acquire a lease on the eligible event
    And its credentials cannot modify events leased to another agent

  Scenario: The proxy prepares the agent's persistent workspace before work begins
    Given the proxy can reconcile the agent's dedicated volume claim from its declaration
    When assigned work arrives and the claim is missing or already exists
    Then the proxy creates the missing claim or reuses the existing one
    And the worker starts only after its claim is usable for the assigned branch checkout and compiled binary cache
    And the proxy cannot alter another agent's claim

  Scenario: Replacement pods resume feature work without losing the workspace
    Given the proxy can record work ownership and progress durably in PostgreSQL
    When its pod is replaced while the agent still owns the event
    Then the replacement resumes or reconciles the unfinished attempt using the same claim
    And redelivery of the event does not start a second build or publish a duplicate result

  Scenario: The proxy runs the feature CI gate and hands off a passing candidate
    Given the proxy can run Forge's branch checks using the agent's persistent workspace
    When the reviewed candidate completes branch verification with zero required failures and more than 85 percent line coverage
    Then the proxy records the branch verdict and evidence on the work event
    And the candidate is handed to the reviewed merge workflow
    And a confirmed merge schedules main verification separately

  Scenario: A failed feature check remains visible and can be repaired
    Given the proxy can record a failed branch verdict and schedule eligible repair work
    When a required check fails or coverage fails to clear the threshold
    Then the proxy records the failed gate and keeps the candidate out of the merge workflow
    And a repair attempt uses the current owner's assigned branch and persistent workspace
    And exhausted recovery records the attempt in the dead-letter queue for retry evaluation and frees the active slot
