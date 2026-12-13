# Infrastructure workspace

Infrastructure composes native Mission Control processes and provides typed
Kubernetes/k3s, Helm and release-management capabilities. Runtime owns work
and persistence contracts; infrastructure selects implementations and performs
host or cluster operations. Source availability does not establish deployment.

Reviewed against [main at 3cd569f8](https://github.com/roachmaster/homelab/commit/3cd569f81d4fa0f10830daeeee285d51cbaafba4).
This overview covers manifests, public exports and selected implementations,
not an exhaustive live-cluster audit.

## Packages

| Package | Responsibility | Normal Forge dependencies |
| --- | --- | --- |
| [forge-host](forge-host/src/lib.rs) | Native process composition, protected portal release actor, systemd administration and hello service | forge-core; feature-selected forge-clients, forge-ci-common, forge-postgres, forge-work and forge-usage |
| [forge-k8s](forge-k8s/src/lib.rs) | Typed cluster operations, Helm, smoke verification and runtime release orchestration | forge-core, forge-macros, forge-clients, forge-ci-common |

The packages are peers; neither normally imports the other. Host integration
tests use forge-mcp, forge-scene and runtime fixtures as development dependencies.

## forge-host

The default features are host, portal-release-actor, services and hello-service.
jetstream additionally enables the PostgreSQL JetStream integration; host alone
already enables the client broker capability. test-doubles forwards features
to selected runtime dependencies. See [manifest](forge-host/Cargo.toml).

### Composition root

[boot](forge-host/src/boot/mod.rs) exports Config, BootError, Factories,
DaemonKind, DaemonPlan, DaemonPlanFactory, register, register_daemon and
assemble_coding_worker, assemble_runner, assemble_external_delivery and
assemble_gpu_worker. The corresponding host handles are CodingWorkerHost,
RunnerHost, ExternalDeliveryHost and GpuWorkerHost.

[Registration](forge-host/src/host/boot/registration.rs) validates owner and
upstream configs without I/O. The host stages capability registrations in
one registry, freezes it, extracts factories, binds recipes and constructs
selected resources. The composition contract drops partial instances on
construction failure rather than publishing a partial host.

| DaemonKind | Required upstream bindings |
| --- | --- |
| CodingWorker | PostgreSQL worker session, worker handle, usage collector |
| Runner | PostgreSQL reconciler session, work service, usage collector |
| ExternalDelivery | PostgreSQL reconciler session, publication delivery |
| GpuWorker | PostgreSQL worker session, worker GPU HTTP |

These four composition profiles are not an inventory of all host binaries.
The host also exports github_ingress_http, gpu_proxy, mac_drive, runner_http,
workspace_subscription, workspace_supervisor and workspace_wake. These
modules provide process-level adapters and coordination, while runtime
retains the domain contracts.

### Portal release and services

[portal_release_actor](forge-host/src/portal_release_actor/mod.rs) contains
actor, boot, config and system modules. The [actor](forge-host/src/portal_release_actor/actor/mod.rs)
exports PortalReleaseActor, ActorFactory, PublicDirFn, ReadFn, WriteFn and
is_canonical_uuid. It is a fixed-scope root release state machine; its
durable state, plans and jobs use JSON. It is not the general Kubernetes
release orchestrator.

[services](forge-host/src/services/mod.rs) manages registered Mission Control
systemd units. Its [manager](forge-host/src/services/manager/mod.rs) exports
ServiceManager, ServiceError, Service, load_inventory, show_inventory,
listeners, listening_endpoints, read_file, write_file and subprocess
adapters. The inventory and selected process implementation define the
operational boundary. hello_service is a separate feature-selected service.

### Host executable inventory

All targets below are explicitly declared; autobins and autotests are disabled.

| Required feature | Binaries |
| --- | --- |
| host | forge-agent-proxy, forge-branch-guardian, forge-coding-worker, forge-external-delivery, forge-github-ingress, forge-github-observer, forge-gpu-worker, forge-mac-drive-worker, forge-runner, forge-workspace-control |
| portal-release-actor | forge-portal-release-actor |
| services | forge-services |
| hello-service | forge-hello-service |

## forge-k8s

The crate exposes synchronous typed tasks over narrow IoClient ports,
bounded CLI execution with explicit argv and timeouts, command descriptions,
and header-routed admission. Default features are empty; test-doubles
enables client doubles. See [manifest](forge-k8s/Cargo.toml).

### Public surfaces

| Module / API | Responsibility |
| --- | --- |
| [assembly](forge-k8s/src/assembly.rs) | register, K8sFactories, K3sClientRecipe, HelmClientRecipe, corresponding factories |
| [config](forge-k8s/src/config.rs) | K8sConfig, K3sConfig, HelmConfig |
| [port](forge-k8s/src/port.rs) | K3sRequest/Response, HelmRequest/Response, CliK3sClient, CliHelmClient, HttpProbeRequest/Response, TcpHttpProbeClient, Sleeper |
| [bridge](forge-k8s/src/bridge.rs) | build_bridge, K8sBridge, K8sAdmissionPolicy, K8sPayload, K8sKind, K8sResponse, caller/context/state types |
| describe | K8sCommandCatalog |
| k3s, helm, verify | Cluster tasks, chart operations, contract/health/smoke verification |
| mac_node | register_mac_node, MacNodeConfig, MacNodeServer, MacKubeRequest/Response, TLS and memory clients |
| agent_bundle, agent_smoke, jetstream, base_image | Agent assets, smoke, broker and image capabilities |
| host_firewall, pod_gc, tcp_forward, load_balancer | Host and cluster maintenance capabilities |
| runtime_release, mcp_release | Release admission and activation |
| recorded | RecordedK3sClient, RecordedHelmClient, RecordedHttpProbeClient, RecordedLiveSmokeCluster |

Registration validates configuration and stages recipes requiring the
forge-clients PROCESS_BINDING. After freeze, bind attaches Arc<dyn ProcessOps>;
Factory::create constructs the selected CLI client. Registration does not
contact a cluster. NoopSleeper supports deterministic offline tests.

### Configuration and admission

K3sConfig selects kubeconfig/context, node, data directory, timeouts, capture
limits, readiness polling and allowed namespaces. HelmConfig selects chart
root, kubeconfig/context, timeout, capture and namespace policy; dry-run
preflight defaults to required.

| K3s default | Value |
| --- | --- |
| Node | mission-control |
| Data directory | /mnt/data |
| Kubeconfig mode | 600 |
| Command timeout | 60 seconds |
| Request timeout | 10 seconds |
| Readiness | 30 attempts, 5-second interval |
| Capture | 4 MiB |
| Schema verification floor | 180 seconds |

Schema verification uses the greater of its floor and four seconds per
inlined script, capped at 600 seconds; other schema phases retain the
normal command budget.

[Bridge admission](forge-k8s/src/bridge/admission.rs) checks host-supplied
authentication, namespace and mutation authority. Some routes have special
rules: ephemeral smoke namespaces require explicit permission and the
forge-hello-smoke- prefix; JetStream configuration requires mutation
authority and its declared namespace; host-level release stage, verify
and promote operations require mutation authority without a target namespace.
This is not peer authentication or a substitute for Kubernetes RBAC.

[Route contracts](forge-k8s/src/bridge/contract.rs) use version 1. Examples
include k3s.status, k3s.resources, k3s.install, helm.postgres_plan,
helm.postgres_install, k3s.postgres_schema_preview,
k3s.postgres_schema_apply, k3s.jetstream_configure,
runtime.release_stage, runtime.release_verify_ci and runtime.release_promote.
Planning, preview and observation are distinct from mutation.

## Runtime release paths

[runtime_release](forge-k8s/src/runtime_release.rs) exposes Input, StageInput,
Report, RuntimeRole and public ci_smoke, distribution, orchestrator and
promotion modules. These paths have different role inventories; do not
assume they are interchangeable.

[Admission](forge-k8s/src/runtime_release/admission.rs) defines five runtime
roles: pg-proxy, ci, event-relay, proxy-bootstrap and workspace-control.
Input binds role, artifact path, commit and SHA-256. StageInput adds an
optional protected main action; CI artifacts require that evidence.
Protected smoke receipts bind source, role, artifact digest, passed status
and confirmed cleanup. A build Job or caller cannot substitute its own
receipt.

[CI smoke](forge-k8s/src/runtime_release/ci_smoke.rs) exposes VerifyInput
and VerifiedSmoke and contains isolated planner smoke, provenance and
cleanup logic. [Promotion](forge-k8s/src/runtime_release/promotion.rs)
defines Promotion and PromotionReport, binding main action, claim UID,
values and artifact. Its role-specific Helm activation covers pg-proxy,
ci and event-relay; bootstrap tools use shared-image activation.

[Distribution](forge-k8s/src/runtime_release/distribution.rs) exposes
ReleaseArtifact, ReleaseManifest, ReleaseReadyEvent, ReleaseBundleSpec,
PublishOutcome, ActiveServiceState and ConsumerOutcome. It separates
global release PVC publication from per-role consumer staging and
activation. Outcomes explicitly represent late builds, retry, dead letter,
partial-not-advertised and awaiting announcement, rather than treating
every copied artifact as active.

### Restart orchestrator

[Orchestrator](forge-k8s/src/runtime_release/orchestrator.rs) implements
ReleaseOrchestrator over injected deployment, pointer and defect ports.
RestartRequest binds event ID, role, namespace, deployment, source/target
version, ABI epoch and staged manifest digest. DeployRequest separates
restart and readiness watch; PointerRequest supports revert and pruning.
Settlement distinguishes activation and rollback.

The declared restart order is:

1. pg-proxy
2. event-relay
3. ci
4. branch-guardian
5. github-observer
6. source-agent
7. mcp
8. portal

ABI epoch changes couple pg-proxy/event-relay and portal/source-agent.
The default readiness/rollback budget is 120 seconds, with a positive
environment override. The contract consumes release.service.restart_request@1,
boots from owned/latest and on readiness failure attempts to restore
owned/previous and file a release-tier defect on FORGE_DEFECTS.
NoPrevious is an explicit pointer outcome: rollback cannot be assumed
successful merely because it was requested.

This is the declared restart consumer, not proof that the orchestrator or
any listed Deployment is currently running. The role table maps CI to
forge-ci-planner in cicd, pg-proxy to database, and portal/MCP/source-agent
to mission-control.

### Kubernetes executable inventory

forge-k8s, forge-mac-node, forge-pod-gc, forge-host-firewall and
forge-release-orchestrator are explicitly declared in the manifest.
The host and Kubernetes manifests together declare 18 binaries.

## Verification

From the repository root:

```bash
cargo test --manifest-path src/rust/infrastructure/Cargo.toml --workspace --locked
cargo test --manifest-path src/rust/infrastructure/Cargo.toml --locked -p forge-host --features test-doubles --test bdd_boot --test portal_release_actor_bdd_boot --test services_bdd_boot
cargo test --manifest-path src/rust/infrastructure/Cargo.toml --locked -p forge-host --test offline_host_workspace_and_http --test portal_probe --test http_contract
cargo test --manifest-path src/rust/infrastructure/Cargo.toml --locked -p forge-k8s --features test-doubles
```

The named host targets are declared in its manifest. Offline tests and
recorded clients do not certify real cluster admission, PVC ownership,
database migration, broker delivery or rollout health. Live operations
require matching protected evidence and explicit operator authority.
These commands are verification entry points, not executed receipts.
