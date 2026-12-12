# Publication boot module registration, 2-stage Recipe::bind, and in-memory doubles:
# boot::register validates pure Config, declares process_exec/store/jenkins requires,
# performs zero I/O before create, and binds upstream IoClient handles after freeze.
# Bindings: tests/bdd_forge_work_publication.rs.

Feature: Publication boot module and process-backed ports honor contracts
  The publication boot module stages pure configuration and recipes in a
  PreparedGroup, enforces upstream requirements at freeze, and surfaces
  bounded observer, filesystem, delivery, merge, and parser outcomes cleanly.

  Scenario: Freezing publication without required upstream bindings fails
    Given the publication boot group needs its upstream bindings
    When publication is staged alone and frozen
    Then freeze fails because an upstream binding is missing

  Scenario: Staging after upstream doubles freezes and refuses duplicates
    Given the publication boot group can register alongside upstream memory doubles
    When both groups are staged and publication is submitted a second time
    Then the duplicate is refused and the frozen factories construct cleanly

  Scenario: Registration performs zero filesystem I/O until factory creation
    Given the publication boot module can validate paths without touching disk
    When publication is staged with a nonexistent absolute state directory
    Then staging succeeds while filesystem factory creation reports a construction error

  Scenario: Merge executor returns stdout on zero exit
    Given the merge command executor can run over an injected process port
    When the merge executor runs a command that exits with zero status
    Then the merge executor returns the captured stdout payload

  Scenario: Merge executor translates a time-bound failure
    Given the merge command executor can run over an injected process port
    When the executor reports a time-bound protocol error
    Then the merge executor reports an unavailable command

  Scenario: Merge executor rejects an empty argument list
    Given the merge command executor can run over an injected process port
    When the merge executor is given an empty argument list
    Then the merge executor refuses the command with zero executor calls

  Scenario: Verifier AST parsing preserves structure and reports invalid syntax
    Given the historical verifier factory can parse policy source
    When the historical policy parser reads valid source and then encounters invalid syntax
    Then the first call yields the parsed module and the second returns the parser error

  Scenario: Trusted merge refuses verification receipts without confirmed cleanup
    Given the trusted delivery merge port can read the current main head
    When merge is attempted with verification missing cleanup confirmation
    Then the merge port refuses the verification with zero pushes

  Scenario: Default GitHub checks select browser harness while legacy Jenkins keeps real browser
    Given the publication config parser can build default hosted check plans
    When a GitHub publication config and a legacy Jenkins config omit explicit hosted checks
    Then GitHub expects browser-harness while legacy Jenkins retains real-browser
