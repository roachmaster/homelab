Feature: Forge Portal requests source inspection over mutual TLS
  Source = Forge Portal
  Destination = Source inspection agent
  Direction = Unidirectional

  The portal initiates source reads using its service identity. The agent
  returns inspection results for the configured project snapshot.

  Scenario: An admitted portal session can inspect the configured project
    Given the portal can authenticate to the source inspection agent with mutual TLS
    When a user opens a file in the granted project
    Then the portal displays the file from the selected source snapshot

  Scenario: The agent refuses access outside its grants
    Given the agent can check the portal certificate and project grant
    When the peer identity is invalid or the request names an ungranted project
    Then inspection is denied before a file is read
