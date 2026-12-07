Feature: Forge promotes a verified main release to a declared K3s role
  This acceptance specification describes deployment from the release branch
  to a running K3s release. Release eligibility and deployment success
  are separate outcomes.

  Scenario: A verified main artifact runs in the role selected by YAML
    Given Forge can stage the binary selected by the release-ready event from the global PVC onto the role's own PVC
    And the released source needs a passing main receipt
    And Forge can render the Helm chart from Git-tracked YAML that identifies the staged release
    When Forge applies the rendered declaration and the shared base image starts the executable selected by FORGE_ROLE
    Then the pod verifies the pinned local artifact and becomes ready
    And the declared role's health checks pass
    And Forge records a successful deployment identifying the release, role, and Helm revision

  Scenario: Stale release evidence is reconciled automatically
    Given Forge can refresh main verification evidence and restage the artifact for the intended release
    When promotion finds stale evidence or an unusable staged artifact
    Then Forge records the discrepancy and replaces the stale evidence or artifact under the same event
    And Helm apply starts only after Forge has a passing main result and an artifact that passes integrity verification

  Scenario: A failed main check prevents promotion
    Given Forge can see the verdict of each required main check
    When a required main check fails for the proposed release
    Then Forge records the failed check as the reason promotion was rejected
    And the release branch remains unchanged and no Helm apply is attempted

  Scenario: Exhausted staging recovery closes the promotion attempt
    Given artifact staging recovery needs a bounded retry budget
    When Forge exhausts that budget without a usable artifact
    Then Forge records the staging failure in the dead-letter queue for retry evaluation before any cluster mutation
    And the next queued deployment can proceed without operator input

  Scenario: An invalid YAML declaration fails preflight
    Given Forge can render and dry-run a role declaration before applying it to K3s
    When the declaration omits a required value, selects an unsupported role, or fails dry-run
    Then Forge records the validation or preflight error
    And no live upgrade is submitted

  Scenario: An accepted apply can still fail deployment
    Given Forge can observe readiness and health while an upgrade leaves the previous instances serving
    When the pod fails its artifact check, fails to become ready by the rollout deadline, or fails a required service health check
    Then Forge reports deployment failure with the failing check and attempted release identity
    And the failed instances receive no service traffic while the last healthy instances continue serving
    And the previously confirmed release remains the last recorded successful deployment

  Scenario: A failed in-place activation restores the last healthy service version
    Given a service needs an in-place restart and its declared rollout can still run the previous version against the current data and dependencies
    When the new version fails its activation checks after the old process has stopped
    Then Forge restarts the previous artifact from the service PVC and confirms its health with the current data
    And the attempted release remains recorded as a failed deployment

  Scenario: Dependent services activate only in a compatible order
    Given Forge can evaluate the declared rollout order against the versions currently serving
    When multiple roles stage a new release but a role's activation would break a dependency or an existing client
    Then the role keeps its healthy version serving while it waits for the compatible transition
    And Forge activates the new version only when the declared prerequisites are healthy
    And a transition with no compatible path fails deployment before replacing any affected healthy instance
