# Coding-agent workflow

The Portal Agents surface and the MCP transport translate admitted requests
into typed Work operations. The [runtime guide](../../src/rust/runtime/README.md)
owns the Work ports and feature boundaries. The [interfaces guide](../../src/rust/interfaces/README.md)
describes the MCP gateway and transport.

## Portal and ownership

Portal shows assigned work, plans, results and recorded sub-events. A task
claim binds task identity, ownership and revision before execution. Native
workers run in isolated workspaces and return artifacts or stop evidence.
Publication belongs to the trusted delivery path. Persistent agent branches,
scope fences and explicit write authority are governed by [AGENTS.md](../../AGENTS.md).

## Unattended Gemini execution

Native execution uses the configured provider, workspace and supervisor.
Preserve the assignment and frozen evidence when a provider exhausts its
quota. [Quota handoff](agent-quota-handoff.md) describes admission and
preservation for a selected fallback.

## Public plans and live progress

Plan and review decisions, status and events are read through bounded typed
ports. Use recorded evidence and correlation for progress. Review and receipt
admission are separate decisions.

## Database fences

PostgreSQL adapters implement the Work contracts. Work claims and durable
transitions carry task, owner and revision identity. The broker can wake
consumers. The selected store and its committed state control claims and
settlement. [Delivery contract](event-stream-delivery-contract.md)

External authoring uses scoped database admission and a separate delivery
path. See the [Muse contract](muse-agent.md) and the
[native host composition](../../src/rust/infrastructure/README.md#forge-host).

## Verification and publication

Publication verifies the candidate identity and gathers stage-specific
evidence through native CI. The [verification pipeline](ci-pipeline.md)
and [stage policy](../../AGENTS.md#2-four-stage-sdlc) describe ownership and
failure continuations.
