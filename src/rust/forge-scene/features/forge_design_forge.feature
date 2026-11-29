Feature: Design forge assembles packets and enforces model safety policy

  Scenario: Registration rejects invalid configuration without I/O
    Given the design forge registrar can validate configuration before startup
    When an invalid API URL is staged for registration
    Then registration fails and zero ports are touched

  Scenario: Packet assembly includes target card and collaborator signatures only
    Given the design forge harness can read cards from a memory store
    When a packet is assembled for the "dog" target
    Then the packet lists house rules, glossary terms, and collaborator signatures

  Scenario: Hallucinated module triggers one memory clear and retry
    Given the design forge harness can intercept invented crate imports
    When generation first returns an invented module and then valid code
    Then the slot is erased once and the retried source file is saved

  Scenario: Repeated failure after retry blocks the target cleanly
    Given the design forge harness can stop retrying after one clear
    When generation hits a timeout twice in a row
    Then a blocked NEED marker is recorded and no source file is written

  Scenario: Repair round expands output budget and omits collaborators
    Given the design forge harness can run a single lean repair round
    When a broken target file is repaired with compiler diagnostics
    Then the repaired file is written with a lean packet and raised token cap
