Feature: Ported bounded process adapters execute over the universal memory double
  Ported bounded adapters translate domain requests into universal process
  policy data and execute through a boot-registered process client without
  spawning host binaries or auxiliary kill helpers.

  Scenario: Ported QA driver adapter records process group teardown policy and passes cleanly
    Given the process boot module can stage a memory process double for the ported QA driver
    And the memory double can return a clean exit status for the browser runner
    When the ported QA driver runs a bounded browser suite request
    Then the QA driver returns a passed outcome
    And the recorded process request carries bounded timeout and process group teardown data without spawning kill

  Scenario: Ported QA driver adapter maps bounded timeout cleanup status from the memory double
    Given the process boot module can stage a memory process double for the ported QA driver
    And the memory double can return confirmed and unconfirmed timeout cleanup results
    When the ported QA driver runs two timed out browser suite requests
    Then the first outcome reports driver deadline after confirmed group cleanup
    And the second outcome reports unconfirmed cleanup status with zero host binaries launched
