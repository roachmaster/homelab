# Guardian Slice 6: Defect DLQ ratchet, QuarantinePrecheck, and unclaimed-pool escalation.
# Bindings: authoring/forge-scene/tests/bdd_branch_guardian_slice6.rs.

Feature: Defect DLQ ratchet gates quarantined feature branches until Order 3 passes

  Scenario: Induced Order 3 defect is auto-claimed on the author branch and blocks main until Order 3 passes
    Given the branch guardians and defect queue can coordinate an Order 3 failure on rc
    When rc rejects a promoted commit and the author claims the defect and submits an unfixed repair
    And the author submits a passing Order 3 repair and the branch promotes through main, rc, and release
    Then main quarantines the unfixed repair in precheck without staging and re-emits the defect
    And main resolves the defect and release advances to the verified revision with a ready event

  Scenario: Spent repair budget escalates to the unclaimed pool for peer takeover
    Given the defect queue can lease an open Order 3 defect to its author agent
    When the author exhausts its repair budget and settles the defect as spent
    And a peer agent consumes the unclaimed notification and records a repair commit
    Then the defect enters the unclaimed pool and emits a wakeup on the unclaimed subject
    And the peer receives a repair task on its own feature branch and moves the defect to high-order verification

  Scenario: Expired defect lease rejects stale settlement and allows reclaim
    Given the defect queue can enforce time-bound leases on claimed defects
    When the lease expires before the claiming agent settles its repair
    Then the stale lease token is refused and a fresh claim issues a new lease

  Scenario: Defect DLQ front-door bridge denies unauthorized principals and mismatched payloads
    Given the defect queue bridge can enforce coding-worker admission and route agreement
    When a non-worker principal or mismatched settle payload arrives on the claim route
    Then admission or payload validation rejects the envelope with zero store mutations
