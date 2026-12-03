Feature: Forge plans and installs PostgreSQL through Helm
  Scenario: A plan pins the selected chart and publishes reviewable inputs
    Given Forge can plan PostgreSQL against a private staging workspace
    When the operator requests a PostgreSQL plan
    Then Forge searches for the chart, downloads the selected version, inspects it, and renders the values in order
    And the published values and chart lock describe the PostgreSQL release
    And the reviewable manifest includes the workload and omits generated credentials
    And Forge removes the staging workspace

  Scenario: A new plan preserves operator values
    Given Forge can reuse an existing PostgreSQL values declaration
    When the operator requests a PostgreSQL plan
    Then the operator values remain byte for byte and appear in the render request
    And Forge removes the staging workspace

  Scenario: A reviewed chart installed from cache runs preflight before apply
    Given Forge can install a PostgreSQL release from reviewed artifacts
    When the operator installs the cached chart
    Then Forge uses the staged values for server preflight before live apply
    And Forge removes the staging workspace

  Scenario: A cache miss fetches the reviewed chart version
    Given Forge can install a PostgreSQL release from reviewed artifacts
    When the operator installs after the archive cache is removed
    Then Forge fetches the locked version before running preflight and applying the release
    And Forge removes the staging workspace

  Scenario: Values drift stops installation
    Given Forge can install a PostgreSQL release from reviewed artifacts
    When the operator installs after "data.yaml" changes
    Then Forge reports a lock mismatch for "data.yaml" before invoking Helm
    And Forge removes the staging workspace

  Scenario: Manifest drift stops installation
    Given Forge can install a PostgreSQL release from reviewed artifacts
    When the operator installs after "rendered.yaml" changes
    Then Forge reports a lock mismatch for "rendered.yaml" before invoking Helm
    And Forge removes the staging workspace

  Scenario: A modified cached download stops installation
    Given Forge can install a PostgreSQL release from reviewed artifacts
    When the operator installs after "postgres-0.22.1.tgz" changes
    Then Forge reports a lock mismatch for "chart archive" before invoking Helm
    And Forge removes the staging workspace

  Scenario: Failed server preflight prevents an apply
    Given Forge can install a PostgreSQL release from reviewed artifacts
    When the server rejects PostgreSQL preflight
    Then Forge reports the preflight error without a live apply
    And Forge removes the staging workspace
