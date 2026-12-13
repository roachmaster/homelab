Feature: Declarative request contract validation
  A generic validator loads and lints versioned YAML declarations and uses the
  resulting contract to validate request metadata and payload data. These
  scenarios use small test contracts independent of any Forge service.

  Scenario: A valid definition accepts a conforming request
    Given the validator can load a YAML declaration with required fields and value constraints
    When it lints the definition and validates a conforming request
    Then the request is accepted and no violations are reported

  Scenario: Malformed YAML fails lint
    Given the validator can report errors in contract source files
    When it loads a declaration with invalid YAML syntax
    Then lint fails with the source location and no contract is available for validation

  Scenario: A duplicate field definition fails lint
    Given the validator can load a declaration with explicit field definitions
    When it lints a declaration with the same field key defined twice
    Then lint reports the duplicate key and publishes no usable contract

  Scenario: An unsupported rule fails lint
    Given the validator can check the rules in a declaration
    When it lints a definition containing an unknown rule
    Then lint identifies the unsupported rule and publishes no usable contract

  Scenario: A missing field has a structural diagnostic
    Given the validator can validate a request against a linted contract with a required field
    When the request omits that field
    Then validation reports a missing-field violation at the declared field path

  Scenario: A wrong field type has a structural diagnostic
    Given the validator can validate a request against a linted contract with a numeric field
    When the request supplies text at that field path
    Then validation reports a type violation with the expected and actual types

  Scenario: A well-typed value can fail a declared quality rule
    Given the validator can validate a request against a linted contract with a numeric upper bound
    When the request supplies an integer greater than the bound
    Then validation reports the violated bound and its field path

  Scenario: Validation does not fall back to a different contract version
    Given the validator can resolve a contract by its declared identifier and version
    When it receives a request for an undeclared version of a known contract
    Then validation reports that the requested version is unsupported
