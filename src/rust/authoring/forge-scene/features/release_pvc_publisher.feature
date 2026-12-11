Feature: Global release PVC publication

  Scenario: A corrupt read-back preserves the selected bundle
    Given the release publisher can select a verified bundle on both claims
    When a newer web artifact fails digest verification
    Then readers retain the previous bundle and no newer announcement is accepted

  Scenario: A verified bundle is visible when its announcement arrives
    Given the release publisher can select a verified bundle on both claims
    When all artifacts of a newer release pass verification
    Then the announcement identifies the complete bundle visible on both claims

  Scenario: A lost acceptance response can be replayed
    Given the release publisher can select a verified bundle on both claims
    When the durable acceptance response for a newer release is lost and publication retries
    Then one broker event identifies the selected release
