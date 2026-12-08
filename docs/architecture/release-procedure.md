# Single tested release procedure

This runbook documents the single release procedure implemented in
[`forge_repo_tools::release_procedure`](../../src/rust/authoring/forge-repo-tools/src/release_procedure.rs)
for merging an exact verified candidate, cleaning up merged temporary branches,
and rolling portal services without ad-hoc deployment mistakes.

## 1. Baked-in deployment checklist

Every release checkpoint validates all four post-mortem invariants **before**
running `git` or `systemctl`:

1. **Generated config path present**: `deploy.generated_config_path` is
   non-empty, traversal-free, and present on disk when `verify_config_path_exists`
   is set.
2. **Unauthenticated HTTP status is `401`**: unauthenticated dispatch/API probes
   expect `401` (never `403`).
3. **Entry bridge restart dependency listed**: restarting portal units requires
   naming `deploy.entry_bridge_dependency`.
4. **Bounded startup grace window**: startup readiness allows `1..=120` seconds
   before declaring a startup timeout fatal.

## 2. Ordered execution steps

1. Validate the delivery checkpoint JSON and its 4-point checklist.
2. Verify `refs/heads/main` matches `expected_main`.
3. Fast-forward merge `candidate_commit` (`git merge --ff-only`).
4. Delete only temporary merged branches listed in `cleanup_branches` (`main`,
   `master`, and `feature/*` persistent branches are always refused).
5. Restart `portal_api_unit`, `portal_web_unit`, and `entry_bridge_dependency`.
6. Wait cleanly under `startup_grace_seconds` (`systemctl is-active --wait`).
7. Probe `probe_url` and assert HTTP `401`.

## 3. Dry-run rehearsal and durable receipt

Rehearse any checkpoint safely with zero git or service side effects before live
release execution:

```sh
cargo run --manifest-path src/rust/authoring/Cargo.toml --offline --locked -p forge-repo-tools --bin forge-repo -- \
  release-procedure --checkpoint path/to/checkpoint.json --out path/to/release-record.json --dry-run
```

Replace `--dry-run` with `--execute` for the live run. The written JSON record
captures `checkpoint_sha256`, `merged_commit`, `cleaned_branches`,
`restarts_recorded`, and per-step status for downstream audit and takeover
records.

## Protected peer-workspace release

Use the reviewed native verifier, its private build child, the publication worker,
the CI service and the release actor built with peer inventory support. Keep the
preceding qualified executables, values, immutable policy files and receipt
store available through the rollout.

1. Drain native verification and record the active service, launcher, child,
   policy and actor pins. Finish or explicitly cancel queued runs under their
   original policy. An action ID frozen to a previous gate digest cannot be
   resubmitted under the new digest.
2. In the normal protected provisioning process, use the qualified
   `forge-jenkins-setup-ci --native-only --execute` bundle. Its default is the
   peer descriptor. It compares the launcher's `--describe-peer-policy` output
   with the installer, stages the immutable bundle and switches the pipeline
   configuration under the verifier execution lock. The resulting
   `/etc/forge-ci/native-pipeline.json` pins the launcher, private child,
   `peer-policy.json` path and compact descriptor SHA-256. The provisioning
   receipt records the launcher and policy digests.
3. Configure the publication worker with that immutable policy path, policy
   digest and verifier digest. Render the native CI chart using the qualified
   CI service executable pin and the installed native pipeline configuration.
   Its default `workspaceLayout: peers` requires the peer descriptor pin. The
   checked-in Mission Control values record an earlier release. Supply the
   reviewed deployment values for this cutover, including its actual service
   commit, executable digest and path. The chart mounts the selected policy and
   supplies the same digest to the service. Confirm the authenticated service
   health endpoint reports that digest before accepting submissions.
4. Verify the exact peer candidate through protected main. Inventory version 2
   binds its source commit and tree, the Portal export and all five role
   binaries. The workspace map hashes the compact, sorted JSON mapping of all
   ten approved workspace names to their manifest and lockfile SHA-256 values.
   The command evidence covers five roles, two independent WASM builds,
   the generator and cooker, and the authoring workspace's
   `forge-repo release-assets --prebuilt`. Keep the main receipt, export and
   inventory together.
5. Use the planner smoke entry point with that main action and CI binary.
   The rebuild mounts its separate checkout, registry and target at the same
   container-visible paths used by the native verifier. Rust embeds absolute
   source and registry paths in the optimized executable. The runtime Job
   validates the checkout and output mounts before using their digest.
   Confirm the independently rebuilt CI digest, the observed planner response
   and fixture cleanup. The actor must also validate the preceding release's
   cooked levels and replay archive before recording N-to-N+1 qualification.
   Retain the actual protected receipts for activation and later rollback.

For rollback, drain verification, restore the preceding source layout and
authorized service, actor and worker pins together. With a dual-reader
installer, `--native-only --single-workspace --execute` selects the historical
descriptor and immutable `policy.json`. For a previously deployed older
launcher, reapply its own retained bundle and values. Render the native CI,
runtime build and planner rebuild charts with `--set-string workspaceLayout=single`
when using a single-root release. Verify service health and replay the preserved
packet with its original reader. Retain both descriptor versions and archives.
