Feature: Boot-selected client facades isolate callers from underlying cores
  Services acquire dyn-compatible domain clients from one injected facade provider
  while composition decides whether each client runs over production, memory, or spy cores.

  Scenario: A service uses GitOps over a memory double without knowing the core type
    Given composition can wire a facade provider backed by a memory process double
    When a downstream service acquires the git client to resolve a repository revision
    Then the service sees the expected revision output
    And the recorded request pins hardened git hygiene without leaking the core type

  Scenario: A spy core records process invocations transparently for the caller
    Given composition can attach a spy core around a memory process double
    When the downstream service executes a fluent process call
    Then the service observes the unchanged exit code and stdout
    And the spy recorder preserves sequence number, request payload, and completion status

  Scenario: Omitting a required client fails startup freeze instead of first runtime use
    Given composition needs to stage a facade configuration that omits the git client
    When a service requiring the git binding registers and freezes the startup registry
    Then registration freeze rejects the graph before runtime creation with a missing requirement error

  Scenario: A service uses FsOps over a spy-wrapped memory double without touching disk
    Given composition can attach a spy core around a memory filesystem double
    When the downstream service reads and writes a configuration file through the facade filesystem client
    Then the downstream service sees the updated file contents in memory
    And the filesystem spy recorder preserves the recorded read and write entries

  Scenario: A service streams process output over a spy-wrapped memory session double
    Given composition can attach a spy core around a memory streaming process double
    When the downstream service spawns a streaming step and exchanges standard streams
    Then the downstream service receives the streamed stdout chunk and exit status
    And the session spy recorder captures the streaming spawn call
