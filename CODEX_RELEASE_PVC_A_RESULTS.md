# Release PVC sub-slice A

Implemented on `feature/codex` from the checkout's `origin/main` at `5e4142261`. The checkout was attached to the assigned branch at the same commit without changing pre-existing checkout files. The implementation commits are `4a43c5ed3` for the builder and PVC publisher, `5345af531` for dispatch and delivery, `c8d4c7687` for Helm, and `756afac7a` for the Forge Scene cases.

## Build and ABI

- The `forge-release-publisher` Job builds the configured native binaries and shared-library targets with Cargo `--release --locked --offline`. The artifact stage selects thin LTO and uses bounded process I/O. The existing Forge asset compiler builds and checks the Portal and IDE web app, Studio, and the Scout playtest that uses `forge-playtest-web`.
- The native claim holds `bin/`, `lib/`, `abi/abi.json`, and the complete manifest. The web claim holds the immutable `web/portal/` and `web/studio/` directories. Both directories carry the complete generated web tree so entry points can resolve their shared worker glue and assets.
- The ABI descriptor records the compiler and target, compatibility epochs, wire versions, Portal ABI contract digest, library SONAMEs and SHA-256 of sorted dynamic exports, and coupled roles. The Portal ABI digest binds the source of the conformance probe that the existing release asset build runs. The default target list declares no native plugin library. The operator supplies reviewed shared-library targets when shipping native plugins, and the offline build fixture exercises the configured ELF library path.

## Atomic selection and delivery

- The writer holds a claim-local file lock, stages on each claim, syncs complete trees, and renames them into immutable `releases/<version>` directories. The native version's `web` link identifies the exact version on the second claim. The publisher reads back and hashes every artifact, the complete manifest, and the selector metadata before it changes the selection.
- `latest` changes with one same-directory rename of a relative symlink. `latest.json` resolves through that same selector to version-local metadata. A reader that pins the version can hold it across later publications. The corruption scenario injects different web bytes at read-back and confirms that the prior selector and broker event count stay intact.
- The post-flip client calls `POST /forge/v1/dispatch` with destination `release.bundle.publish` and contract version `1`. The runner admits only the dedicated publisher credential. It stores the exact manifest bytes and a release-ready wakeup together through `PgKernelStore`. The existing `PgKernelOutbox` relay delivers the wakeup to `FORGE_RELEASES` on `forge.releases.ready`. The publisher journals confirmed acceptance, and an ambiguous response can be retried with the same logical publication identity.
- The broker payload carries `schema_version`, `kind` equal to `release.bundle.publish@1`, `event_id`, `version`, `promotion_seq`, `commit`, `abi_epoch`, `manifest_sha256`, and the `roles` list. The role-to-file slice index lives in the manifest addressed by `manifest_sha256`. The BDD uses the real release admission and outbox relay with an in-memory kernel and broker double. It checks the selected files at announcement time and verifies that losing the acceptance response yields one broker event for the new version.

## Helm and operator rollout

- Only the publication container mounts `forge-release-binaries` at `/global-release` and `forge-release-web` at `/global-release-web`, and only that container receives the dispatch credential. The build stages use a read-only source snapshot and an isolated output directory. The Job uses the tool-only local Forge base, a bounded lifetime and cleanup TTL, and no Kubernetes service account token.
- For rollout, provision both writable claims for the publisher UID, mount readers at the same paths with read-only access, and verify file locks, symlink rename, and sync behavior on the selected K3s storage class. Provide the admitted release snapshot, its promotion sequence, the isolated pre-populated Cargo cache and target directory, the reviewed ABI policy, and a Forge base with the pinned Rust toolchain, WASM target, Node, and ELF utilities. Provide the runner's `release-publish.token` credential and corresponding Job Secret, route HTTPS dispatch to the reviewed runner, and qualify the PostgreSQL kernel and JetStream relay with the same owner scope.
- The complete optimized shipping build in the Forge base Job, actual PVC mounts, and the real PostgreSQL-to-JetStream delivery were not run. This pod did not provide the provisioned release Job or protected services. Offline tests covered the build command and ABI inventory with scripted process I/O, publication with local directories and injected read-back corruption, and delivery through the kernel and relay doubles.

## Gates

- Rust 1.97.1 `cargo test --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s` passed. 142 passed, 0 failed, 21 opt-in tests ignored by the default command.
- `cargo test --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --test release_publisher_chart -- --include-ignored` passed both tests with real local Helm, including the publisher render, rejection outside `cicd`, and the legacy single-role render.
- `cargo test --manifest-path src/rust/authoring/Cargo.toml -p forge-scene --test bdd_release_pvc_distribution` passed both test functions, including the three new publication scenarios.
- `forge-repo check-core-layers` and `forge-repo check-process-exec` each reported 0 errors. The `forge-runner` executable passed `cargo check` with the host feature. `git diff --check` passed.
- The supplemental opt-in Helm run reported two failures in legacy tests for charts outside this change. `agent_proxy_stages_and_executes_its_own_immutable_bundle` received seven rendered documents where it expected four. `ci_runtime_smoke_isolates_the_pinned_binary_and_fixture_token` received a missing restart-policy value where it expected `Always`. The live K3s and protected JetStream tests require their designated environments.
- The task's tracked edits are committed. Three result reports and the untracked `deploy/` and old crate paths were already present at task start and remain in the shared checkout, so the overall working tree still reports untracked files.

Verdict: Required offline gates passed. Protected rollout remains pending, and the pre-existing untracked files prevent a fully clean working tree.
