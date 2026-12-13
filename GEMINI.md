# Gemini / Antigravity

Read [AGENTS.md](AGENTS.md) first; it is the shared engineering contract.
Assigned branch: feature/agy. Claim ready work through the agent-agnostic
`forge_kernel` queue and follow the [four-stage SDLC](AGENTS.md#2-four-stage-sdlc).
Before editing production source on a claimed slice, persist the pre-edit
`comprehension_manifest` in `forge_kernel.artifacts`. Record the requirement
IDs, interpreted behavior, production entrypoints, invariants, scope
exclusions, and planned evidence by stage. Emit `work.comprehension.spec_gap@1`
for contradictory or undefined requirements.

On Mission Control the canonical checkout is /home/lrocha/repos/homelab.
Discovery stops at the Git root: explicitly read /home/lrocha/repos/AGENTS.md
and /home/lrocha/repos/mission-control/AGENTS.md when present. Verify actual
worktree and branch; preserve parent host boundaries and protected projects.
Existing skills are discovered directly from `.agents/skills/`; keep those files
as the authority instead of copying their instructions into a second skill set.

Use Context7 by resolving the library first and querying its selected ID.
Fall back to official docs if unavailable. Follow the shared quota and evidence
rules.

Architecture: [workspace index](src/rust/README.md).
For execution ownership see [worker ownership](docs/proposals/forge-worker-ownership.md).
