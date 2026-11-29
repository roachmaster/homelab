Feature: Decorated git client and hardened guards enforce universal process boundaries
  Composition decorates one bounded process client into a hardened git client,
  and repository guards fail loudly when pointed at an empty workspace root.

  Scenario: A decorated git client applies isolated environment and bounded timeout
    Given the process boot module can stage a memory process double for the git client
    When the git client reads a repository archive at a fixed revision
    Then the recorded request pins git with cleared config variables and a bounded timeout
    And the returned archive payload matches the scripted bytes

  Scenario: A process guard fails loudly when pointed at an empty directory
    Given the repository guard can scan an empty workspace directory
    When the process exec guard inspects that directory
    Then the guard rejects the vacuous scan with a clear error message
