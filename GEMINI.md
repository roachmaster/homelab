# Gemini / Antigravity

Read [AGENTS.md](AGENTS.md) first; it is the shared engineering contract.
Assigned branch: feature/agy. Antigravity is the preferred implementation
worker under Codex coordination while included quota remains.

On Mission Control the canonical checkout is /home/lrocha/repos/homelab.
Discovery stops at the Git root: explicitly read /home/lrocha/repos/AGENTS.md
and /home/lrocha/repos/mission-control/AGENTS.md when present. Verify actual
worktree and branch; preserve parent host boundaries and protected projects.
Discover skills directly from .agents/skills. Use Context7 by resolving the
library first and querying its selected ID; fall back to official docs if
unavailable. Follow the shared quota and evidence rules.

Architecture: [workspace index](src/rust/README.md).
For execution ownership see [worker ownership](docs/proposals/forge-worker-ownership.md).
