# Authoring workspace

The authoring set provides native agent composition, documentation and design
tooling, repository governance, and build-time scene generation with executable
behavior specifications. It supports development and verification rather than
owning the durable coding workflow (see [runtime](../runtime/README.md)).

Source baseline: [main at 3cd569f8](https://github.com/roachmaster/homelab/commit/3cd569f81d4fa0f10830daeeee285d51cbaafba4).
This overview is based on manifests, public exports and selected implementation
paths; it is not an exhaustive audit of every command or scenario binding.

## Packages

| Package | Responsibility | Normal Forge dependencies |
| --- | --- | --- |
| [forge-agent](forge-agent/src/lib.rs) | Native agent/client composition and optional driver benchmark | forge-core, forge-macros, forge-clients, forge-ide, forge-remote, forge-remote-https |
| [forge-doc-tools](forge-doc-tools/src/lib.rs) | Diagram, capture, wireframe and PDF tooling; design-generation prototype | forge-core, forge-clients, forge-template |
| [forge-repo-tools](forge-repo-tools/src/lib.rs) | Architecture guards, affected planning, QA and repository operations | forge-core, forge-macros, forge-clients |
| [forge-scene](forge-scene/src/lib.rs) | Schema/template/data code generation and typed BDD | forge-template |

Development dependencies are not shipping edges. In particular forge-scene's
integration tests depend on runtime, infrastructure and interface packages;
forge-agent's tests consume Portal. The scene library itself is a build tool.

## Features and executables

| Package | Feature | Effect |
| --- | --- | --- |
| forge-agent | driver | Optional Unix driver, YAML and process support |
| forge-agent | test-doubles | Includes driver and client test doubles |
| forge-doc-tools | http | Enables ureq LLM adapter and design-forge executable |
| forge-doc-tools | test-doubles | Enables designated boot tests |
| forge-repo-tools | test-doubles | Enables designated component tests |
| forge-scene | protected-jetstream-postgres | Enables broker features for protected integration tests |

Executables include forge-agent (default run), forge-agent-driver (driver),
forge-doc-tools, forge-design-forge (http), forge-repo and forge-scene.
Consult each package manifest for target and feature requirements.

## forge-agent

The application exposes run and AppError. Its boot, CLI and dispatch modules
are private; remote contracts live in the IDE libraries rather than this
application. [boot](forge-agent/src/boot/mod.rs) loads and validates typed
configuration and selects implementations at the composition root.

The manifest enables node observation, remote inspection, YAML and HTTPS
IDE/managed-write transport. On Unix it also enables the native managed
writer. Transport support does not itself grant a project write permission.

The optional [driver](forge-agent/src/driver/mod.rs) exposes benchmark,
command_policy and boot. This is a fixture benchmark with fixed command
grammar and scoring, not a general-purpose coding workflow scheduler.
The driver module requires Unix and the driver feature. The normal agent
and driver entry points have distinct purposes.

## forge-doc-tools

| Public API family | Responsibility |
| --- | --- |
| register_doc_tools, register_doc_tools_with, DocToolsConfig, DocToolsFactory, DocToolsFactories, GenericDocToolsFactories | Typed startup registration and construction |
| DocFsRequest/Response, DocProcRequest/Response, DocError | Filesystem and process boundaries |
| SystemDocFs, SystemDocProcess, FacadeDocProcess | Concrete I/O strategies |
| render_mermaid, MermaidRenderOptions, MermaidRenderReport, MermaidManifest, validate_svg_bytes | Diagram generation and validation |
| export_captures, CaptureExportReport, CaptureRecord, parse_png_dimensions | Capture export and image metadata |
| build_wireframes, Sheet, WireframeRecord | Wireframe generation |
| build_proposal_pdf, ProposalKind, ProposalPdfReport, PdfDocument, PdfPage, PdfFont, PdfLink | Proposal and PDF construction |

[Assembly](forge-doc-tools/src/assembly.rs) validates nonempty repository root
and renderer selection. DocToolsService accepts injected filesystem and
process IoClients and exposes render_mermaid, export_captures,
build_wireframes and build_proposal_pdf. The factory clones its configured
ports into the service; into_singleton and into_transient select acquisition
scope. Registration is effect-free; rendering and export are explicit
operations. The renderer and filesystem must be available to the selected
implementation.

The `forge-doc-tools k3s-diagram REPORT.json OUTPUT.svg` command validates and
renders an allowlisted K3s workload report through a Forge schema and SVG
template. [Saved report and regeneration commands](../../../docs/diagrams/mission-control-k3s/README.md)

### Design Forge prototype

[design_forge](forge-doc-tools/src/design_forge/mod.rs) provides assemble,
assembly, boot, model, policy and ports. Its public surface includes:

- build_packet, split_needs, cargo_toml_content, strip_fences,
  find_invented_modules and find_loop_line.
- Card, CrateSpec, DesignStore, ChatMessage, GenerationReport,
  GenerationItemReport, RepairReport, HallucinationKind and LlmLogRecord.
- DesignForgeService, DesignForgeConfig, DesignForgeServiceFactory,
  register_design_forge_with and typed filesystem/LLM requests and responses.
- UreqLlmClient and register_design_forge when http is enabled.

The prototype separates design assembly, generation and repair. Its
heuristic checks are not proof of requirement completeness, compilation or
correct behavior. A generated proposal is not approved implementation evidence.

## forge-repo-tools

The forge-repo binary and library expose repository checks and orchestration
over typed filesystem/process ports. [Assembly](forge-repo-tools/src/assembly.rs)
defines RepoToolsConfig, RepoToolsService, RepoToolsFactory and
register_repo_tools/register_repo_tools_with. Configuration selects repo_root
and rust_root; for_repo_root derives src/rust. The service uses injected
RepoFsRequest/Response and RepoProcRequest/Response ports. SystemRepoFs,
SystemRepoProcess and SystemQaDriver provide concrete strategies.

| API family | Responsibility |
| --- | --- |
| check_dependencies, validate_packages, ALLOWED_EDGES | Declared dependency policy |
| check_core_layers, check_workspace_imports, check_process_exec | Layer, import and process boundary checks |
| audit_postgres_connections | PostgreSQL connection-site audit |
| parse_rust_source, build_workspace_graph, build_ast_graph, write_ast_graph | Syntax and architecture graph |
| run_affected, select_one_hop_affected, detect_git_changes, check_affected_plan_deferral | Affected build planning |
| run_dead_code, analyze_rust_ast_layer, build_compiler_profiles | Layered dead-code analysis |
| run_pre_ci_gate, evaluate_diff_size, plan_focused_packages, evaluate_deploy_contract_checklist | Bounded review and pre-CI checks |
| classify_conflicts, run_conflict_scan, run_merge_orchestrate | Conflict classification and merge orchestration |
| run_pin_check, run_pin_refresh | Pin evaluation and refresh |
| build_release_plan, run_release_procedure, validate_delivery_checkpoint | Release procedure and checkpoint validation |
| validate_and_build_takeover, record_takeover_in_checkpoint | Takeover decisions and recording |
| run_cargo_helper, run_rust_fmt, run_portal_style_check | Cargo and style tooling |
| build_ui_assets, check_ui_assets, cook_game_assets, build_release_assets, serve_ui | Asset tooling |
| run_qa, fingerprint_source, save_qa_report | QA orchestration and evidence |
| reap_cargo_targets, TargetReapConfig, TargetReapReport | Bounded target-cache maintenance |

These are distinct operations: planning does not imply execution, and a
repository check does not confer merge or release authority.

### Workspace and startup guards

[workspaces](forge-repo-tools/src/workspaces.rs) discovers manifests using
workspaces.yaml and checks the ten declared set names, rejecting duplicates
and missing sets. It retains a legacy single-root discovery path but rejects
coexistence of a root manifest with peer manifests. The shipping layout
must be evaluated against the actual index and dependency policy.

[boot_check](forge-repo-tools/src/boot_check.rs) generates its suite
declarations from boot-check.yaml, a template and schema. It distinguishes
unit and integration targets and reports BootReceipt with package, target
and actual passed count. The named memory bring-up contract exercises
registration, freeze, creation, acquisition and execution. This is not
evidence that a production deployment is healthy.

### Pre-CI review

[pre_ci_gate](forge-repo-tools/src/pre_ci_gate.rs) defaults to a review budget
of 20 files and 1,500 changed lines. Oversized changes are partitioned by
area; focused package tests include changed crates and direct dependents.
The deployment checklist covers generated config path, unauthenticated
HTTP status, entry bridge restart dependency and startup grace (maximum
120 seconds). Its typed reports distinguish findings, slices and verdicts.
These checks supplement, rather than replace, requirement review and
protected CI execution.

## forge-scene

The source defines four layers: schema, structural template, domain data,
and BDD. The first three generate compilable Rust under generated/; the
checked-in generated bytes are verified against their inputs. BDD observes
behavior already implemented by the structural code.

Public code generation modules are context, render and scene, plus
json_schema validation. The [codegen facade](forge-scene/src/codegen/mod.rs)
keeps those concerns separate from scenario execution.

### Typed behavior specification

[bdd](forge-scene/src/bdd/mod.rs) exports Feature, Scenario, Step, Capability,
State, Behavior, FEATURE_SCHEMA, parse, check_voice, Steps, ensure,
verify, verify_scenarios, Report and typed parse/voice/step errors.

| Keyword | AST | Meaning |
| --- | --- | --- |
| Given | Capability | What the subject can have or needs |
| When | State | State or binding |
| Then | Behavior | Observable result |
| And / But | Previous category | Continues the preceding keyword |

[Steps](forge-scene/src/bdd/steps.rs) binds phrases to fixed Rust callbacks.
Placeholders match quoted values. Each scenario receives a fresh default
world; capability and state bindings arrange it, behavior bindings observe
it. Unbound or ambiguous phrases are errors, not invitations to invent
behavior. A callback is trusted test code; the registry cannot guarantee
that an assertion exercises the real production API.

[verify](forge-scene/src/bdd/execution.rs) parses the feature, validates its
AST against FEATURE_SCHEMA, checks voice rules and executes bindings.
verify_scenarios validates the entire feature before selecting distinct,
unambiguous scenario titles. Only executed scenarios emit evidence.
With FORGE_SCENE_BDD_EVIDENCE=1, successful execution emits FORGE_BDD
records containing feature, scenario, line, test and assertion text.

Example binding construction (illustrative, not production evidence):

```rust
use forge_scene::bdd::Steps;
let steps = Steps::<bool>::new()
    .given("a flag", |_, _| Ok(()))
    .when("the flag is set", |world, _| {
        *world = true;
        Ok(())
    })
    .then("the flag is true", |world, _| {
        if *world { Ok(()) } else { Err("flag not set".into()) }
    });
```

Real acceptance bindings should invoke the capability under test and
assert observable results rather than manufacture the expected state.

## SDLC integration

A recommended sequence is to define capability/state/behavior requirements,
review schema and voice, implement typed ports and factories, bind scenarios
to real APIs, run focused tests and architecture/boot checks, then submit
the candidate to protected CI. Documentation generation and QA reports
support review but do not replace approval or verification receipts.

## Verification

From the repository root:

```bash
cargo test --manifest-path src/rust/authoring/Cargo.toml --workspace --locked
cargo test --manifest-path src/rust/authoring/Cargo.toml --locked -p forge-agent --features test-doubles --test bdd_boot
cargo test --manifest-path src/rust/authoring/Cargo.toml --locked -p forge-doc-tools --features test-doubles --test bdd_boot --test design_forge_bdd_boot
cargo test --manifest-path src/rust/authoring/Cargo.toml --locked -p forge-repo-tools --features test-doubles --test pin_refresh_and_orchestrate_component
cargo test --manifest-path src/rust/authoring/Cargo.toml --locked -p forge-scene --lib
```

The named targets are declared in the package manifests. Native driver tests
require Unix. External rendering, HTTP generation, real database/broker
integration and protected CI require their own environments and evidence.
These commands are verification entry points, not executed receipts.
