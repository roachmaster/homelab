# Current Forge implementation

Forge connects typed Rust capabilities to a generated Portal, local tools,
agent workers and cluster services. The [Rust workspace index](https://github.com/roachmaster/homelab/blob/main/src/rust/README.md)
owns the package and dependency inventory. This overview describes source
capabilities. Deployment manifests describe intended configuration. Exact-revision
receipts and fresh observations establish verification, activation and health.

## Application and runtime paths

- **Portal and Workbench.** Generated Rust/YAML surfaces project Rust/WASM
  state. The native host admits requests before calling Work, source or
  managed-edit adapters. Managed edits require project authority and revision
  checks. [Applications](https://github.com/roachmaster/homelab/blob/main/src/rust/applications/README.md),
  [UI](https://github.com/roachmaster/homelab/blob/main/src/rust/ui/README.md), [IDE](https://github.com/roachmaster/homelab/blob/main/src/rust/ide/README.md)
- **Coding and review.** Portal or MCP admits work. Typed runtime ports
  connect the host and workers to PostgreSQL task, workflow and event state.
  Workers claim scoped assignments and return bounded evidence. External
  authors such as Muse use a separate admitted path.
  [Runtime](https://github.com/roachmaster/homelab/blob/main/src/rust/runtime/README.md), [Interfaces](https://github.com/roachmaster/homelab/blob/main/src/rust/interfaces/README.md),
  [Coding workflow](https://github.com/roachmaster/homelab/blob/main/docs/architecture/coding-admission.md)
- **Verification and release.** Native CI executes protected verification.
  Guardians and the release orchestrator consume stage-specific evidence for
  promotion and recovery. [CI](https://github.com/roachmaster/homelab/blob/main/src/rust/ci/README.md),
  [Infrastructure](https://github.com/roachmaster/homelab/blob/main/src/rust/infrastructure/README.md),
  [Release](https://github.com/roachmaster/homelab/blob/main/docs/architecture/release-procedure.md)
- **Game and Studio.** Scout owns title rules and levels. Shared game crates
  own simulation, cooking and playtest protocols. Studio owns project, build
  and preview boundaries. [Game](https://github.com/roachmaster/homelab/blob/main/src/rust/game/README.md),
  [Applications](https://github.com/roachmaster/homelab/blob/main/src/rust/applications/README.md)
- **Reusable contracts and tools.** Typed registrars describe configuration
  before factories allocate runtime resources. The authoring workspace owns
  repository guards, BDD, document generation and native agent composition.
  [Kernel](https://github.com/roachmaster/homelab/blob/main/src/rust/kernel/README.md), [Authoring](https://github.com/roachmaster/homelab/blob/main/src/rust/authoring/README.md)

Portal navigation exposes **Agents, Workbench, Home and Design**. Chat is
inactive and old Chat links resolve to Agents without Chat I/O. Agents replaced
Mail. Retained history and inert legacy state preserve compatibility.
The [Chat history](/design/chat-history) reader describes that earlier design.

## Delivery and evidence

The [four-stage SDLC](https://github.com/roachmaster/homelab/blob/main/AGENTS.md#2-four-stage-sdlc) defines verification
ownership, required evidence and recovery. The protected sequence binds each result to its own stage.

| Transition | Required evidence |
| --- | --- |
| Feature to main | Exactly two passing artifacts for the exact candidate tree: unit test run and in-memory component test report |
| Main to main_verified | Cross-crate saga evidence with embedded NATS and disposable PostgreSQL |
| Main_verified to rc | Release candidate smoke with external dependencies and installed configuration |
| RC to live QA | Protected activation followed by live canary and browser QA |

Source paths for PostgreSQL and JetStream are documented in the [runtime guide](https://github.com/roachmaster/homelab/blob/main/src/rust/runtime/README.md)
and [infrastructure guide](https://github.com/roachmaster/homelab/blob/main/src/rust/infrastructure/README.md). A broker
message can wake a worker. The durable task or lease state controls admission
and settlement.

See [deployment resources](https://github.com/roachmaster/homelab/tree/main/src/resources/deploy) for checked-in charts
and unit definitions, and [dated reports](https://github.com/roachmaster/homelab/blob/main/docs/reports/README.md) for evidence
within each report's recorded scope.

The [November deployment and source checkpoints](https://github.com/roachmaster/homelab/blob/99fd186029ed289398edde831702bd6a24d38a31/docs/design/implementation-status.md) remain in Git history.
