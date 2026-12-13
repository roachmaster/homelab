Feature: Forge Portal Gateway and Source Agent source-read request contract
  The proposed ide.source@1 YAML contract describes the outbound request
  metadata and encoded body. The Gateway driver calls the production request
  manager's typed API. The test injects an in-memory transport IoClient into
  the manager and the real Forge Source Agent input controller into that
  transport. The manager builds the request and the outbound adapter encodes
  and validates it. The transport records the handoff, invokes the controller
  directly with the metadata and body, and returns its result over the same
  in-process call. The request uses no HTTP, mTLS, or sockets. Inbound rejection
  scenarios vary one part of a known-good request at the controller input.

  Scenario: The service adapters use the same linted declaration
    Given both adapters can load the versioned ide.source YAML declaration from disk
    When their contract configuration is prepared
    Then both adapters report the same contract identity and content digest

  Scenario: The source declaration cannot reference an undefined payload field
    Given the contract linter can inspect the ide.source version 1 declaration on disk
    When its digest length rule refers to an undefined payload field
    Then lint identifies the unresolved field reference and neither adapter can activate the declaration

  Scenario: The request manager gets the result from the Source Agent in process
    Given the Gateway request manager can open an accepted inspection entry using the injected in-memory transport
    And the injected Source Agent input controller can read that entry from a virtual disk
    And both adapters can validate against the linted ide.source version 1 declaration
    When the Gateway driver calls the request manager's typed source-read API
    Then the outbound validator accepts the request and the transport records one controller invocation
    And the inbound validator accepts it and the decoded command preserves the destination, version, target, request identity, deadline, alias, path, and digest
    And the driver receives the Source Agent's actual source result for the seeded bytes

  Scenario: Producer drift is rejected before handoff
    Given the outbound validator can check the encoded source request before the transport handoff
    When the encoded request leaves out the required sha256 field
    Then the Gateway reports the missing field and the transport records zero controller invocations

  Scenario: Consumer rejects a missing required payload field
    Given the Source Agent can validate a request with valid source metadata
    When the encoded source body does not contain an alias
    Then the controller reports the required field and the source handler records zero calls

  Scenario: Consumer rejects an unsupported contract version
    Given the Source Agent can accept requests under the linted ide.source version 1 declaration
    When a valid source body arrives with an unsupported version in the header
    Then the controller rejects the version and the source handler records zero calls

  Scenario: A source body must match the header destination
    Given the Source Agent can select the declared request contract using the header destination
    When a source body arrives under the project inspection destination
    Then the controller rejects the request and neither the inspection nor source handler is called

  Scenario: A digest must contain exactly 32 bytes
    Given the Source Agent can check the declared digest constraint for a source request
    When the request body supplies a digest consisting of 31 byte values
    Then the controller reports the digest length violation and the source handler records zero calls

  Scenario: A file path must contain at least one component
    Given the Source Agent can validate a source request with a correctly typed path field
    When the request body supplies an empty path list
    Then the controller reports an invalid selection and the source handler records zero calls

  Scenario: A tagged path component must be a single file or directory name
    Given the Source Agent can validate the values carried by tagged path components
    When the source body contains a UTF-8 component with a path separator
    Then the controller reports the invalid path component and the source handler records zero calls
