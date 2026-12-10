# Forge-base reference convergence (Queued Slice 1)

No pre-existing results file for this slice, so there was no Verdict line to delete. No partial work was in the tree. `feature/grok` was reset onto `origin/main` at `7bbcd27d29986d54a48c63705d9d87ea175d368a` before the edits. Queued Slice 2 (the forge_k3s host-firewall reconciler) was not started.

The standing rule this slice implements: one image, `localhost/forge-base:latest`. Upstream images stay version-tagged. No image reference may carry `@sha256:`.

## 1. Validators and Helm guards

`is_valid_forge_base_ref` and `validate_image` in `src/rust/infrastructure/forge-k8s/src/base_image/lifecycle.rs` accept `localhost/forge-base:latest`. A versioned tag on that repository still validates. Digest forms (`localhost/forge-base@sha256:…` and `localhost/forge-base:latest@sha256:…`) fail. The source image still rejects `:latest`, so `docker.io/library/rust:latest` and `docker.io/library/postgres:latest` fail. `localhost/other:latest` fails.

`verify_rendered_contract` in `src/rust/infrastructure/forge-k8s/src/verify/contract.rs` accepts exactly `localhost/forge-base:latest` and rejects every other `:latest` tag. A digest pin fails when the image starts with `localhost/forge-base`. Digest pins on other images, including `ghcr.io/homelab-forge/forge-hello-service@sha256:…`, stay valid in this general contract check. An earlier revision of this slice rejected every `@sha256:` image there and broke `service_health_and_gated_live_smoke_prove_receipts_and_fail_closed_cleanup`. Commit `4f0edafa5` scoped the new digest check to forge-base.

Helm `hasSuffix ":latest"` guards. The assignment expected 9 guards across 7 charts. The tree has 11 live forge-base guards across 9 charts, and all 11 were relaxed so only `localhost/forge-base:latest` is exempt. The regex and an explicit `contains "@sha256:"` check still reject every digest.

| Chart | Guards relaxed |
| --- | --- |
| forge-runtime (`templates/_helpers.tpl`) | 1 |
| forge-runtime-smoke (`templates/ci.yaml`, `templates/ci-build.yaml`) | 2 |
| forge-pod-gc | 1 |
| forge-runtime-build | 1 |
| forge-cargo-target-gc | 1 |
| forge-agent-coverage (`implementation.yaml`, `job.yaml`) | 2 |
| forge-agent-workbench | 1 |
| forge-rc-smoke (`runtimeImage` only) | 1 |
| forge-rc-sql-smoke (`runtimeImage` only) | 1 |

The first seven charts are the expected 9 guards. The two RC smoke charts are the extra pair the tree actually has.

Third-party `:latest` guards were not relaxed:

- forge-rc-smoke `databaseImage` and `brokerImage`
- forge-rc-sql-smoke `databaseImage`
- forge-runtime HAProxy `portal.bridgeImage` and the endpoint bridge image
- forge-mcp-postgres gateway image (that chart does not declare forge-base)

## 2. Pull policy and GC protection

`charts/forge-image-gc/templates/cronjob.yaml` `imagePullPolicy` changed from `IfNotPresent` to `Never`. Chart `keepImages` and `image` are `localhost/forge-base:latest`. Other forge-base charts already render `imagePullPolicy: Never`. The `IfNotPresent` lines left on forge-rc-smoke and forge-rc-sql-smoke belong to the version-tagged Postgres and NATS sidecars.

## 3. Overlays and contract constants

Mission Control has 26 YAML files, not 21. Fourteen of them declared `localhost/forge-base:rust-1.97.1-bookworm-v2` (15 strings, because forge-image-gc also lists the image under `keepImages`). All 15 strings now read `localhost/forge-base:latest`:

forge-agy-coverage, forge-base (`baseImage.name`; `baseImage.from` stays `docker.io/library/rust:1.97.1-bookworm`), forge-cargo-target-gc, forge-ci, forge-codex-coverage, forge-codex-workbench, forge-grok-coverage, forge-image-gc, forge-mcp, forge-muse-workbench, forge-pg-proxy, forge-pod-gc, forge-portal, forge-source-agent.

The other 12 overlays do not reference forge-base and were left as they are: forge-jetstream-streams, forge-jetstream (`docker.io/library/nats:2.15.3-alpine`), forge-mac-egress, forge-muse-proxy-smoke, forge-agy-proxy-smoke, forge-codex-proxy-smoke, forge-grok-proxy-smoke, forge-release-ref-access, forge-workspace-supervisor, mcp-postgres, postgres-manager (`docker.io/library/haproxy:3.2-alpine`), postgres16. Workspace supervisor and the proxy-smoke overlays inherit `charts/forge-runtime` values, which now set `proxyInfrastructure.image` to `localhost/forge-base:latest`.

Chart and example values pointed at the same tag: forge-runtime, forge-pod-gc, forge-cargo-target-gc, forge-agent-workbench, forge-rc-smoke, forge-rc-sql-smoke, forge-image-gc, and `examples/forge-event-relay-values.example.yaml`. The three current-image mentions in `src/resources/deploy/k8s/README.md` (the v1 mention and two v2 mentions) now say `localhost/forge-base:latest`.

`CANONICAL_BASE_TAG` is `localhost/forge-base:latest` in `tests/iac_alignment_contract.rs` and `tests/workbench_and_proxy_staging_contract.rs`. The static `:latest` scans in those files, plus `no_hardcoded_shas_contract.rs`, `pod_hygiene_chart_contract.rs`, `cargo_target_gc_chart_contract.rs`, `rc_smoke_chart_contract.rs`, and `rc_sql_smoke_chart_contract.rs`, allow that one reference and still reject every other `:latest` and every `@sha256:`.

## Gate outcomes

Toolchain: rustc 1.97.1 (8bab26f4f 2026-07-14), helm v4.3.2. Cargo used `CARGO_HOME=/workspace/coverage/cargo` so `--offline` could see the existing registry.

`cargo test --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --offline --no-fail-fast -- --test-threads=8` exited 0. 140 passed, 0 failed, 20 ignored. Ignored tests are the helm-binary, live-cluster, and disposable-JetStream cases. The passing set includes `forge_base_ref_validator_accepts_latest_and_versioned_tags_and_rejects_digests`, `contract_task_passes_compliant_render_and_rejects_broken_manifests_red`, `mission_control_iac_uses_tag_identity_tracks_mac_egress_and_retires_swept_ci_manifests`, and `mission_control_environment_overlays_contain_zero_hardcoded_shas_and_zero_latest_tags`.

Helm template, all exited 0 (helm v4.3.2). Paths are under `src/resources/deploy/k8s`.

- `helm template forge-portal charts/forge-runtime -n mission-control -f environments/mission-control/forge-portal.yaml`
- `helm template forge-mcp charts/forge-runtime -n mission-control -f environments/mission-control/forge-mcp.yaml`
- `helm template forge-source-agent charts/forge-runtime -n mission-control -f environments/mission-control/forge-source-agent.yaml`
- `helm template forge-pg-proxy charts/forge-runtime -n database -f environments/mission-control/forge-pg-proxy.yaml`
- `helm template forge-pod-gc charts/forge-pod-gc -n cicd -f environments/mission-control/forge-pod-gc.yaml`
- `helm template forge-codex-workbench charts/forge-agent-workbench -n cicd -f environments/mission-control/forge-codex-workbench.yaml`
- `helm template forge-cargo-target-gc charts/forge-cargo-target-gc -n cicd -f environments/mission-control/forge-cargo-target-gc.yaml`
- `helm template forge-agy-coverage-baseline-1 charts/forge-agent-coverage -n cicd -f environments/mission-control/forge-agy-coverage.yaml`
- `helm template forge-pod-gc-build charts/forge-runtime-build -n cicd --set-string role=pod-gc --set-string workspaceLayout=peers --set-string sourceCommit=<40 hex a> --set-string image=localhost/forge-base:latest --set-string sourcePath=/mnt/data/homelab-build/pod-gc/source --set-string outputPath=/mnt/data/homelab-build/pod-gc/output`
- `helm template forge-ci-smoke-aaaaaaaa charts/forge-runtime-smoke -n cicd --set-string role=ci --set-string sourceCommit=<40 hex a> --set-string sha256=<64 hex b> --set-string artifact=/mnt/data/homelab-build/test-main/output/target/release/forge-ci-service --set-string image=localhost/forge-base:latest`
- `helm template forge-rc-smoke-01 charts/forge-rc-smoke -n cicd --set-string sourceCommit=<40 hex a> --set-string sourcePath=/mnt/data/rc/homelab`
- `helm template forge-rc-sql-smoke-01 charts/forge-rc-sql-smoke -n cicd --set-string sourceCommit=<40 hex a> --set-string sourcePath=/mnt/data/homelab-build/rc-smoke-01/source`
- `helm template forge-image-gc charts/forge-image-gc -n cicd -f environments/mission-control/forge-image-gc.yaml`

The image-gc render has `image: "localhost/forge-base:latest"`, `imagePullPolicy: Never`, and `keep.txt` containing `localhost/forge-base:latest`.

Rejections, all non-zero:

- `docker.io/library/rust:latest` on forge-pod-gc: must be `localhost/forge-base:latest` or another localhost/forge-base tag without a digest
- `localhost/forge-base:latest@sha256:<64 hex b>` on forge-pod-gc: same digest failure
- `docker.io/postgres:latest` on forge-rc-smoke: databaseImage must use an explicit version tag
- `docker.io/library/nats:latest` on forge-rc-smoke: rejected
- `docker.io/library/haproxy:latest` on forge-portal `portal.bridgeImage`: version-tagged HAProxy required

`helm template forge-ci-role charts/forge-runtime -n cicd -f environments/mission-control/forge-ci.yaml` fails closed with "specify the reviewed main release containing the role binary". That failure is the missing release receipt, not the image tag. The overlay's `image` is `localhost/forge-base:latest`.

`cargo run --manifest-path src/rust/authoring/Cargo.toml -p forge-repo-tools --offline --bin forge-repo -- check-core-layers` exited 0. Output: `Core layer check: 0 error(s)`.

`cargo run --manifest-path src/rust/authoring/Cargo.toml -p forge-repo-tools --offline --bin forge-repo -- check-no-hardcoded-shas` exited 1: `unknown subcommand`. The binary has no repository image-digest scan. The closest check is `mission_control_environment_overlays_contain_zero_hardcoded_shas_and_zero_latest_tags` in the forge-k8s suite above, which passed. `pin-check` validates supplied task and policy digests; it does not scan the tree.

## Left in place

A search of `*.yaml`, `*.yml`, `*.tpl`, and `*.md` for `rust-1.97.1-bookworm-v` returns only historical records:

- `GROK_UNIFIED_RC_SMOKE_RESULTS.md` records an earlier RC smoke render that used `localhost/forge-base:rust-1.97.1-bookworm-v2`
- this results file, which names that tag

Not declarations, left because they still prove a non-canonical tag is a valid forge-base ref or are synthetic fixtures:

- `src/rust/infrastructure/forge-k8s/src/base_image_lifecycle_test.rs` still accepts `localhost/forge-base:rust-1.97.1-bookworm-v2` and rejects digests and foreign `:latest`
- `src/rust/infrastructure/forge-k8s/tests/fixtures/workspace_admission_smoke.rs` uses tag `rust-1.97.1-bookworm-v2`
- `src/rust/infrastructure/forge-k8s/tests/args_offline.rs` uses `localhost/forge-base:v1`

Archived templates, not rendered by the chart and still carrying the pre-convergence digest alternative, were not edited:

- `src/resources/deploy/k8s/charts/forge-runtime-smoke/files/archived-ci-build-v1.yaml`
- `src/resources/deploy/k8s/charts/forge-runtime-smoke/files/archived-ci-build-peer-v2.yaml`

They do not contain the versioned forge-base tag. Live `templates/ci.yaml` and `templates/ci-build.yaml` were relaxed and still reject `@sha256:`.

The base-image Containerfile recipe was not changed. Upstream tags `docker.io/library/rust:1.97.1-bookworm`, `docker.io/postgres:16.16-bookworm`, `docker.io/library/nats:2.15.3-alpine`, and `docker.io/library/haproxy:3.2-alpine` stay version-tagged.

## Commits

- `1c0b2d157` Permit localhost/forge-base:latest in image validators and Helm guards.
- `03c2c5913` Keep the local forge-base image from being pulled or garbage-collected.
- `e506f8e7a` Point forge-base declarations and contract constants at localhost/forge-base:latest.
- `4f0edafa5` Limit the contract digest ban to forge-base image references.

## Resume confirmation

A previous run had already landed the four commits above and a Verdict line. That Verdict line was deleted before this pass. The implementation was left as committed; the gates were re-run on toolchain rustc 1.97.1 (8bab26f4f 2026-07-14), cargo 1.97.1, helm v4.3.2, with `CARGO_HOME=/workspace/coverage/cargo` and `RUSTUP_HOME=/usr/local/rustup`.

`cargo test --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --offline --no-fail-fast -- --test-threads=8` exited 0. 31 targets, 140 passed, 0 failed, 20 ignored. The passing set includes `forge_base_ref_validator_accepts_latest_and_versioned_tags_and_rejects_digests`, `contract_task_passes_compliant_render_and_rejects_broken_manifests_red`, `mission_control_iac_uses_tag_identity_tracks_mac_egress_and_retires_swept_ci_manifests`, and `mission_control_environment_overlays_contain_zero_hardcoded_shas_and_zero_latest_tags`. Ignored tests are the helm-binary, live-cluster, and disposable-JetStream cases.

The same helm template commands listed under Gate outcomes were re-run from `src/resources/deploy/k8s` with `sourceCommit` set to 40 `a` characters and `sha256` set to 64 `b` characters. All 13 forge-base renders exited 0, including the two extra RC smoke charts. The image-gc render contains `image: "localhost/forge-base:latest"`, `imagePullPolicy: Never`, and `keep.txt` containing `localhost/forge-base:latest`. The five rejection renders exited 1 with the same messages recorded above. The forge-ci role render still fails closed on the missing release receipt.

`cargo run --manifest-path src/rust/authoring/Cargo.toml -p forge-repo-tools --offline --bin forge-repo -- check-core-layers` exited 0 (`Core layer check: 0 error(s)`). `cargo run --manifest-path src/rust/authoring/Cargo.toml -p forge-repo-tools --offline --bin forge-repo -- check-no-hardcoded-shas` exited 1 (`unknown subcommand`). The binary's subcommands do not include a repository image-digest scan. The closest tree check remains `mission_control_environment_overlays_contain_zero_hardcoded_shas_and_zero_latest_tags`, which passed in the suite above.

Verdict: PASS
