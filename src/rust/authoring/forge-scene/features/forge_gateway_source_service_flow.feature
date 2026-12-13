Feature: Gateway and Source Agent inspect a project and open selected source
  This service-to-service scenario builds on the one-request source contract
  smoke scenario. The Gateway input driver invokes the Gateway's typed
  controller API. The request manager uses the injected in-memory transport
  from the contract test. The Source Agent driver exposes the real input
  controller to that transport and injects a virtual disk IoClient into the
  agent's project tasks. The virtual disk represents the filesystem behind
  the project PVC. The agent produces the report and file contents in process.
  Inspection and open exercise the same Gateway to Source Agent edge.

  Scenario: An inspection from Source Agent authorizes the selected file read
    Given the Gateway input driver can act in an admitted Workbench session for a granted project
    And the Source Agent can inspect that project on a virtual disk seeded with two files of distinct contents
    When the Gateway input driver inspects the granted project
    And the driver opens the selected file using the returned report token and entry identifier
    Then the caller receives an accepted inspection report listing both seeded files
    And the returned document contains exactly the selected file's seeded bytes and digest
    And the in-memory transport records one inspection followed by one source-read request for the inspected project
    And the recorded source-read request carries the selected entry's path and the digest from the inspection
    And the virtual disk records one bounded read of only the selected file during the open step
