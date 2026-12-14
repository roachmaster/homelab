# Guardian Slice 5 — rc + release guardians (author: Muse)

## Status
Implemented on the shared `forge_work::branch_guardian` FSM (Slice 4),
following the proposal in docs/proposals/forge-branch-guardian-and-defects.md
sections 3, 5, and 7. The rc branch itself was created 2026-12-11 at
7b84a559 by Leonardo's direction.

## What landed
- `BranchGuardianConfig::Release` with `RewindMode::FastForwardReceiptOnly`;
  the turn contract now carries the claim-supplied author, the release
  qualifying receipt (`Turn.qualified`), and a Vec of settlement
  notifications (the rc failure settlement is a dual outbox commit).
- **rc guardian** (`evaluate`, config Rc): evaluates main promotions at
  Order 3. Pass: CAS-advances refs/heads/rc and records
  forge.guardian.rc.promoted on FORGE_GUARDIANS. Failure: CAS-resets rc to
  H_rc and settles two notifications atomically — the defect on
  FORGE_DEFECTS (forge.defects.rc.<author>) and the excise notice on
  FORGE_GUARDIANS (forge.guardian.main.excise) with the §7.2 payload.
- **Main excise consumption** (`evaluate_excise`): tip case restores the
  rc-healthy tree as a commit atop the culprit and fast-forwards main;
  post-commit case tries an in-memory merge-tree revert verified at
  Order 2, falling back to the rc-healthy tree atop the current head.
  Both settle `Decision::Excised` with a workspace wake.
- **Release promoter** (`evaluate_release`): runs no suite. It advances
  refs/heads/release only when the claim carries a qualifying H_rc receipt
  for exactly the staged rc candidate, then emits forge.releases.ready on
  FORGE_RELEASES. Missing or mismatched receipt settles
  `Decision::Refused` with no git effect.

## Proof
- forge-work --lib: 217 passed (6 new tier tests over port doubles:
  rc promote, rc reset+dual emission, excise tip case, release promote,
  release refuse ×2).
- forge-scene BDD: branch_guardian_slice5.feature — 5 scenarios green;
  the Slice 4 (2) and Slice 3 suites still pass.
- check-core-layers 0 errors; check-process-exec 0 errors.

## Operator steps remaining (unchanged from Slice 4)
The production guardian deployment does not exist yet: the PgKernelStore
implementation of the guardian store port (branch_anchors/branch_defects
claim/settle, receipt lookup at release claim), the production GitRefPort
(GraphQL CAS + commit-tree/merge-tree over the real remote), the Order-3
suite runner (the forge-rc-smoke Job), and the FORGE_ROLE=branch-guardian
service itself. Until those land, no ref advances through the guardians;
refs/heads/rc was seeded manually at main's tip.

Verdict: PASS

## Repair round (Codex review of PR #162: CHANGES_REQUIRED, 2026-12-11)

All five findings fixed at the FSM boundary:
- Rc defect source_branch: the claim now resolves the originating
  feature branch (Turn.source_branch) and the rc turn refuses to start
  when the claim cannot attribute the candidate to a ledger-valid
  feature branch for a ledger-valid author — the branch_defects schema
  (0087) admits no unattributed representation, so an unpersistable
  defect is prevented by construction. The Rc fixture now decodes the
  defect payload.
- Excise anchor binding: the excise claim resolves the defect by
  culprit_oid and returns its recorded healthy revision
  (Turn.defect_anchor); the FSM refuses the turn before any git effect
  when the notice tree does not match that record.
- Excise observation: the promotion observation must now equal the
  requested restored revision exactly.
- Release read-only staging: the release tier inspects through the new
  GitRequest::InspectRef (contractually read-only) instead of
  FetchAndStage, so both refusal paths leave refs/heads/release
  provably unchanged.
- Receipt identity: Turn.qualified is now a QualifyingReceipt carrying
  the producing rc turn id; forge.releases.ready names that turn, not
  the release turn.
Gate after repair: forge-work --lib 219/219 (two new refusal tests);
guardian BDD suites (slice3, slice4, slice5) green; check-core-layers 0.
