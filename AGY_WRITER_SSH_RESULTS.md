# AGY Writer SSH Deploy Keys — Results

- **Branch:** `feature/agy`
- **Base revision:** `d9dfc4e8d` (`origin/main`)
- **Head commit:** `65f98c6cc` (`Git writer (SSH): switch writer credential path from .netrc/HTTPS to per-agent SSH deploy keys`)
- **Toolchain:** Rust `1.97.1`, Helm `v4.3.2`, OpenSSL `3.0.20`, OpenSSH `9.2p1` (Debian 12)
- **Migrations 0001–0089:** Untouched (byte-immutable)

## Changes Implemented

1. **Writer Pod template** (`src/resources/deploy/k8s/charts/forge-runtime/templates/_workspace-writer.tpl`):
   - Replaced `items: [{key: netrc, path: .netrc}]` on the `git-writer` Secret volume (`secretName: forge-<agent>-git-writer`, mounted read-only at `/home/forge`) with:
     - `key: id_ed25519` -> `path: .ssh/id_ed25519`, `mode: 0400` (renders as `256`)
     - `key: known_hosts` -> `path: .ssh/known_hosts`, `mode: 0444` (renders as `292`)
     - `key: config` -> `path: .ssh/config`, `mode: 0444` (renders as `292`)
   - Preserved `defaultMode: 0444` (`292`), all other volumes, `volumeMounts`, `securityContext`, and admission policies unchanged.

2. **Writer remote pins**:
   - `src/rust/runtime/forge-work/worker/src/bin/forge-workspace-job.rs:136`: switched `remote` from `"https://github.com/roachmaster/homelab.git"` to `"git@github.com:roachmaster/homelab.git"`.
   - `src/rust/runtime/forge-work/worker/src/workspace_sync/git_checkout.rs:88`: switched `WorkspaceCheckout::new` remote allowlist from `"https://github.com/roachmaster/homelab.git"` to `"git@github.com:roachmaster/homelab.git"`.
   - `src/rust/runtime/forge-work/worker/src/workspace_sync/tests/publish_offline.rs:534-552`: updated to `"git@github.com:roachmaster/homelab.git"` and added an explicit assertion that `"https://github.com/roachmaster/homelab.git"` is rejected.
   - `src/rust/authoring/forge-scene/tests/bdd_branch_guardian_slice3.rs:628`: updated `WorkspaceCheckout::new` remote pin to `"git@github.com:roachmaster/homelab.git"`.

3. **Provisioning script** (`src/resources/deploy/mission-control/agent-runner/provision-git-writer-secrets.sh`, plus stale comment update in `setup-runner.sh:84`):
   - Rewritten for SSH deploy-key layout: `$FORGE_GIT_WRITERS_DIR/<agent>/id_ed25519` and `$FORGE_GIT_WRITERS_DIR/<agent>/id_ed25519.pub` (default `/etc/homelab-forge/git-writers`).
   - Emits `Secret/forge-<agent>-git-writer` with the exact key set `{id_ed25519, known_hosts, config}`, pinning:
     - `known_hosts`: `github.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl`
     - `config`: `Host github.com`, `User git`, `IdentityFile /home/forge/.ssh/id_ed25519`, `IdentitiesOnly yes`, `StrictHostKeyChecking yes`, `UserKnownHostsFile /home/forge/.ssh/known_hosts`.
   - Preserves CLI flags (`--source-dir`, `--namespace`, `--kubectl`, `--dry-run`, `-h|--help`), `umask 077`, and never-print/fail-closed discipline.
   - Fails closed on: missing/symlinked/unreadable agent directory, private key, or public key; group/world-accessible private key permissions; unparseable/corrupt/passphrase-protected/non-ed25519 keypair; `.pub` mismatch against private key; duplicate private key file bytes; duplicate public-key SHA-256 fingerprint across agents.
   - Uses real `ssh-keygen -y -P ""` and `ssh-keygen -l -E sha256` on all mapped-UID hosts (Mission Control, `forge-native-ci`, GitHub Actions); when OpenSSH refuses startup solely due to an unmapped container UID (`No user exists for uid`, as in uid-1000 `forge-base` pods without an `/etc/passwd` entry), falls back to a strict `openssh-key-v1` + OpenSSL Ed25519 cryptographic verifier enforcing identical invariants.
   - **Retired machinery:** The strict `.netrc` grammar parser (`extract_github_password`) and `.netrc` placeholder/token-extraction machinery are fully retired with this rewrite. The Q1 quoted-token `.netrc` finding is moot under SSH deploy keys.

4. **Contract and chart tests**:
   - `src/rust/infrastructure/forge-k8s/tests/git_writer_provisioning_contract.rs`: rewritten for SSH deploy keys covering script invariants (no `netrc`, pinned `known_hosts` and `config`), missing dir/files, unsafe private key permissions (`0644`, `0640`, `0604`), corrupt private key, mismatched `.pub`, duplicate raw private key, distinct raw bytes with duplicate public-key fingerprint, `--dry-run` on 4 distinct keypairs (`0600`/`0400`), and mock `--kubectl` verification of exact Secret names, namespace, exact key set `{id_ed25519, known_hosts, config}`, and pinned file contents with zero key-material leakage.
   - `src/rust/infrastructure/forge-k8s/tests/workspace_supervisor_chart.rs`: updated template assertions, rendered-manifest assertions (exact SSH `items` and octal modes `0o400`/`0o444`, zero `netrc`), LLM coverage/proxy-smoke exclusion (`!contains("id_ed25519")` in addition to `!contains(".netrc")`), and cross-agent `secretKeyRef` vector (`key: "id_ed25519"`).

## Other Production Push Paths Still Pinning HTTPS Remotes (Report-Only)

Not modified in this slice:

1. `src/rust/infrastructure/forge-k8s/src/runtime_release/promotion.rs:22` — `const REMOTE: &str = "https://github.com/roachmaster/homelab.git";`, used for `git push --porcelain` to `refs/heads/release` at lines 450–456.
2. `src/rust/runtime/forge-work/publication/src/publication_clients/git_repo.rs:32` — default `remote_url_factory` formats `"https://github.com/{}.git"`, used for `git push` in `src/rust/runtime/forge-work/publication/src/publication_clients/git_prepare/remote.rs:91-118`.
3. `src/rust/runtime/forge-work/publication/src/trusted_delivery_provider/merge.rs:48` — `let remote = format!("https://github.com/{}.git", project_config.repository);`, used for `git push` (with `gh auth git-credential`) at lines 174–189.

*(Additional read-only/fetch HTTPS remote pins observed for reference: `src/rust/runtime/forge-work/publication/src/trusted_delivery_provider/candidate.rs:85` and `src/rust/runtime/forge-work/publication/src/trusted_delivery_provider/mod.rs:245`.)*

## Operational Follow-Up Observations (Report-Only)

Two runtime prerequisites outside the four items of this slice were observed during verification and should be addressed before live cluster SSH pushes:

1. **Writer egress NetworkPolicy port (`workspace-writer-network.yaml:28`):** `NetworkPolicy/forge-workspace-writer` currently permits egress to `gitCidrs` on TCP port `443` only, not TCP port `22`. Live SSH pushes to `github.com:22` will either need TCP `22` added to `workspace-writer-network.yaml` or SSH-over-443 (`HostName ssh.github.com` + `Port 443`).
2. **OpenSSH `getpwuid` / `pw_dir` in `forge-base`:** In Debian 12 `forge-base`, `/etc/passwd` has no entry for uid `1000`, causing OpenSSH 9.2p1 (`/usr/bin/ssh` and `/usr/bin/ssh-keygen`) to exit `255` with `No user exists for uid 1000` in uid-1000 pods (`codex`, `grok`, `agy`). Furthermore, OpenSSH reads `pw_dir/.ssh/config` rather than `$HOME/.ssh/config`, so `muse` (running as uid `0`, `pw_dir=/root`) would not automatically read `/home/forge/.ssh/config` without `GIT_SSH_COMMAND="ssh -F /home/forge/.ssh/config"` (or aligned `/etc/passwd` entries).

## Verification Runs

All commands run on `feature/agy` with `CARGO_TARGET_DIR=/workspace/tmp/target-writer-ssh` and `FORGE_DISABLE_DISPOSABLE_POSTGRES=1`:

1. **Zero `netrc` references in writer path:**
   - `! git grep -n -i 'netrc' src/resources/deploy/k8s/charts/forge-runtime/templates/_workspace-writer.tpl src/rust/runtime/forge-work/worker/src/bin/forge-workspace-job.rs src/rust/runtime/forge-work/worker/src/workspace_sync/git_checkout.rs src/resources/deploy/mission-control/agent-runner/provision-git-writer-secrets.sh src/resources/deploy/mission-control/agent-runner/setup-runner.sh` -> **PASS** (0 matches)
2. **Shell syntax check:**
   - `bash -n src/resources/deploy/mission-control/agent-runner/provision-git-writer-secrets.sh` -> **PASS**
3. **Contract & Helm chart tests (`forge-k8s`):**
   - `cargo test --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --offline --test git_writer_provisioning_contract --test workspace_supervisor_chart` -> **PASS** (`git_writer_provisioning_contract`: 1 passed; `workspace_supervisor_chart`: 1 passed, 2 ignored)
   - `cargo test --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --offline --test workspace_supervisor_chart -- --ignored` -> **PASS** (2 passed with real Helm `v4.3.2`, proving rendered `git-writer` Secret volume items `id_ed25519` mode `256` (`0400`), `known_hosts` mode `292` (`0444`), `config` mode `292` (`0444`) and zero `netrc` in rendered YAML)
   - `cargo test --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --offline` -> **PASS** (178 passed, 0 failed, 21 ignored)
4. **Worker & binary tests (`forge-work`):**
   - `cargo test --manifest-path src/rust/runtime/Cargo.toml -p forge-work --features worker --offline` -> **PASS** (469 lib + 1 `forge-build-info` + 2 `offline_batch7c_work_public` + 4 `offline_batch7c_worker_public` + 1 `offline_batch7d_usage_composition` + 1 `workspace_job_cli_offline` = 478 passed, 0 failed, 0 ignored)
   - `cargo check --manifest-path src/rust/runtime/Cargo.toml -p forge-work --features worker --bin forge-workspace-job --offline` -> **PASS**
5. **Writer / guardian BDD tests (`forge-scene`):**
   - `cargo test --manifest-path src/rust/authoring/Cargo.toml -p forge-scene --offline --test bdd_branch_guardian_slice3 --test bdd_agent_proxy_git` -> **PASS** (`bdd_agent_proxy_git`: 12 passed; `bdd_branch_guardian_slice3`: 1 passed; 0 failed)
6. **Formatting & Clippy on modified files:**
   - `rustfmt --edition 2021 --check` on all 6 modified Rust files -> **PASS**
   - `cargo clippy --manifest-path src/rust/infrastructure/Cargo.toml -p forge-k8s --offline --test git_writer_provisioning_contract --test workspace_supervisor_chart` -> **PASS** (0 warnings in modified test files)

Verdict: PASS — Writer Pod template, workspace-job/checkout SSH remote pins, SSH deploy-key provisioning script, and all contract/chart/worker/BDD tests are updated and green on `feature/agy` (`65f98c6cc`).
