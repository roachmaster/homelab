# Q8 (Recipe Part) — PostgreSQL 16 into `forge-base` Image Recipe — Results

- **Branch:** `feature/agy`
- **Base revision:** `c3dea8ea4` (`origin/main`)
- **Head commit:** `bdd006ea8` (`Q8 (forge-base): add verified PGDG repo, postgresql-16, and initdb smoke check`)
- **Toolchain:** Rust `1.97.1` (`8bab26f4f 2026-07-14`), Helm `v4.3.2`, Debian `12 (bookworm)`
- **Scope:** Recipe change only (image rebuild/import and host provisioning remain operator work after merge). Migrations `0001`–`0089` untouched.

## What Changed

1. **`src/rust/infrastructure/forge-k8s/src/base_image/lifecycle.rs`** (536 lines total):
   - Added `PGDG_KEY_URL` (`https://www.postgresql.org/media/keys/ACCC4CF8.asc`) and pinned `PGDG_KEY_SHA256` (`0144068502a1eddd2a0280ede10ef607d1ec592ce819940991203941564e8e76`, key fingerprint `B97B 0AFC AA1A 47F0 44F2 44A0 7FCC 7D46 ACCC 4CF8`).
   - Updated `containerfile()` using pure JSON exec-form `RUN [...]` instructions (no shell):
     - Added `ARG DEBIAN_FRONTEND=noninteractive`.
     - Fetched `pgdg-ACCC4CF8.asc`, verified it with `sha256sum -c pgdg-ACCC4CF8.asc.sha256sum`, dearmored it via `gpg --batch --yes --dearmor` into `/usr/share/keyrings/postgresql-archive-keyring.gpg` (`0644`), and removed temporary files.
     - Registered DEB822 `/etc/apt/sources.list.d/pgdg.sources` (`0644`) pointing to `https://apt.postgresql.org/pub/repos/apt` (`Suites: bookworm-pgdg`, `Components: main`, `Signed-By: /usr/share/keyrings/postgresql-archive-keyring.gpg`; no `trusted=yes`).
     - Wrote `/etc/postgresql-common/createcluster.d/no-main-cluster.conf` (`create_main_cluster = false`, `0644`) so `apt-get install postgresql-16` skips creating an unused default `16/main` cluster during chroot image builds.
     - Added `"postgresql-16"` to the existing `apt-get install -y --no-install-recommends` line alongside `"nodejs"`, `"nftables"`, `"binutils"`, `"bubblewrap"`, and `"nats-server"`.
     - Preserved the Helm download/checksum/extract/cleanup block byte-identically.
   - Updated `checked_in_declaration_builds_a_pinned_containerfile_without_a_shell` to pin the PGDG key fetch/checksum/dearmor, `pgdg.sources` (`Signed-By:`), `create_main_cluster = false`, `!contains("trusted=yes")`, updated `apt-get install` line, `initdb` smoke probe, byte-identical Helm block, and valid JSON exec-form on every `RUN` line.

2. **`src/rust/infrastructure/forge-k8s/src/base_image_lifecycle_test.rs`** (412 lines total):
   - Updated `build_verifies_before_atomic_publication_and_confirms_the_runtime_digest` to assert `"postgresql-16"`, `"bookworm-pgdg"`, and `"postgresql-archive-keyring.gpg"` alongside the existing installed tools.

3. **`src/resources/deploy/k8s/environments/mission-control/forge-base.yaml`**:
   - Added exactly one new smoke check in the existing one-line style:
     `- {name: initdb, command: ["/usr/lib/postgresql/16/bin/initdb", "--version"]}`
   - No other entries changed.

## Verification Commands & Results

1. **Full `forge-k8s` package test suite (`--no-fail-fast`):**
   ```bash
   CARGO_TARGET_DIR=/workspace/tmp/target-q8-base-pg16 \
     cargo test --manifest-path src/rust/infrastructure/Cargo.toml --locked --offline -p forge-k8s --no-fail-fast
   ```
   - **Result across 42 test targets:** `177 passed; 1 failed; 21 ignored` (exit `101`).
   - All unit tests (`src/lib.rs`) passed: **`90 passed; 0 failed; 0 ignored`**, including:
     - `base_image::lifecycle::tests::checked_in_declaration_builds_a_pinned_containerfile_without_a_shell` — PASS
     - `base_image::lifecycle_tests::build_verifies_before_atomic_publication_and_confirms_the_runtime_digest` — PASS
     - All 5 other `base_image::lifecycle_tests::*` — PASS
   - `tests/offline_cli.rs` (`cli_plans_the_base_image_without_provisioning` and 4 others): **`5 passed; 0 failed`**.
   - **Single failing target (`tests/runner_release_credentials_contract.rs`) — proven pre-existing on unmodified `origin/main`:**
     - Test: `setup_runner_mints_disjoint_release_tokens_and_units_load_them`
     - Failure: `setup-runner.sh does not mint mac-node-artifact-fetch.token` (`forge-k8s/tests/runner_release_credentials_contract.rs:37:28`).
     - **Unmodified `origin/main` reproduction proof** (clean detached worktree at `c3dea8ea4`):
       ```bash
       git worktree add --detach /workspace/tmp/wt-main-proof origin/main
       CARGO_TARGET_DIR=/workspace/tmp/target-q8-base-pg16 \
         cargo test --manifest-path /workspace/tmp/wt-main-proof/src/rust/infrastructure/Cargo.toml \
         --locked --offline -p forge-k8s --test runner_release_credentials_contract
       ```
       Reproduced identically with exit `101`: `0 passed; 1 failed` (`setup-runner.sh does not mint mac-node-artifact-fetch.token`). Worktree removed immediately after verification.

2. **Real Helm chart contract tests touching `forge-base.yaml` (`helm v4.3.2`):**
   ```bash
   CARGO_TARGET_DIR=/workspace/tmp/target-q8-base-pg16 \
     cargo test --manifest-path src/rust/infrastructure/Cargo.toml --locked --offline -p forge-k8s --test pod_hygiene_chart_contract -- --ignored
   CARGO_TARGET_DIR=/workspace/tmp/target-q8-base-pg16 \
     cargo test --manifest-path src/rust/infrastructure/Cargo.toml --locked --offline -p forge-k8s --test no_hardcoded_shas_contract -- --ignored
   ```
   - `pod_hygiene_chart_contract`: **`1 passed; 0 failed`**
   - `no_hardcoded_shas_contract`: **`1 passed; 0 failed`**
   - `helm template forge-base-smoke src/resources/deploy/k8s/charts/forge-base-smoke -f src/resources/deploy/k8s/environments/mission-control/forge-base.yaml`: rendered initContainer `name: "initdb"` with `command: ["/usr/lib/postgresql/16/bin/initdb","--version"]`.

3. **Formatting & CLI plan verification:**
   - `cargo fmt --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --check` — PASS (exit `0`).
   - `forge-k8s base-image plan --file src/resources/deploy/k8s/environments/mission-control/forge-base.yaml` — PASS (exit `0`), emitting the expected Containerfile JSON.

4. **Live Debian 12 (`bookworm`) PGDG verification (isolated `/tmp` sandbox, cleaned up):**
   - Fetched `https://www.postgresql.org/media/keys/ACCC4CF8.asc`, verified `sha256sum -c` (`OK`), dearmored with `gpg --batch --yes --dearmor`, verified `apt-get update` against `https://apt.postgresql.org/pub/repos/apt bookworm-pgdg InRelease` using the keyring, and verified `apt-get -s install -y --no-install-recommends nodejs nftables binutils bubblewrap nats-server postgresql-16` resolved cleanly to `postgresql-16 (16.16-1.pgdg12+1)` and `postgresql-client-16 (16.16-1.pgdg12+1)`.
   - Inspected `postgresql-16_16.16-1.pgdg12+1_amd64.deb` (`dpkg-deb -c`): confirmed `/usr/lib/postgresql/16/bin/initdb`, `pg_ctl`, and `postgres`.
   - Inspected `postgresql-common_297.pgdg12+1_all.deb`: confirmed `include_dir '/etc/postgresql-common/createcluster.d'` and no conflict with `no-main-cluster.conf`.

## Closing Hygiene

- Branch history on `feature/agy` above `origin/main` (`c3dea8ea4`): single substantive commit `bdd006ea8` (3 files, `+57 / -9`).
- Deleted job cargo build outputs (`/workspace/tmp/target-q8-base-pg16`, no checkout `target/` dirs exist); preserved `CARGO_HOME` (`/workspace/coverage/cargo`).
- Publication state: committed locally on `feature/agy`; not pushed.

Verdict: PASS
