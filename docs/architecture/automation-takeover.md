# Authorized takeover path when automation stops

> Earlier operator takeover design. Follow the current repository authority and stage policy for any intervention. [Current reference](../../AGENTS.md)

This rule governs recovery when automated delivery stalls at an approval or
escalation checkpoint with verified work already ready, implemented in
[`forge_repo_tools::takeover`](../../src/rust/authoring/forge-repo-tools/src/takeover.rs).

## 1. Trigger and authority

- **Trigger**: automation has stopped (`StoppedAtCheckpointWithVerifiedWork` or
  `EscalatedWithVerifiedWork`) with an exact verified `verified_commit` and
  `verified_tree`.
- **Owner takeover (`Takeover`)**: only the repository **Owner** (`TakeoverActorRole::Owner`)
  may take over, execute direct merge + cleanup + portal deploy via the
  [single tested release procedure](release-procedure.md), and close the
  checkpoint.
- **Coordinator resume (`Resume`)**: the **Coordinator** may authorize
  resuming automation when no prior owner takeover has frozen the workflow,
  never direct takeover without Owner authority.
- **External agents (Muse)**: external agents hold read/execute-only runner
  grants (`forge_external_agent_api.*`) with no skip, cancel, waive, or takeover
  authority. External takeover or resume requests always fail closed.

## 2. Durable record and anti-double-apply lock

Every takeover writes an immutable `TakeoverRecord` into the checkpoint JSON via:

```sh
cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- \
  record-takeover --checkpoint path/to/checkpoint.json --request path/to/takeover-request.json
```

The record binds `actor_id`, `actor_role`, `recorded_at`, `trigger`, `route`,
`checkpoint_ref`, `verified_commit`, `verified_tree`, `release_record_ref`,
`superseded_task_ids`, `workflow_state_after`, `automation_frozen`, and
`record_sha256`. Once `workflow_state_after == taken_over_closed`
(`automation_frozen = true`), any subsequent `Resume` or duplicate `Takeover`
against that checkpoint is refused so stopped tasks cannot resume or double-apply.

## 3. External agent (Muse) waiting behavior

While automation is stopped at a checkpoint with pending work:

1. Keep the scoped `advertise` heartbeat active.
2. Claim zero new work that depends on the stopped workflow/branch state
   (unrelated independent work remains eligible).
3. Emit a stall notification **once** per stopped checkpoint (`stall_already_reported`
   suppresses repeated alerts).
