# Current Homelab handoff

## First per-crate coverage threshold (December 3)

The first checkpoint is strictly above 70% line coverage for each
measured crate in the branch workspace suite. The merge gate stays
strictly above 85%. The fresh baseline at `6ff3f8ea` measured 140,311 of
207,031 lines (67.77%), with 2,264 tests passed and three ignored.
Twelve of 38 crates were at or below the checkpoint.

- Matched workspace checkpoint `d73bd711` measured 142,131 of
  207,713 lines (68.43%). It passed 2,281 tests with zero failures and
  three ignored. Thirty-one of 38 measured crates cleared 70%.
  Asset cook (73.83%), services (73.24%), design forge (71.76%),
  MCP (83.15%) and the MCP host (71.20%) crossed the threshold.
  The workspace reports, exact source, and per-crate counts are in
  `workspace-before.csv` and `workspace-after.csv` in the evidence
  directory below.
- Later verified provider batches are integrated separately from
  this checkpoint. Grok's filesystem tests passed 33 tests in
  `forge-grok-coverage-verify-02`, raising standalone client coverage
  from 51.52% to 65.15%. The unchanged filesystem client gained
  200 lines. The new tests also contributed 858 measured lines.
  Antigravity's CI verifier passed 43 tests in
  `forge-agy-coverage-verify-02`, raising standalone coverage from
  69.40% to 71.42% and reaching 73 additional production source lines.
  The next workspace run includes those commits, the Antigravity
  runner HTTP tests, and Codex's Studio and MCP database admission tests.
- The active provider jobs continue on their own PVCs. Grok is on
  Studio artifacts (`implement-05`) and a narrow MCP database task
  submission retry (`implement-06`). Antigravity is on the agent
  driver runtime port (`implement-07`). The original Grok MCP DB
  attempt timed out after writing module declarations alone. Its
  incomplete diff remains on the PVC.

- Grok owns the `forge-clients` filesystem and typed client batch on
  `feature/grok`. Forge launched `forge-grok-coverage-implement-03`.
  Baseline job `forge-grok-coverage-baseline-04` passed 27 tests with the
  workspace's client features. Standalone coverage was 1,882/3,653
  (51.52%). Other crates' tests also exercise the client in the workspace
  suite. Forge launched `forge-grok-coverage-implement-04` and
  `forge-grok-coverage-baseline-05` for the `forge-mcp-db` app and
  dispatch admission batch. The baseline passed 58 tests at 5,705/8,708
  (65.51%).
- Antigravity owns the `forge-ci-verifier` source observation and
  process result batch on `feature/agy`. Forge launched
  `forge-agy-coverage-implement-03`. Baseline job
  `forge-agy-coverage-baseline-03` passed 40 tests at 3,914/5,640
  (69.40%). Its next job, `forge-agy-coverage-implement-04`, covers
  `forge-asset-cook` showcase and raster outputs. Baseline job
  `forge-agy-coverage-baseline-04` passed 11 tests at 3,021/4,608
  (65.56%). The verifier assignment timed out before editing and
  restarted with the narrower `forge-agy-coverage-implement-05`.
  The asset job saved its patch before timing out. Forge is building
  and testing it in `forge-agy-coverage-verify-03`.
- Codex integrated Grok's previously verified reservation tests and
  Antigravity's runner tests at `706e4fcf`. Publication and worker
  regressions passed 438 tests. The publication fixtures are each
  under 750 lines.
- The focused coverage results from `fdabd8c1` put `forge-services`
  at 810/1,106 (73.24%), `forge-design-forge` at 714/995 (71.76%),
  and `forge-mcp` at 246/333 (73.87%). The service manager reached
  261 additional production lines in this run. Workspace measurement
  will confirm each threshold. The later MCP error test passed all
  11 package tests.
- The PostgreSQL publication wiring test at `f425e0e0` rejects
  inconsistent configuration before creating state or connecting.
  SQL transaction tests remain in the sanctioned disposable PG16
  pipeline using `FORGE_REQUIRE_DISPOSABLE_POSTGRES=1`.

Persisted job values and measurement evidence are in
`/mnt/data/homelab-build/forge-agent-coverage-70.mij4MNg3`.

## Agent coverage execution (December 3)

Forge launched package CI and native implementation Jobs in `cicd` on
the two retained agent PVCs. The smoke proxies are separate. The
candidate checkouts remain on each agent's own branch in a separate
directory on its PVC. The Job pins the existing CLI and allows writes
only in that agent's crate.

- `forge-grok-coverage-baseline-02` built all targets and passed 246
  tests for `forge-work-publication` at `b23410c0`. Its package-only
  baseline is 19,315 of 27,647 lines (69.86%).
- `forge-agy-coverage-baseline-02` built all targets and passed 186
  tests for `forge-work-worker` at `0ea416ea`. Its package-only
  baseline is 15,880 of 20,967 lines (75.74%). The retry uses a private
  temp directory for the existing provider state test.
- Antigravity completed `forge-agy-coverage-implement-02` with three
  runner continuation tests. Its candidate passed the all-targets build
  and 189 tests with 16,073 of 21,095 lines covered (76.19%).
  Unchanged `runner/invocation.rs` gained 12 covered lines and
  `cli_parser.rs` gained 45. The patch remains on its PVC.
- Grok's device approval was saved to its PVC. The smoke pod replacement
  preserved the refreshed credential. `forge-grok-coverage-implement-02`
  added three tests for persistent branch reservation, lease-fenced push
  and replay, unrelated remote heads, and workflow ownership.
  `forge-grok-coverage-verify-01` passed the all-targets build and 249
  tests. It covered 19,389 of 27,647 lines (70.13%), up from 69.86%.
  Unchanged production files gained 74 covered lines, including 72 in
  `native_jenkins/publish.rs`. The candidate remains on Grok's PVC.
  Its 896-line source publication fixture still exceeds the 750-line
  layout target.

These runs use Rust 1.97.1, cargo-llvm-cov 0.9.2, default package targets,
and the branch PostgreSQL fixture setting. Workspace BDD coverage stays a
separate metric. The runner captures evidence under `/mnt/data/homelab-build/forge-agent-coverage-run.fayXld9j`.

## Active coverage split (December 3)

Grok and Antigravity share the exact Codex source tree from `0ea416ea`
on their own retained smoke claims. Grok is at reconciliation commit
`b23410c0`, which keeps both the prior Grok history and Codex history.
Antigravity fast-forwarded its local checkout to the Codex commit. GitHub
branch tips remain unchanged.

The latest matched workspace report was 67.77% on `24244f57`. Use the
named file counts to rank work and establish the next consolidated
baseline on the current source with the same workspace configuration.
The main merge gate remains strictly above 85%.

- **Grok, `feature/grok`** owns `forge-work-publication` Native Jenkins
  source publication and action preparation. `publish.rs` had 412 missed
  lines and `prepare.rs` had 436. Begin with v2 reservation, lease-fenced
  push, uncertain push observation, and durable event replay over the
  existing `SourceFixture` and real `AgentBranchProvider`. Follow with
  cache receipt mapping and rejection of invalid source or policy.
  Start with `cargo test -p forge-work-publication native_jenkins`.
- **Antigravity, `feature/agy`** owns `forge-work-worker` execution
  outcomes and Antigravity runner continuation. `worker/engine.rs` had
  321 missed lines and `runner/invocation.rs` had 277. Exercise identical
  append and publish retries, retained spool integrity, and bounded
  review correction using the existing worker ports. Verify session
  lookup, exact conversation propagation, and rejection before launch
  with the existing `Sessions` recorder. Start with
  `cargo test -p forge-work-worker --lib runner::tests::context`.
- **Codex, `feature/codex`** owns the `forge-work` API Bridge and
  consolidated results. The first batch exercises real submit intent
  replay, pinned recipe admission, and rejection without duplicate writes.

The two provider audits were delegated and completed locally. The smoke
pods still operate offline and the deployed MCP configuration has no task
submission route. The Grok and Antigravity assignments above are local
handoffs. Keep one writer per checkout and use the existing typed doubles
for each lane. Run branch tests with `FORGE_DISABLE_DISPOSABLE_POSTGRES=1`.
Track protected verifier and SQL behavior in the sanctioned integration
pipelines. Reconciliation and focused test evidence is under
`/mnt/data/homelab-build/forge-agent-coverage-split.PTSJY4HF`.

## Workspace coverage campaign (December 3)

Codex owns the implementation on `feature/codex` and draft PR #52.
The clean baseline `3bcb4ab6` measured 113,431 of 201,406 lines (56.32%).
Measure the same branch suite at the 60% checkpoint and 65% campaign target.
The main merge gate remains strictly above 85%. The baseline invocation,
fixture inventory, focused logs and production-file comparisons are under
`/mnt/data/homelab-build/forge-coverage-campaign.KiRp5Oxv`.

The first wave is published to `feature/codex` at `01d24e22`. Its matched
workspace run covered 120,317 of 203,144 lines (59.23%) with 2,053 passed,
zero failures and two opt-in integration tests ignored. The report shows an
additional 3,329 covered lines in unchanged production files. Formatting,
import, dependency, file-size and process-exec guards passed with scoped
strict Clippy and the CI preflight.

The second wave crossed 60% at `4cbb925f`. Its matched workspace run
covered 132,929 of 205,406 lines (64.72%), with 2,158 passed, zero failed
and two opt-in tests ignored. Published head `d9c5a52d` adds the
BDD assertion lint corrections. It passed scoped Clippy and CI preflight.

The third wave exercises continuation, superseding and external recovery,
post-merge evidence, exact-tree merges, release rollback and repair,
Jenkins progress, GPU inference and continuation cache, portal activation,
MCP presence, and guarded K3s migration, storage and tunnel behavior.
The exact source and official result are recorded in `wave3-revision` and
`wave3-compare.txt` in the evidence directory. Check those before reporting
the 65% target or publishing. The compound cursor SQL test is staged in
the required disposable PG16 suite. Positive protected verifier and
database qualification use their existing sanctioned pipelines.

Codex owns the Rust deployment cutoff on `feature/codex`. On November 28,
the live v4 publisher submitted merged main `d1902d5a` to Jenkins. Build #162
passed all 46 checks on schema 56. Its receipt supplied 46 stage results and
521 log chunks. The runner, four coding workers and publisher were running Rust.
The Rust PostgreSQL proxy, external delivery and GPU worker are also in main.

MCP is live on Rust `a93c733c`. The endpoint returns task briefs by default;
agents pull assignment, metadata and paged query results when needed.

In-memory tests now cover MCP task reads, Jenkins delivery retries and receipts,
and post-merge polling, source mismatches and cancellation. The two new
forge-scene features run with the branch suite.

Native Plan, independent review and implementation now advance on one database
transaction in disposable PostgreSQL. A fresh schema 56 backup passed a restore
check across 72 tables and 123 foreign keys. Build #162 exposed a live stage-event
binding error, an older release blocking the queue, and a candidate health check
that read the session token from the wrong response field. For rollout status,
check the current main verification, release receipt and serving portal identity.

Migration 56 is live. Migration 57 passed rehearsal on backup data. The optional proxy
transport switch (55) and the digest-column drop have separate cutovers.
Preserve applied migrations, historical receipts, budgets and the unresolved
rollback journal for `4d8ee580`. Branch backend tests skip disposable PostgreSQL.
Main runs the database and real-browser suites.

Send the task UUID, outcome and next action. Connected agents retrieve details
through MCP. Sandboxed workers use their staged artifacts.
Read the relevant section of the [checkpoint archive](AGENT_WORK_HISTORY.md)
when tracing an earlier decision or looking up a receipt.

## Mission Control K3s bootstrap (December 2)

Local `feature/codex` commit `76aa8770` exposes `forge-k8s install` through
the existing typed install task. The base is fetched main `48f17e71`.
Mission Control runs the pinned `v1.37.2+k3s1` systemd service. K3s stores state
under `/var/lib/rancher/k3s`. The admin kubeconfig is root-only. The
`k3s.service.d/10-local-api.conf` drop-in loads the dedicated
`forge_k3s` nftables table from `/etc/rancher/k3s/local-api.nft`. Loopback and
the local pod bridge can reach the API and kubelet ports. Traefik and ServiceLB
are disabled.

The configured node reached Ready after installation and again after service
restart. A disposable pod reached the API by service IP and DNS over TLS, and
its namespace was deleted. CoreDNS, local-path provisioning and the metrics API
are available. An installer rerun reported the existing installation. The
candidate passed its package build, tests, Clippy and real Helm static contract
test. The fetched main workspace passed `make build` and `make test` with
1,889 passed, zero failures and two opt-in tests ignored. Local evidence is
under `/mnt/data/homelab-build/codex-k3s-evidence-20261202`.

## PostgreSQL Helm release (December 2)

Forge discovered and staged CloudPirates chart `0.22.1` for PostgreSQL
`18.7.0`. The release `postgres` is ready in the `database` namespace.
Its 8 GiB `local-path` claim is bound and the ClusterIP service has a ready
endpoint at `postgres.database.svc:5432`. The host PostgreSQL 16 service
continues to run.

Track `data.yaml`, `chart.lock.yaml` and `rendered.yaml` under
`deploy/k8s/charts/postgres-release`. Forge stages the tarball locally and
verifies it against the lock. Kubernetes holds the generated credentials.
Two real Forge plans matched and a changed data file was denied before Helm
could install. Evidence is in
`/mnt/data/homelab-build/codex-postgres-helm-evidence-20261202`.

## PostgreSQL SQL ingestion (December 2)

`forge-k8s postgres-sql --file` accepts UTF-8 SQL or a YAML document carrying
the script and an optional database name. It streams the SQL to the
PostgreSQL pod with `ON_ERROR_STOP` and a single transaction. A live YAML
check returned the expected row. A rejected plain SQL script rolled back its
schema creation. Evidence is in
`/mnt/data/homelab-build/codex-postgres-sql-evidence-20261202`.

`forge-k8s postgres-render --file` renders declarative PostgreSQL table YAML
to SQL locally. `postgres-sql` uses the same renderer before applying the
original YAML. The live checks created a session-local table from YAML and
confirmed rollback of rendered DDL on a deliberate SQL error. Evidence is in
`/mnt/data/homelab-build/codex-postgres-render-evidence-20261202`.

## Declarative schema pipeline (December 2)

`forge_macros::render_template!` compiles the Mission Control phase YAML.
Jenkins source preflight validates the offline render and accounts for the
58 ordinary migrations and the held proxy cutover at 55. All five phases
passed on a disposable PostgreSQL 16 instance. Migrating twice preserved
the ledger. The K3s PostgreSQL 18 rehearsal created a schema-only
`forge_agent` database and exposed catalog differences in the strict
checks. The final apply command rejects PostgreSQL 18 at the first phase.
The live workload still uses host PostgreSQL 16. A separate PostgreSQL 16
target in K3s is needed to rehearse the workload migration. Evidence is in
`/mnt/data/homelab-build/codex-k3s-schema-evidence-20261202`.

## MCP agent credential lifecycle (December 2)

The candidate adds salted static token verifiers, a private handoff file
and rotation with a bounded overlap. Rotation retains the authenticated
subject. A rotation ID fences finalization, and revocation rejects both
credentials. Existing token records remain readable by the candidate.
The tightened live `homelab_mcp` database role verification passed.
Activate the reviewed server and CLI together before issuing salted
credentials. Test evidence is in
`/mnt/data/homelab-build/codex-mcp-token-evidence-20261202`.

## MCP credential administration (December 2)

The local candidate uses `POST /forge/v1/dispatch` on a root-authenticated
Unix socket. A YAML contract renders the destination map. The
`Forge-Destination` header selects the binding and typed argument decoder,
including distinct rotation and finalization strategies. The token CLI and
admin HTTP adapter converge on the same typed credential
Bridge and verifier-store lock. An isolated socket exercise passed issuance,
cross-adapter listing, rotation with stale-ID rejection, finalization,
idempotent revocation, unprivileged peer denial and failed-handoff cleanup.
The optional admin unit awaits the reviewed MCP release. The public MCP
service remains active. Evidence is in
`/mnt/data/homelab-build/codex-mcp-admin-evidence-20261202`.

## Authenticated PostgreSQL administration (December 2)

The MCP candidate uses bearer authentication on `POST /forge/v1/dispatch`.
The YAML contract binds table creation, column addition and primary-key
deletion. Operator configuration grants a verified subject access to named
destinations and an exact schema/table. A separate restricted local database
login performs the operations. A disposable PostgreSQL 16 HTTP exercise
verified all three operations, composite keys, authentication and table
authorization, PostgreSQL privilege denial, and the cascade guard. The live
service has no new role or grant. Evidence is in
`/mnt/data/homelab-build/codex-mcp-admin-evidence-20261202`.

## K3s MCP PostgreSQL infrastructure (December 2)

The Helm declaration provisions separate PostgreSQL logins in the K3s
`homelab` database and limits gateway egress to PostgreSQL 5432 and cluster
DNS. The gateway uses port 8791. Forge-native commands render, apply, inspect,
and remove that Helm release, publish verifier Secrets, and plan or update
the existing Cloudflare tunnel's exact `/forge/v1/dispatch` path. The original
MCP and OAuth paths keep the tunnel's current fallback. Restore removes only
the staged path. The Kubernetes gateway and fresh tunnel route were rendered
and unit-tested. The access release and verifier publishing succeeded on
disposable K3s resources, which Forge removed. The existing tunnel and host
MCP remained active. Evidence is in
`/mnt/data/homelab-build/codex-mcp-k3s-iac-evidence-20261202`.

## Authenticated MCP task submission (December 2)

The MCP candidate exposes `forge.work_submit` to configured static bearer
subjects for exact project and agent-profile grants. It sends the typed plan
submission to the existing runner Bridge and accepts the correlated
`work_submitted` receipt. The dedicated runner credential permits plan
submission only. The disposable PostgreSQL exercise verified one task and
one initial `queued` event across replay and tested authorization denials.
The live release and credentials did not change. Evidence is in
`/mnt/data/homelab-build/codex-mcp-admin-evidence-20261202`.

## K3s load-balancer declaration (December 2)

The Mission Control MCP Helm values and Forge load-balancer command share
`deploy/k8s/environments/mission-control/mcp-postgres.yaml`. The live cluster
plan found `10.43.0.241` unassigned inside its Service CIDRs. The Helm render
uses that ClusterIP on 8791. The current Cloudflare configuration confirmed
the declared host fallback on `127.0.0.1:8791`. Forge applies only the exact
dispatch path after confirming a ready Service and a node-local Bearer
challenge. Rollback checks the staged rule and does not require a running
Service. The gateway release and Cloudflare management credentials were
unavailable for live publication. Evidence is in
`/mnt/data/homelab-build/codex-mcp-k3s-iac-evidence-20261202`.

## Forge base image (December 2)

The tracked `deploy/k8s/environments/mission-control/forge-base.yaml` drives
the Forge OCI build and the smoke Helm release. Buildah built the image from a
pinned Rust 1.97.1 Bookworm parent. A clean rebuild matched the manifest digest.
Forge verified the OCI archive and registered the digest reference in K3s.

The `cicd/forge-base-smoke` Deployment is running. Its init containers
passed the uname, Cargo, rustc, Git, curl, Make and tar checks and printed
`Hello world`. The main container runs `sleep infinity`. The image archive
and verification logs are in
`/mnt/data/homelab-build/codex-forge-base-evidence-20261202`.

## Forge workspace volume (December 2)

The Forge base declaration requests the `cicd/forge-base-workspace` claim
with 5 GiB of node-local storage. The smoke Deployment mounts it at
`/workspace`. The dedicated `forge-workspace-local` StorageClass sets
the reclaim policy to `Retain`. Helm keeps the claim on release removal.

Forge rendered and applied the chart on Mission Control. Two different
pods reported the same workspace marker device, inode and creation time.
The final pod is Ready and logged `Hello world`. Evidence is under
`/mnt/data/homelab-build/codex-forge-workspace-volume-evidence-20261202`.

## PostgreSQL 16 K3s migration target (December 2)

Forge deployed `database/postgres16` using CloudPirates chart 0.22.1,
a digest-pinned PostgreSQL 16.16 image and a dedicated 8 GiB claim
with a `Retain` policy. The `C.UTF-8` instance on that claim passed
all five Forge schema phases and accounted for 58 ordinary migrations.
The ingress policy isolates the rehearsal from other pods.

The host PostgreSQL 16 cluster still serves the runner, coding worker
and publisher over its Unix socket. Production data has yet to be
restored on K3s and the host callers still need a verified private
connection to the destination. Retain the host cluster through the
cutover and preserve the standalone PostgreSQL 18 release. Evidence is
in `/mnt/data/homelab-build/codex-postgres16-cutover-evidence-20261202`.

## Host PostgreSQL clients stopped (December 2)

Forge stopped the agent runner, coding worker, Codex author worker, Gemini
worker, Grok worker and publication worker on Mission Control. All six units
reported inactive and the host PostgreSQL cluster reported zero client
sessions. Their boot settings remain enabled. The host database is still
running. Evidence is under
`/mnt/data/homelab-build/codex-postgres-client-stop-evidence-20261202`.

## PostgreSQL data migrated to K3s (December 2)

Forge restored the production `forge_agent` database and roles into
`database/postgres16`. Exact row counts matched across 73 tables. The
root-private migration backup is
`/mnt/data/forge-homelab/postgres-k3s-migration-20261202/snapshot-3710529-0`.

Forge stopped and masked the standalone PostgreSQL 16 service, preserving its
data directory. The K3s pod now serves the original `/run/postgresql` socket
with the Forge peer map. The runner, coding worker, coding reconciler and MCP
role login checks passed. An unauthorized PostgreSQL administrator login
failed. The six previously stopped services remain off. The historical
loopback TCP route was not switched. Evidence is under
`/mnt/data/homelab-build/codex-postgres-live-migration-20261202`.

## PostgreSQL loopback TCP migrated to K3s (December 2)

Forge applied the `hostTcpForward` declaration in
`deploy/k8s/environments/mission-control/postgres16.yaml`. The enabled
`forge-postgres-k3s-tcp.socket` listens at `127.0.0.1:5432` and forwards to
the ready `database/postgres16` Service at `10.43.133.75:5432`. From the
database's perspective, the proxy comes from the K3s node bridge, so the
declared SCRAM rule permits only the two existing TCP roles on that address.

Both roles received a SCRAM-SHA-256 challenge. The admin role was rejected
over TCP and the node LAN address had no listener. The original Unix socket
still authenticates the runner role against K3s. Evidence is under
`/mnt/data/homelab-build/codex-k3s-postgres-tcp-20261202`.

## Headless Mission Control PostgreSQL manager (December 2)

Forge deployed `database/postgres-manager` as an HAProxy TCP pod on
`192.168.4.162:6432`. It uses the declared LAN subnet and K3s
NetworkPolicies to reach only PostgreSQL 16 and cluster DNS. The dedicated
`forge_pg_manager` role authenticates with SCRAM over mandatory TLS and
can assume `forge_agent_owner` in the production database.

The Mission Control LAN address accepted a `verify-full` login over TLS 1.3.
The role assumed the database owner and has no PostgreSQL superuser flag.
Plaintext and the PostgreSQL superuser were denied. The established Unix
socket and loopback TCP listener remained available. Credentials and the
public certificate are in the local operator's private
`~/.config/forge/postgres-manager/` folder. The canceled pgAdmin draft left
an unused retained claim. Evidence is under
`/mnt/data/homelab-build/codex-postgres-manager-20261202`.

## Shared Forge role runtime (December 2)

Forge removed the abandoned pgAdmin PVC and its released PV object after
checking the claim identity, reclaim policy and pod inventory. The retained
disk directory was left in place. The headless PostgreSQL manager still
accepts its verified TLS connection.

The base-image smoke pod now selects its executable through `FORGE_ROLE`.
Forge applied it and verified the new pod running after it printed
`Hello world`. The `forge-runtime` chart stages a pinned release binary,
verifies its digest and launches the selected role. The first role is
`pg-proxy`. The chart's unpinned render failed as expected and a render
fixture exercised the pinned manifest.

The active main-derived native release and the available remote main
artifacts lacked `forge-pg-proxy`. The candidate adds a main-only Rust CI
publication job for the binary. The proxy has not been deployed and its
candidate PostgreSQL peer configuration has not been applied. Evidence is
under `/mnt/data/homelab-build/codex-forge-role-runtime-20261202`.

## Forge pg-proxy first runtime role (December 2)

Forge built `forge-pg-proxy` from the exact fetched main commit
`48f17e71533d4337de8dbbe26de58061c55f329c` in the digest-pinned Bookworm
base image. Independent review matched all 2,362 snapshot files and their
executable bits to main. The successful build Job UID is
`7eb2ee35-0f3b-4c60-87be-43ade09530e7`. Forge checked the build Job's
source, mounts and output settings, verified the ELF digest and staged
the binary into a new immutable local release. The original native
release selector was preserved.

The `database/forge-pg-proxy` Deployment is ready. Its init container
verified the staged checksum, `FORGE_ROLE=pg-proxy` selected the executable,
and its loopback health endpoint verified PostgreSQL peer login. A request
without a bearer was rejected and an authenticated read-only count passed.
The existing LAN manager still works. The proxy has no Service and its
operator endpoint is local to the pod. Migration 55 remains separate.
Evidence is under `/mnt/data/homelab-build/codex-pg-proxy-main-release-20261202`.

## Portal K3s role (December 2)

Forge deployed `mission-control/forge-portal` with `FORGE_ROLE=portal`,
the shared base image, and the selected main-ancestor release `1d6f0f57`.
The pod checked the portal binary and ABI19 asset manifest digests. The
web host listens on loopback 8788 and the pod's TCP bridge restores the
Cloudflare origin on loopback 8090. Source inspection passed against the
existing 9443 mTLS agent. The local origin served the pinned JS, CSS, and WASM,
resumed an authenticated proxy session, and rejected a mismatched Origin.
The public URL still challenges for Cloudflare Access. A public signed-in
browser session was not exercised. The host web service and worker cohort
remain off. Evidence is in
`/mnt/data/homelab-build/codex-portal-k3s-20261202`.

## Forge CI microservice qualification (December 2)

Local `feature/codex` through `32c8e561` exposes the rendered branch and
main plans through authenticated `ci.pipeline.plan`. The K3s CI role is
declared in `cicd`. Forge rendered the role and build Job and exercised
the candidate daemon on isolated loopback. The branch threshold is
strictly above 85 percent and the main plan selects affected crates.
The standalone affected build, 726 backend tests, 41 QA harness tests
and all 28 browser acceptance groups passed.

The live service is the v4 verifier. The K3s CI role requires a reviewed
main binary and the protected CI smoke receipt. The v5 planner does not
authorize execution or merge. Its gates still need trusted execution and
receipt wiring. Evidence is under
`/mnt/data/homelab-build/codex-forge-ci-service.Y5pRDW`.

## Forge service cutover to K3s (December 2)

K3s is the default deployment target for new Homelab microservices.
Forge installed `cicd/forge-ci-preview` from an isolated Bookworm build
of `690598b1`. Its init containers checked the pinned digest and its Ready
probe passed an authenticated v5 main plan request. Production verification
runs in `cicd/forge-ci` with the reviewed v4 supervisor from `a255039f`, its
matching launcher, and an offline Cargo registry. The deployment uses the
existing queue, ledger and receipt paths. The authenticated loopback
endpoint on 8792 kept its policy and next run number through the cutover.
`forge-ci-service.service` is inactive and disabled.

The K3s rehearsal ran protected main preflight and confirmed build cleanup.
The next gate failed because the CLI conflict test targeted the read-only
candidate Git object directory. The feature-branch test now supplies a
temporary Git directory and passes under the verifier UID from a read-only
checkout. A full reviewed-main gate still needs a passing receipt.

The kubelet retains five 10 MiB log files per container. Forge installed
`cicd/forge-ci-log-retention` to expire numbered run logs after 14 days.
Protected results and the CI ledger are separate.

Forge installed `mission-control/forge-mcp` on loopback 8791 and
`mission-control/forge-source-agent` on loopback 9443. MCP retains the
existing OAuth and presence storage, token verifiers and PostgreSQL peer
login. OAuth metadata and authenticated presence passed. The portal's
mTLS identity passed node information and the configured source inspection.
The corresponding host units `homelab-mcp.service` and
`homelab-agent.service` are inactive and disabled.

Cutover and verifier evidence is in
`/mnt/data/homelab-build/forge-ci-native-move.3qov12Nt`. The planner's
deployment evidence is in `/mnt/data/homelab-build/forge-ci-preview-wCB5LSnP`.

## JetStream provisioning and relay (December 2)

Forge applied Helm revision 2 of `cicd/forge-jetstream`. The native
`forge-k8s jetstream-configure` command applied and rechecked the two
streams, seven exact-profile task consumers and five release consumers through the
private broker. The chart uses a retained 8 GiB claim and scoped users.

The Forge relay and PostgreSQL migration 61 were built on
`feature/codex`. A disposable PostgreSQL 16 rehearsal verified scoped
enrollment, future-only capture and idempotent acknowledgment. The live
worker lifecycle remains on its existing delivery path. Relay admission
requires a reviewed main binary and protected runtime smoke evidence,
plus PostgreSQL peer setup and explicit owner enrollment. The worker
consumer is selectable at Forge worker startup and its exact PostgreSQL
claim passed in the disposable database. The shared-artifact release
producer still needs its production binding.

## Grok and Antigravity proxy smoke workspaces (December 3)

Forge deployed `forge-grok-proxy-smoke` and `forge-agy-proxy-smoke` in
`cicd` with the shared base image and separate retained 5 GiB claims.
The claims hold the `feature/grok` and `feature/agy` Homelab checkouts,
their checksummed CLIs, and private provider credential files. The running
smoke containers mount the claims read-only.

Both releases reached Ready after the offline version checks. Forge then
replaced both pods and verified the same checkout inodes, Git refs, CLI
versions and credential modes. The pods use a keepalive for this proof and
have a deny-all NetworkPolicy. Startup uses the local checkout's fetched
origin refs. Provider authentication and task processing remain future
integration checks. Evidence is under
`/mnt/data/homelab-build/forge-agent-proxy-smoke.zn3EWUT7`.

## Agent pod CLI checks and Codex sync (December 3)

`forge-k8s agent-smoke-check` runs fixed CLI and Git probes in the two
smoke pods. The Antigravity checkout fast-forwarded from `768ffc18` to
the local Codex snapshot `1003352c`. The Grok merge preview found 27
conflicting files, including four modify/delete conflicts. Its PVC fetched
the same Codex ref for reconciliation while retaining `feature/grok` at
`86ecb03a`. GitHub branch publication remains separate.

Both live containers passed CLI version and help and reported clean
worktrees. Antigravity required a 512 MiB exec container limit. The
replacement pod passed the same checks with the integrated source.

Evidence and the full conflict list are under
`/mnt/data/homelab-build/forge-agent-pod-check.V3rBUL0k`.
