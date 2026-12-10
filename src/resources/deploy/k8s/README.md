# Kubernetes (`k3s`) & Helm Capability

This directory contains deployment artifacts for Forge's `forge-k8s` capability and the stateless hello-world proof-loop microservice (`forge-hello-service`).

## Architecture (Zero Shell Scripts)

All cluster bootstrap (`k3s.install`, `helm.install_cli`, `k3s.kubeconfig`, `k3s.namespaces`, `k3s.status`, `k3s.resources`), Helm release management (`helm.template`, `helm.upgrade_install`, `helm.uninstall`, `helm.status`), static contract checks (`helm.contract_check`), and gated smoke verification (`k3s.service_health`, `k3s.live_smoke`) live inside [`src/rust/infrastructure/forge-k8s`](../../../rust/infrastructure/forge-k8s) as synchronous `Task` implementations orchestrated over typed `IoClient` ports:

- `CliK3sClient` and `CliHelmClient` build explicit `argv` vectors and execute bounded subprocesses through `forge_clients::process::ProcessOps` (`TimeoutPolicy::Bounded`, no `sh -c`, no shell pipes).
- `PreparedGroup` bootstrap registration stages `K3sConfig` and `HelmConfig` (`src/resources/deploy/k8s/examples/k8s-config.example.yaml`) with zero I/O before `Registry::freeze()`.
- Header-routed `Bridge` admission (`K8sAdmissionPolicy`) enforces caller authentication, namespace allowlists, and mutation authority prior to calling any `IoClient`.
- Kubernetes and Helm remain completely outside `forge-core`, `forge-services`, `forge-terminal` (default features), and `forge-ide`.

## Install a single K3s server

Run the local `forge-k8s` binary as root on the target host. Set site-specific
K3s server options in `/etc/rancher/k3s/config.yaml` before installing. The
Forge configuration selects the node name, kubeconfig mode, and readiness
timeouts. Its `k3s.data_dir` is a prerequisite directory check. Set the
actual K3s state location with `data-dir` in the K3s server configuration.

Review the upstream installer at `https://get.k3s.io` and record its SHA-256
digest. Supply that digest and the exact K3s release tag to the install command.

```sh
sudo forge-k8s install --i-understand-host-install \
  --version "$K3S_VERSION" --installer-sha256 "$INSTALLER_SHA256"
sudo forge-k8s status
```

The command reports success once the configured node is Ready. A repeat run
checks the installed version and node readiness.

## PostgreSQL on K3s

Run from a trusted checkout at the repository root with Helm 4 on `PATH`.
Use the Forge CLI for both stages. Installation uses the configured kubeconfig and requires permission to
create resources in the `database` namespace.

```sh
forge-k8s postgres-plan
sudo forge-k8s postgres-install
```

`postgres-plan` fetches the CloudPirates index into a temporary workspace,
searches Helm for the latest stable `cloudpirates/postgres`, and downloads that
version's archive. It dry-runs the upstream defaults locally, checks the values
exposed by that archive, generates the site overrides when missing, and renders
the chart with those overrides.

Review and track the outputs in `src/resources/deploy/k8s/charts/postgres-release/`.

- `data.yaml` contains the editable database, storage and service overrides.
- `chart.lock.yaml` records the chart and PostgreSQL versions and the SHA-256
  hashes of the archive, values, and rendered manifest.
- `rendered.yaml` shows the Kubernetes resources with the Secret documents
  omitted. The chart generates credentials inside Kubernetes at install time.
- `postgres-<version>.tgz` is the local, Git-ignored archive. An installation
  from a fresh checkout automatically downloads the pinned version and checks
  the archive against the lock.

Rerun `postgres-plan` after editing `data.yaml` to refresh the render and lock.
Review the changed chart version and YAML before installing. `postgres-install`
checks the lock, dry-runs against K3s, and creates the initial release with Helm's
readiness wait. Helm rejects an existing release name. PostgreSQL uses an 8 GiB
`local-path` claim and the in-cluster endpoint `postgres.database.svc:5432`.

### PostgreSQL 16 migration target

The Mission Control `postgres16.yaml` values pin PostgreSQL 16.16 and
initialize it with the Forge schema's `C.UTF-8` locale. The guard release
declares dedicated node-local storage with a `Retain` policy and denies
incoming pod traffic during rehearsal. The target uses its own volume
and service in the `database` namespace.

The production `postgres16.yaml` values publish a local peer-authenticated
socket at `/run/postgresql/.s.PGSQL.5432` using the identities from the guard
chart. Apply these values after the standalone service that previously
owned that socket has been stopped and masked. Use the archive pinned in
`charts/postgres-release/chart.lock.yaml` from the Mission Control checkout.

```sh
sudo forge-k8s helm-apply --release postgres16-guard --namespace database --chart postgres16-guard --config /etc/rancher/k3s/forge-k8s.yaml
sudo forge-k8s helm-apply --release postgres16 --namespace database --chart postgres-release/postgres-0.22.1.tgz --values src/resources/deploy/k8s/environments/mission-control/postgres16.yaml --config /etc/rancher/k3s/forge-k8s.yaml
```

Forge took a private snapshot of the quiesced source and restored the
database and roles with `postgres-host-migrate`. It retained the previous
target as `forge_agent_rehearsal`. Forge compared exact counts for all
73 tables. `postgres-host-fence` rechecked the source and target counts and
stopped and masked the old service. The old data directory and private
snapshot are available for recovery.

### Mission Control PostgreSQL TCP forward

The `hostTcpForward` values in `postgres16.yaml` declare the original
`127.0.0.1:5432` listener and the `database/postgres16` ClusterIP Service.
Forge resolves the Service address and checks for a ready PostgreSQL endpoint.
It verifies and reloads the declared SCRAM rule, then installs a
socket-activated systemd proxy. The proxy uses the existing TCP role
credentials. The Kubernetes ingress policy continues to isolate the database
from other pods.

After a change to the PostgreSQL values, apply the Helm release first using
the command above. Plan and apply the host route from the same declaration.

```sh
sudo forge-k8s postgres-tcp-forward plan --file src/resources/deploy/k8s/environments/mission-control/postgres16.yaml --config /etc/rancher/k3s/forge-k8s.yaml
sudo forge-k8s postgres-tcp-forward apply --file src/resources/deploy/k8s/environments/mission-control/postgres16.yaml --config /etc/rancher/k3s/forge-k8s.yaml
```

The socket is enabled at boot. Reapply the route if the Service is replaced
and receives a different ClusterIP.

### Mission Control headless PostgreSQL manager

The `postgres-manager` Helm chart runs a TCP proxy for the PostgreSQL 16
Service. Mission Control publishes the proxy on its LAN address,
`192.168.4.162:6432`, and the chart limits access to the local subnet.
PostgreSQL terminates TLS and authenticates the dedicated `forge_pg_manager`
role with SCRAM. The role can manage objects in `forge_agent` through
`forge_agent_owner`. Other PostgreSQL databases and superuser operations
are outside this role's scope.

Apply the manager chart first so it can provision the TLS Secret and database
role. Then apply the PostgreSQL 16 Helm values using the command above to
activate TLS and its manager-only rule.

```sh
sudo forge-k8s helm-apply --release postgres-manager --namespace database --chart postgres-manager --values src/resources/deploy/k8s/environments/mission-control/postgres-manager.yaml --config /etc/rancher/k3s/forge-k8s.yaml
```

`forge-k8s postgres-manager-credentials` reads the manager password and public
certificate from Kubernetes. Export them to a private file and transfer the
certificate to the client through a trusted channel. Use the LAN IP with
`sslmode=verify-full` and the supplied certificate as `sslrootcert`.

```sh
psql "host=192.168.4.162 port=6432 dbname=forge_agent user=forge_pg_manager sslmode=verify-full sslrootcert=/path/to/ca.crt"
```

### Render a declarative PostgreSQL schema

Save a table definition as `schema.yaml`.

```yaml
database: homelab
tables:
  - name: notes
    columns:
      - { name: id, type: bigint, identity: true }
      - { name: title, type: text, not_null: true }
    primary_key: [id]
```

Preview or save the generated SQL without connecting to the database.

```sh
forge-k8s postgres-render --file schema.yaml
forge-k8s postgres-render --file schema.yaml > schema.sql
```

Apply the original YAML to keep its database selection. Forge uses the same
renderer for preview and apply.

```sh
sudo forge-k8s postgres-sql --file schema.yaml
```

The renderer creates tables. An existing table causes an error, which rolls
back the transaction. Specify `schema` on a table to use an existing namespace
other than `public`. Supported column types are `smallint`, `integer`, `bigint`,
`text`, `boolean`, `numeric`, `uuid`, `date`, `timestamp`, `timestamptz`, and
`jsonb`. Identity columns require an integer type. A YAML file can contain
either declarative `tables` or an explicit `sql` block.

### Run SQL against the installed PostgreSQL release

Save the SQL as a UTF-8 `.sql` file or use a YAML document like this:

```yaml
database: homelab
sql: |
  SELECT current_database(), current_user;
```

```sh
sudo forge-k8s postgres-sql --file query.yaml --config /etc/rancher/k3s/forge-k8s.yaml
```

Both formats default to the `homelab` database. YAML can select another
database on the same PostgreSQL instance. Forge streams the file contents
to `psql` in the `database/postgres-0` pod and returns its output. Use trusted
files up to 8 MiB. Forge supplies a single transaction and stops on SQL errors.
Leave transaction and connection control to Forge. Use statements supported
inside a transaction and leave out psql commands that reconnect or run external
programs. Check database state before retrying after a connection failure.

## K3s PostgreSQL administration and the existing Cloudflare tunnel

The `forge-mcp-postgres` chart provisions dedicated reader and writer logins in
the K3s PostgreSQL release. The chart generates their passwords in Kubernetes
and restricts the managed schema to `mcp_api`. The gateway uses
`postgres.database.svc:5432` and serves authenticated dispatch on port
`8791`. Its PostgreSQL traffic stays on the private cluster network with SCRAM
authentication. The current PostgreSQL chart does not provide TLS for this hop.

Use the native Forge commands from the repository root. Chart planning omits
Secret documents. Applying a Helm chart uses server-side dry-run preflight.

```sh
forge-k8s helm-render --release forge-mcp-postgres --namespace database --chart forge-mcp-postgres
sudo forge-k8s helm-apply --release forge-mcp-postgres --namespace database --chart forge-mcp-postgres --config /etc/rancher/k3s/forge-k8s.yaml
```

The default chart provisions database access. The tracked
[Mission Control declaration](environments/mission-control/mcp-postgres.yaml)
sets the Cloudflare hostname, the exact dispatch path, the current fallback,
and the K3s Service address on port 8791. Both the Helm chart and the Forge
load-balancer command use this file. Plan locally or add `--check-cluster`
to check the Service CIDRs and address allocation on the live cluster.

```sh
forge-k8s load-balancer plan --file src/resources/deploy/k8s/environments/mission-control/mcp-postgres.yaml
sudo forge-k8s load-balancer plan --check-cluster --file src/resources/deploy/k8s/environments/mission-control/mcp-postgres.yaml --config /etc/rancher/k3s/forge-k8s.yaml
```

To stage a gateway, set the reviewed image digest and explicit subject and
table grants in an overlay based on
[the gateway values example](examples/mcp-postgres-values.example.yaml).
The gateway consumes the existing Forge token verifiers from a Kubernetes
Secret. Projected Secret updates propagate to running pods.

```sh
sudo forge-k8s mcp-verifier-secret --namespace database --name forge-mcp-verifiers --file /etc/homelab-forge/mcp/tokens.json --config /etc/rancher/k3s/forge-k8s.yaml
sudo forge-k8s helm-apply --release forge-mcp-postgres --namespace database --chart forge-mcp-postgres --values src/resources/deploy/k8s/environments/mission-control/mcp-postgres.yaml --values mcp-postgres-values.yaml --config /etc/rancher/k3s/forge-k8s.yaml
sudo forge-k8s helm-status --release forge-mcp-postgres --namespace database --config /etc/rancher/k3s/forge-k8s.yaml
```

The gateway and access jobs use egress to PostgreSQL on 5432 and cluster DNS on
TCP/UDP 53. The existing node-local Cloudflare connector reaches the gateway's
ClusterIP on 8791. Only `/forge/v1/dispatch` moves to the K3s origin. The current
`/mcp` and OAuth traffic keeps its existing fallback.

Supply the existing tunnel IDs, Zero Trust team name and MCP Access application audience in a file based on
[the tunnel identity example](examples/cloudflare-tunnel-identity.example.yaml)
and a scoped Cloudflare management token in a private file. Before applying,
Forge checks the declared Service, ready endpoints, and that an unauthenticated
request directly to the configured dispatch origin returns HTTP 403 with `ingress_identity_required`. Serialize changes
to the tunnel configuration because Cloudflare publishes the full document.
The gateway chart accepts `gateway.accessPolicy`. The runtime chart accepts
`accessPolicy` for the MCP and Portal roles. Supply `team_name`, the application's
64-hex `audience`, and `jwks.keys` from the tenant's public signing keys. The
single-operator Portal additionally requires its operator's Access `sub` in
`operator_subject`. Helm mounts the policy read-only and rotates the Pod when
the inline policy changes. To use an externally managed ConfigMap, provide
`policy.json` in `forge-mcp-access` or `forge-portal-access` in the role's
namespace and roll the role after a key change. Stage current and next public
keys before rotation. The binaries load the policy before opening their listeners.
Use a release built with origin verification for the protected cutover.

Forge requires the application audience on both the dispatch route and the MCP/OAuth fallback. It refuses a conflicting application policy and detects edits between reads before publication. Rollback retains connector-side Access verification on the fallback.

```sh
sudo forge-k8s load-balancer apply --file src/resources/deploy/k8s/environments/mission-control/mcp-postgres.yaml --provider-file /etc/homelab-forge/k8s/cloudflare-tunnel.yaml --api-token-file /run/secrets/forge-cloudflare-api --config /etc/rancher/k3s/forge-k8s.yaml
```

Rollback removes the exact staged route using its declared origin, including
when the gateway is unavailable. Run it before tearing down the gateway.
The uninstall Job disables the release-owned logins and preserves the
PostgreSQL schema and data.

```sh
sudo forge-k8s load-balancer rollback --file src/resources/deploy/k8s/environments/mission-control/mcp-postgres.yaml --provider-file /etc/homelab-forge/k8s/cloudflare-tunnel.yaml --api-token-file /run/secrets/forge-cloudflare-api --config /etc/rancher/k3s/forge-k8s.yaml
sudo forge-k8s helm-remove --release forge-mcp-postgres --namespace database --config /etc/rancher/k3s/forge-k8s.yaml
```

## Forge base image

[The base-image declaration](environments/mission-control/forge-base.yaml)
pins the Rust Bookworm parent and names the local OCI image. It also contains
the smoke workload commands. Forge renders the build instructions, builds with
Buildah, saves the OCI archive, and imports it into the local K3s node.

```sh
forge-k8s base-image plan --file src/resources/deploy/k8s/environments/mission-control/forge-base.yaml
sudo forge-k8s base-image build --file src/resources/deploy/k8s/environments/mission-control/forge-base.yaml --archive /mnt/data/forge-base.oci.tar
```

Builds run on the K3s node. To reuse an existing archive, run
`sudo forge-k8s base-image import --file src/resources/deploy/k8s/environments/mission-control/forge-base.yaml --archive /mnt/data/forge-base.oci.tar`.
Forge checks the archive's image name and manifest against the declaration
before importing it. The tag is the image's identity: a build reports its
manifest digest as a receipt, but no digest is recorded in the declaration,
and the smoke workload uses the tagged reference. For a new recipe, choose a
new tag and archive.

```sh
sudo forge-k8s helm-apply --release forge-base-smoke --namespace cicd --chart forge-base-smoke --values src/resources/deploy/k8s/environments/mission-control/forge-base.yaml --config /etc/rancher/k3s/forge-k8s.yaml
sudo forge-k8s workload-logs --release forge-base-smoke --namespace cicd --container hello --config /etc/rancher/k3s/forge-k8s.yaml
```

The smoke Deployment runs the declared tool checks and logs `Hello world`
once per pod. Its main container sleeps indefinitely. It mounts the
`forge-base-workspace` claim at `/workspace`. The claim requests 5 GiB and
uses `ReadWriteOnce` on Mission Control's node-local disk. The local-path
provisioner uses the requested capacity for the binding and does not enforce
it as a filesystem quota. The init containers create a private directory on
the volume and log its filesystem identity to verify persistence.

The release has no Service or ports. Remove the workload with
`forge-k8s helm-remove --release forge-base-smoke --namespace cicd` when
finished. Helm retains the claim, and the StorageClass uses a `Retain`
reclaim policy so the disk data also survives claim deletion for manual
recovery. The OCI archive can be reused independently of the smoke release.

## Shared Forge role runtime

The `forge-runtime` Helm chart uses the shared base image for both release
verification and runtime. The `FORGE_ROLE` environment variable selects the
executable without a shell. The first application role is `pg-proxy`.
Init containers copy the role binary from a read-only, immutable Mission
Control release directory, check its SHA-256 digest, and stage the role
configuration in a private in-memory volume. The executable runs as PID 1.

The main-only `forge-runtime-release` job builds
`forge-pg-proxy` in the same Bookworm image family after the Rust CI check
passes. Its artifact name includes the full main commit. Deployments use a
reviewed artifact from that job or an authenticated main release selected
by the release operator. Record the full commit, immutable binary path,
SHA-256 checksum and `sourceRef: refs/heads/main` under `release` in
`environments/mission-control/forge-pg-proxy.yaml`. The chart rejects a
missing release. Pods copy from the staged release and need no GitHub
credentials.

For a node-local release, the `forge-runtime-build` chart builds a read-only
main source snapshot in `cicd`, using its own offline Cargo cache and output
directory. Give each build its own Helm release name. PostgreSQL proxy
build Jobs now include the selected main commit in their names.
From the Mission Control checkout, `forge-k8s runtime-release-stage`
checks the completed Job and artifact digest, records the Job UID, and
publishes the binary into a new directory under `/opt/homelab-forge/releases`.
Staging requires a protected v1 receipt at
`/var/lib/forge-provisioning/delivery-ci-results/<commit>.pg-proxy-smoke.json`.
Forge checks that it names the exact main commit, role and binary digest and
confirms a passing smoke run and cleanup. The command returns the release
values for the role declaration.

The native verifier currently exports portal artifacts. Fresh PostgreSQL
proxy staging requires the new verifier stage to produce the role-specific
smoke receipt.

Apply the PostgreSQL guard and values to install the dedicated peer identity.
Then use Forge to apply `forge-runtime` in `database`. The chart generates
the operator token during first install and keeps it on upgrades. A token
change requires a pod rollout because Forge reads the token at startup.
The pod checks its loopback health endpoint and uses the database Unix
socket. The role deployment does not require migration 55.

### Agent proxy binary distribution

The four existing cicd releases retain their agent workspace claims. Each
environment declaration supplies the identity and its persistent feature branch.
The chart supplies the shared tag-identified base image (`localhost/forge-base:rust-1.97.1-bookworm-v1`) and mounts
the main stage distribution claim read-only in the init container. Each
pipeline stage has its own distribution PersistentVolumeClaim, declared in
`proxyInfrastructure.distributionClaims` and rendered by the chart:
`forge-main-binaries` (main), `forge-release-candidate-binaries`
(release candidate), and `forge-release-binaries` (release). Promotion
copies qualified binaries main -> release candidate -> release. The mounted
claim exposes an atomically published `latest` symlink. Both trusted startup tools
(`forge-proxy-bootstrap` and `forge-workspace-control`) are staged from
`forge-main-binaries` (`/distribution/current/bin/...`) into an immutable
Pod-local `emptyDir` (`/run/forge-tools`) before startup, keeping the shared
`localhost/forge-base:rust-1.97.1-bookworm-v2` OCI image strictly tool-only.
Each version contains
`<agent>/manifest.json` and a `bin/` tree including `forge-agent-proxy`, `forge-workspace-job`, and
the vendor CLI named for the agent. The manifest records version, agent, and
an array of relative file paths with lowercase SHA-256 digests.

The init container verifies the staged executables on the retained PVC. It
binds a Pod-local symlink to that immutable directory before the runtime starts.
The running container receives the selection and workspace read-only. Credentials
already on the claim stay there. Writer Jobs require separate lease admission.
A missing global target permits reuse of a completely reverified local bundle.
A missing distribution claim prevents Kubernetes from mounting the Pod at all.
Promote the bootstrap and complete role bundle through the protected release
workflow before applying these candidate declarations.

The staged agent can request one reconciliation turn through a Pod-local Unix
socket. The trusted coordinator executes its Pod-local staged binary at
`/run/forge-tools/forge-workspace-control` and uses the same peer-authenticated
K3s PostgreSQL socket as the other Mission Control services. The coordinator
has no checkout mount. Only this helper mounts the database socket and its
per-agent JetStream credential. NetworkPolicy allows the Pod to reach the private
NATS service on TCP 4222 and cluster DNS. The vendor process shares that network
namespace and receives neither credential. Pending orders retain their writer until a trusted Job controller
records both Kubernetes UIDs and the final Pod observation.

### Interactive agent workbenches (Codex & Muse)

While all four agents (`agy`, `codex`, `grok`, `muse`) execute automated work in
isolated headless K3s Jobs, interactive assistants arriving over SSH (`codex`
and `muse`) must never run builds or git trees in host-side clones on Mission
Control. The `forge-agent-workbench` chart and its tracked declarations
(`environments/mission-control/forge-codex-workbench.yaml` and
`environments/mission-control/forge-muse-workbench.yaml`) run persistent single-seat
Deployments (`forge-codex-workbench` and `forge-muse-workbench`) in `cicd` on
`localhost/forge-base:rust-1.97.1-bookworm-v2`:

- Each workbench mounts its own `64Gi` `forge-<agent>-proxy-smoke-workspace` PVC
  subpaths (`/workspace/homelab`, `/workspace/coverage`, `/workspace/home`,
  `/workspace/binaries`) plus read-only `forge-main-binaries` at `/distribution`,
  with `CARGO_TARGET_DIR=/workspace/homelab/src/rust/target` enforced under the
  hourly `forge-cargo-target-gc` reaper ceiling.
- UID and sandbox parity match headless writer Jobs: `codex` runs non-root as
  `1000:1000` with all Linux capabilities dropped, while `muse` runs `0:0` with
  Muse's `bwrap`-compatible container profile.
- `ValidatingAdmissionPolicy` (`forge-<agent>-workspace-pods`) explicitly admits
  ReplicaSet-owned `forge-<agent>-workbench-*` Pods only for
  `proxyInfrastructure.interactiveAgents` (`codex` and `muse`), keeping `agy`
  and `grok` strictly headless-Job-only.

```sh
helm upgrade --install forge-muse-workbench src/resources/deploy/k8s/charts/forge-agent-workbench \
  -n cicd -f src/resources/deploy/k8s/environments/mission-control/forge-muse-workbench.yaml
helm upgrade --install forge-codex-workbench src/resources/deploy/k8s/charts/forge-agent-workbench \
  -n cicd -f src/resources/deploy/k8s/environments/mission-control/forge-codex-workbench.yaml

kubectl exec -n cicd deploy/forge-muse-workbench -c workbench -- /usr/bin/env
kubectl exec -n cicd deploy/forge-codex-workbench -c workbench -- /usr/bin/env
```

### Pod, ReplicaSet, and Job hygiene (`forge-pod-gc`)

Three complementary controls keep K3s object history and container metadata
bounded on Mission Control without external shell scripts:

1. **Deployment ReplicaSet ceiling (`revisionHistoryLimit: 2`)**: every Forge
   `Deployment` template retains at most two inactive `ReplicaSet` revisions so
   rollouts do not accumulate ten historical generations per release.
2. **One-shot Job TTL (`ttlSecondsAfterFinished: 3600`)**: standalone Forge
   `Job` templates (`forge-agent-coverage`, `forge-mac-egress`,
   `forge-mcp-postgres`, `forge-runtime-build`, `forge-runtime-smoke`, and
   `postgres-manager`) declare a one-hour post-completion TTL so Kubernetes'
   TTL-after-finished controller prunes completed and failed Jobs together with
   their owned Pods. Lease-fenced `forge-ws-<lease>` writer Jobs managed by
   `forge-workspace-supervisor` omit `ttlSecondsAfterFinished` so supervisor
   receipt reconciliation remains authoritative.
3. **Hourly terminal-pod reaper (`charts/forge-pod-gc`)**: the pure-Rust
   `forge-pod-gc` binary (`forge-k8s --bin forge-pod-gc`), staged at
   `/distribution/current/bin/forge-pod-gc` on `forge-main-binaries`, runs at
   `45 * * * *` (30 minutes offset from `forge-cargo-target-gc` at `15 * * * *`)
   as unprivileged UID `10083` with namespace-scoped `Role`/`RoleBinding`s
   (`get`, `list`, `delete` on `pods` only across `cicd`, `mission-control`,
   `database`, `mac-egress`, and `kube-system`). It reaps `Failed` pods
   (including orphaned `Init:ContainerStatusUnknown` and `ErrImageNeverPull`
   debris) older than 30 minutes (`1800s`) and `Succeeded` pods older than 1
   hour (`3600s`), never touches `Pending`, `Running`, `Unknown`, or terminating
   pods, and enforces a 2-hour (`7200s`) floor on pods carrying
   `forge.thedevex.com/workspace-lease`.

```sh
helm upgrade --install forge-pod-gc src/resources/deploy/k8s/charts/forge-pod-gc \
  -n cicd -f src/resources/deploy/k8s/environments/mission-control/forge-pod-gc.yaml
```

### Agent coverage jobs

The `forge-agent-coverage` chart uses each agent's retained workspace PVC.
The tracked `forge-*-coverage.yaml` declarations supply the defaults.
Set `crate` and `assignment` in a values overlay for the next batch. The
chart validates the crate against the selected agent's assignments. Use
the same crate for the baseline, implementation, and verification
phases. A baseline job mounts the checkout read-only and runs the
locked offline build, tests, and package coverage with the pinned Rust
toolchain. It records the source and keeps the report and Cargo cache
under `/workspace/coverage` on that agent's PVC. Package jobs include
the extra features selected by workspace dependencies, such as the
client filesystem tests and the MCP test doubles.

The implementation phase clones the assigned branch into a separate
candidate on the same PVC. The native CLI can edit its assigned crate.
Its job uses the declared HTTPS provider addresses and a private in-memory
copy of the provider login files. Use a local values overlay for the
resolved addresses and phase. The verify phase selects the candidate
release, checks the diff and repeats the offline baseline commands.
After a timed-out implementation has stopped, use `resumeCandidate`
with the same agent and crate to continue its existing checkout. The
new job checks the branch and writes to the saved candidate directory.

Use `forge-k8s helm-apply` with a release name of
`forge-<agent>-coverage-<phase>-<run>` in `cicd`. Check builds, tests,
provider execution and the coverage total with `forge-k8s workload-logs
--job` and the appropriate container name. Use `--tail <lines>` to see
more than the default 100 log lines. The coverage container uses
an agent-owned temporary directory so provider state tests can verify its
real filesystem permissions.

The Codex declaration selects workspace scope. Set root-level
`sourceRevision` in the same local overlay to match the proxy checkout.
After the proxy is ready, install `forge-codex-coverage-baseline-<run>`
with the coverage chart. The Job reads the Codex checkout through its
own proxy claim and uses the same offline locked workspace test selection
and PostgreSQL branch fixture setting as the branch coverage ledger.
The Job uses the pod sandbox as PID 1 so orphaned subprocesses from
workspace tests are reaped.
Standalone consumer tests put their nested Cargo builds under
`/workspace/coverage/public-consumer`, beside the instrumentation target.
The text, JSON summary, and LCOV reports remain in `/workspace/coverage`.
The `coverage-total` and `report` containers log the total and JSON summary
respectively. Use a separate release number for each run.

For a one-time delayed assignment, set `startDelaySeconds` in each
phase's overlay. The delay starts when the pod starts, before source or
credentials are mounted for any work container. The chart adds it to
the ordinary Job deadline. Use distinct release names and allow time
for implementation to stop before verification starts. Login always
starts immediately.

### Portal role

The `forge-portal.yaml` declaration pins the binary and matching ABI asset
bundle from the last selected portal release. It mounts the approved
configuration and its individual credential files read-only. The web host
runs with `FORGE_ROLE=portal` and binds `127.0.0.1:8788` on Mission Control.
A TCP bridge in the same pod supplies the existing Cloudflare tunnel origin
on `127.0.0.1:8090`. The host network also lets the portal reach the
existing source agent over mTLS at `127.0.0.1:9443`.

Apply with `forge-k8s helm-apply` using release `forge-portal`, namespace
`mission-control`, chart `forge-runtime`, and the portal environment values.
Verify the asset hashes, session resume, and source inspection through the
local tunnel origin. Check the external Access flow separately. The agent
runner and workers have their own lifecycle.

### CI planning role

`environments/mission-control/forge-ci.yaml` selects `FORGE_ROLE=ci` in
`cicd`. The shared runtime copies `forge-ci-service` from the reviewed main
release and checks its checksum. The `forge-runtime-build` chart selects the
CI build Job with `role: ci`. `forge-k8s runtime-release-stage --role ci --main-action <uuid>`
checks the current protected main receipt, source tree and captured bundle, the
attested registry and build Job, the binary, and the action-specific v2 smoke
receipt before returning release values. The receipt records the smoke Job,
Pod and namespace, successful cleanup and the artifact digest.
Populate `release` before using `forge-k8s helm-render` and
`forge-k8s helm-apply` with chart `forge-runtime`, namespace `cicd` and
release `forge-ci-planner`.

The pod serves `ci.pipeline.plan@1` at `POST /forge/v1/dispatch` on its
loopback listener. The bearer token comes from its own Helm-managed Secret.
The request payload is `{"scope":"branch"}` or `{"scope":"main"}`. The
response gives the ordered gates from the rendered policy. Kubernetes checks
readiness using an authenticated main plan request. `/readyz` checks the
listener. `/health` requires the bearer and reports the service mode.
Planning mode denies verification submissions and has no verifier process,
database mount or Kubernetes API credential.

Use `forge-k8s runtime-release-verify-ci` with the protected
`--main-action`, the matching `--commit`, and the build's `--artifact`
and `--sha256`. Forge resolves the pinned Cargo registry from the existing
native verifier release in `cicd`. It checks the full main result and
reconstructs its captured source bundle in a disposable
namespace. The rebuild must reproduce the artifact digest before Forge
runs the planner smoke. The smoke Job checks the copied binary digest,
HTTP 401 without a token, and the authenticated main plan. Forge confirms namespace removal
before publishing the protected receipt used by `runtime-release-stage`.
It also records a protected attestation binding the rebuilt digest to the
selected build Job.

For a diagnostic smoke in `cicd`, render the same chart with `role: ci`,
`sourceCommit`, `sha256`, `artifact` and the digest-pinned base `image`.
Use release `forge-ci-smoke-<first-eight-commit-characters>`. Remove it
with Forge once the three checks are recorded.

### Native CI retirement note

The legacy `forge-ci-native.yaml`, `forge-ci-preview.yaml`, and `forge-ci-log-retention` declarations (which targeted the retired `localhost/forge-native-ci` image and `/mnt/data/{forge-homelab,homelab-build}` host trees swept on 2026-12-09) have been retired. The policy checksum fixtures under `charts/forge-native-ci/files/` remain tracked for `forge-ci-common` offline policy verification until mechanical `forge-ci` restoration on the single `localhost/forge-base` image lands.

### Mac Mini Stage 1 egress release

`environments/mission-control/forge-mac-egress.yaml` tracks the standing `forge-mac-egress` release in the `mac-egress` namespace for the `mac-mini` egress worker (`tools/macos/install-forge-mac-node`):

```sh
sudo forge-k8s helm-apply --release forge-mac-egress --namespace mac-egress --chart forge-mac-egress --values src/resources/deploy/k8s/environments/mission-control/forge-mac-egress.yaml --config /etc/rancher/k3s/forge-k8s.yaml
```

### MCP and source inspection roles

The `forge-mcp` and `forge-source-agent` declarations use
`forge-runtime` in the `mission-control` namespace. The read-only MCP
server keeps its loopback port `8791`, existing OAuth and presence state,
and PostgreSQL peer identity through the K3s database socket. Its
read-only configuration mount follows updates to the token verifier file.
The source agent keeps its mTLS identity and project snapshot on port
`9443`. Both relays publish only on node loopback, so the Cloudflare
tunnel and the portal keep their current origins.

Use `forge-k8s host-service mcp disable` or
`forge-k8s host-service source-agent disable` at cutover. Verify the
MCP OAuth metadata, authenticated presence, and the source-agent
inspection request using the portal client identity.

### JetStream broker and event relay

The `forge-jetstream` chart declares the private broker in `cicd`. It
uses one file-backed replica, a retained PVC, and separate credentials
for stream administration, publication, task consumption, and release
consumption, plus a separate account and inbox for each workspace coordinator. Forge looks up the broker's private Service and admin Secret
through its Kubernetes I/O client.

```sh
sudo forge-k8s helm-apply --release forge-jetstream --namespace cicd --chart forge-jetstream --values src/resources/deploy/k8s/environments/mission-control/forge-jetstream.yaml --config /etc/rancher/k3s/forge-k8s.yaml
sudo forge-k8s jetstream-configure --file src/resources/deploy/k8s/environments/mission-control/forge-jetstream-streams.yaml --config /etc/rancher/k3s/forge-k8s.yaml
```

The second command verifies the task work-queue, release and declared workspace replay
policies and creates the declared pull consumers. A repeat confirms
matching resources. An incompatible existing configuration is reported
before the affected stream or consumer is replaced.
Task consumer names match full Forge agent profile aliases. A declared
retirement requires zero pending deliveries, acknowledgments and pulls.

The event relay uses the shared Forge runtime role. Start with
[`forge-event-relay-values.example.yaml`](examples/forge-event-relay-values.example.yaml).
The role requires the reviewed main binary and matching protected smoke
receipt for `runtime-release-stage --role event-relay`, the reviewed
PostgreSQL peer and migration configuration, and explicit enrollment of
the task owner in the relay's PostgreSQL scope. The relay acknowledges
publication in PostgreSQL after JetStream stores the message.

M67 reserves confirmed-merge wakeups for the relay under its enrolled owner.
The dedicated FORGE_WORKSPACES stream broadcasts the project and stable event ID.
Each installed coordinator reads its own durable consumer and wakes the same
socket handler used during startup. It acknowledges after its PostgreSQL turn.
Polling still reconciles the durable desired revision when the broker is offline.
The Job admission is a separate step from launching a writer Pod.

A JetStream-enabled worker reads `FORGE_WORKER_JETSTREAM_URL` and its
mounted worker credential directory from
`FORGE_WORKER_JETSTREAM_CREDENTIAL_DIR`. The worker claims the exact
task identified by the notification in PostgreSQL before acknowledging
the delivery. The ordinary PostgreSQL scan handles older queued work
and broker outages.

## Hello-World Proof Loop

1. Build container image from `src/resources/deploy/k8s/containers/forge-hello-service.Dockerfile` (multi-stage Rust builder -> non-root UID 10001 runtime exposing `/hello`, `/healthz`, `/readyz`).
2. Tag the built image and set that tag as `image.tag` in `src/resources/deploy/k8s/charts/forge-hello/values.yaml`.
3. Verify the four test tiers:
   - Tier 1 (`unit_contracts`): validators, argv builders, parsers, `DescribeCommand`, bootstrap & admission rejections.
   - Tier 2 (`component_workflows`): `MemoryProcessClient` + `MemoryFsClient` + `MemoryHttpProbeClient` driving every `forge-k8s` Task.
   - Tier 3 (`static_helm_contract`): static manifest & contract verification (`--ignored` runs real `helm lint`/`helm template` when `helm` is present).
   - Tier 4 (`live_k3s_smoke`): `#[ignore]` live cluster smoke gated by `FORGE_K8S_LIVE_SMOKE=1` with isolated timestamped namespace and confirmed cleanup.

### Release source promotion

After schema 79, the publication worker can advance the release ref for a
registered repository. Enable source observation in the worker and apply
`environments/mission-control/forge-release-ref-access.yaml` through the
reviewed Forge PostgreSQL management workflow. The declaration requires
the existing observation and post-merge verification grants. The writer
uses its existing scoped GitHub identity. It records its attempt before
submitting a create-only or fast-forward request, then reads the exact
upstream ref before queuing a build. A lost response is recoverable on
the next observation. The build order identifies the source, tree and
protected main receipt. Role artifact activation has its own admission.

The Mission Control broker issues each release consumer a separate
`forge-jetstream-release-<role>` Secret. A release role can pull and
acknowledge its own durable, and can receive replies on its own inbox
prefix. The chart retains existing Secrets across upgrades. The release
roles in the stream declaration correspond to the broker chart's
`files/release-roles.json`. Configure each service with its own role
identity when enabling its subscriber.

The broker's Secret in `cicd` supplies the password for each role.
The chart projects only that role's credential into its runtime namespace.
Portal, MCP and the source agent use `mission-control`, pg-proxy uses
`database`, and CI uses `cicd`. A release subscriber Pod uses
`app.kubernetes.io/name=forge-release-<role>` and
`forge.thedevex.com/release-consumer=<role>`. Its dedicated network policy
permits the broker on TCP 4222 and cluster DNS. Projected credentials do
not confer an activation or publication grant.
