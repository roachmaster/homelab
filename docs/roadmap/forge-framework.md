# Forge framework delivery roadmap

The [implementation overview](../design/implementation-status.md) describes
what is in source. The [Rust workspace index](../../src/rust/README.md) owns
the current architecture and dependency order.

## Delivery sequence

1. Have the owning capability define the requirements, typed boundaries and
   verification, then qualify the exact candidate against the stage policy.
2. Verify merged main through the embedded integration path and carry the
   evidence into release candidate smoke.
3. Activate through the protected release path and record live QA separately.
   Apply the stage's recovery policy if qualification or activation fails.

The [four-stage SDLC](../../AGENTS.md#2-four-stage-sdlc) is the authority for
required evidence and failure continuations. The [release guide](../architecture/release-procedure.md)
links the tooling and configured runtime roles.

## Planned work

Use the [proposal index](../proposals/README.md) for design intent and the
active task record for assignment, dependencies and acceptance criteria.
The [preserved task queue](../../src/resources/deploy/mission-control/preserved-task-queue/README.md)
records earlier planning decisions.
