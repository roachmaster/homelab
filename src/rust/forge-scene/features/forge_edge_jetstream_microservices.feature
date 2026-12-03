Feature: NATS JetStream delivers release announcements to Forge microservices
  Source = NATS JetStream
  Destination = Forge microservices
  Direction = Bidirectional

  Each independently staged service has a durable release consumer. It
  receives announcements and acknowledges its own staging disposition.

  Scenario: Acknowledgment by one service preserves delivery to the others
    Given Forge can give each intended service an independent durable release consumer
    When one service stages a release and another is offline
    Then the other service can receive the release-ready event when its consumer resumes

  Scenario: A missed announcement reconciles to the current published release
    Given a service can discover the current published version for its role
    When it returns after the retained release notifications have expired
    Then the service stages any newer published artifact for its role

  Scenario: Repeated delivery preserves the service's active version
    Given a service can recognize an already staged or superseded release version
    When JetStream redelivers an older or already applied announcement
    Then the service acknowledges the recorded disposition and keeps serving the current version
