Feature: The global release PVC distributes versioned artifacts to service PVCs
  Forge builds the deployable artifacts after the release branch advances.
  The global PVC holds the published versions. Each microservice runs from
  its own PVC. The outbox relay publishes release-ready events to JetStream
  for the services' independent consumers.

  Scenario: A release branch update builds and publishes a complete release
    Given Forge can reproduce the smoke-tested bundle from the promoted source and recorded build inputs
    When the release branch update is confirmed
    Then Forge confirms the rebuilt binaries and companion assets match the smoke-tested bundle
    And Forge publishes the complete bundle and its manifest in a versioned location on the global release PVC
    And Forge records the published version and emits a durable release-ready event only after the bundle can be read
    And the event identifies the release version and the artifacts available to each role

  Scenario: A build that differs from the smoke-tested bundle stays out of distribution
    Given Forge can compare the release build output with the manifest retained by main verification
    When the rebuilt bundle contains different executable or asset content
    Then Forge records the differing artifacts and retries publication under the same release event
    And the mismatched bundle is never advertised as ready
    And exhausted retries dead-letter the publication while the last ready bundle remains available

  Scenario: An interrupted publish does not advertise partial files
    Given Forge can reconcile a release publication with the bundle and its durable event record
    When the publisher stops before the bundle is complete or after publishing it but before recording the event
    Then incomplete files remain unavailable to consumers
    And recovery resumes publication or emits the missing event for the completed bundle
    And versions offered for rollout have one logical release-ready event each

  Scenario: A microservice copies its role's artifacts onto its own PVC
    Given the shared base image can select the service role and read the global release PVC
    When the service receives the release-ready event for that role
    Then the service copies the declared bundle into a versioned location on its own PVC and verifies it against the artifact manifest
    And the service activates the local copy only after staging succeeds
    And the service reports its running version after readiness and service health checks pass

  Scenario: A late build cannot move the ready version backward
    Given Forge can order complete bundles by their release branch promotions
    When the build for an earlier promotion finishes after a later release is ready
    Then Forge retains the earlier build result for inspection and leaves discovery on the later bundle
    And the late publication creates no rollout to the older version

  Scenario: An older staged bundle cannot replace a newer active version
    Given Forge can track the staged and active versions of a service
    When a delayed rollout is ready to activate after the service has already activated a newer release
    Then Forge settles the older rollout as superseded and keeps the newer version active

  Scenario: A service can discover the latest ready version after reconnecting
    Given Forge can record which release is ready for each declared service role
    When a new or returning pod starts after a release-ready event was sent
    Then the pod discovers the current published version for its role and stages it if needed
    And duplicate or older release events do not cause a second rollout or replace a newer running version

  Scenario: A failed local copy leaves the last healthy version available
    Given the service can stage a new release separately from its current version
    When the shared artifact is temporarily unavailable or the local copy fails verification
    Then Forge records the failed staging attempt and the last healthy local version stays available
    And retry or dead-letter handling applies to that service's rollout without preventing other services from staging their copies

  Scenario: A completed bundle survives a publisher interruption before announcement
    Given Forge can inspect the manifest and artifacts that were durably staged on the global claim
    When the publisher stops after making the bundle readable but before recording the ready event
    Then a replacement validates the complete bundle and records one pending release announcement
    And an incomplete or modified bundle cannot be advertised as ready

  Scenario: Across namespaces a service reads published bytes and writes only its own claim
    Given Forge can grant each service identity the storage access required for its declared role
    When services in different namespaces stage the same release
    Then each service can read the published bundle and write its own staged artifacts
    And attempts to overwrite the shared bundle or another service's claim are refused

  Scenario: An unavailable global claim does not interrupt serving
    Given a service can start from its last verified local artifact while the shared release is unavailable
    When the service receives a newer release announcement and the global claim cannot be read
    Then the service keeps its previous artifact serving and records a retryable staging failure
    And recovery uses the current ready release before attempting another activation

  Scenario: Two services settle a shared release independently across replay
    Given Forge can promote one passing main candidate and publish one complete global bundle
    And two services can independently resume delivery of that release from JetStream
    When the first service verifies its copy and becomes healthy while the second service's copy fails
    And JetStream later redelivers the same release to both consumers
    Then the first service keeps its new version active and reports one successful activation
    And the second service still serves its previous version until its own verified staging and readiness succeed
    And the retried delivery reuses the published bundle and never rolls back the healthy service
