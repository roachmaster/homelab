# Q19 — Mission Control Portal authoring

Base `origin/main` at `8f2487643fdfe0e09ad98220d7410fa5e3412446`. Q15 and Q17 closed per assignment. No queue UUID or separate RequirementContract supplied. The PVC checkout was detached with unrelated edits and its Codex branch was occupied by the credential-parity worktree. The candidate was assembled on `feature/codex` in an isolated local clone at `/workspace/q19`. No existing branch was reset.

## Step 5 scout

Paths in the seed lists are relative to `src/rust/applications/forge-portal-web/` unless prefixed by `src/rust/`. Numbers describe the base unless marked candidate. I ran `forge-repo rust-ast --root . --format json` once, checked the module inventory against tracked source, followed the typed adapters and ran `cargo metadata --manifest-path src/rust/applications/Cargo.toml --no-deps --format-version 1`. The initial checkout contained extra untracked Rust directories. The candidate guards used the clean clone and Makefile root conventions. `forge-repo validate-comprehension /tmp/q19.json --format json` returned valid.

```yaml
meta:
  base_requested: "8f2487643f"
  base_actual: "8f2487643fdfe0e09ad98220d7410fa5e3412446"
  ast_cache: /tmp/scout_ast_8f248764.json
  dep_guard: "forge-repo check-deps / check-reachability"
  net_new_edges: 0
seeds:
  managed_write:
    symbol: "forge_ide::managed_edit::IDE_MANAGED_WRITE"
    def: "src/rust/ide/forge-ide/src/managed_edit.rs:59"
    upstream:
      - "src/rust/authoring/forge-agent/src/boot/config.rs:35,43,223,242 — peer and project grants"
      - "src/rust/authoring/forge-agent/src/dispatch/service.rs:59,206,215 — admission and alias check"
      - "src/rust/authoring/forge-agent/src/dispatch/codec.rs:72 — decode"
      - "src/rust/ide/forge-remote-https/src/managed_write.rs:34,131,155 — typed transport"
    downstream_1hop_prod:
      - "src/service/edit_write.rs:356,360 — base revision, execute, status and undo via ManagedCall"
      - "src/service/inspection.rs:20,52 — deny by default or execute via RemotePorts"
      - "src/boot/registration.rs:98 — prepared InspectionIoClient adapter"
      - "src/generate/application/transport.rs:34 and src/service/dispatch.rs:50 — browser ide.edit_write"
      - "src/session/state.rs:40 and src/service/state.rs:162,183 — pair and resume catalog"
      - "src/model/edit.rs:63 and src/validate.rs:40 — candidate Workbench and catalog consumers"
    downstream_1hop_test:
      - "tests/consumer/workbench_and_relays.rs:1,29,114 and tests/model/bounded_views_and_editor.rs:580"
      - "examples/loopback_fixture.rs:160 — agent opt-in fixture"
    downstream_2hop_roots:
      - "src/bin/forge-ide-web-host.rs:67,69 and src/service/factory.rs:144"
      - "src/service/host.rs:69,76 — admitted browser bridge"
    envelope_seals: ["src/boot/config.rs:258,268 and src/protocol/contracts.rs:156 — deny_unknown_fields"]
    verdict: confirmed
  studio:
    symbol: "HostConfig::studio and studio-mount"
    def: "Cargo.toml:31 and src/boot/config.rs:67,285"
    upstream:
      - "src/rust/applications/forge-studio/src/ui/page.rs:17 and build.rs:67 — generated shell"
      - "src/relays/studio.rs:14,22,36 — StudioConfig, factory and project grants"
    downstream_1hop_prod:
      - "resources/embedded_assets.yaml:135-155 and templates/embedded_assets.tmpl:17 — page, alias, JS, CSS and worker"
      - "src/assets/bundle.rs:63,87 and src/bin/asset_cli/mod.rs:64 — verified WASM and asset serving"
      - "src/design/home.rs:392 and src/design/game_engine.rs:7 — static launchers"
      - "src/http/adapter.rs:79,118,215 — command and both static serving paths"
      - "src/service/host.rs:193,202 — authenticated relay dispatch"
    downstream_1hop_test:
      - "tests/consumer/static_and_routes.rs:70,133 and tests/consumer/workbench_and_relays.rs:160,242"
      - "src/assets/tests/bundle.rs:336 and tests/offline_projection_and_studio.rs:240"
      - "tests/browser/journey.mjs:1788,1802,1842,1876 and examples/loopback_fixture.rs:204"
    downstream_2hop_roots: ["src/bin/forge-ide-web-host.rs:67,69", "src/service/factory.rs:42,74,99"]
    envelope_seals: ["src/boot/config.rs:268 — strict FileConfig, existing optional studio block"]
    verdict: confirmed
sql_boundaries:
  migrations_checked: []
  role_visibility: []
  body_predicates: []
fence_plan:
  archetype: leaf
  overlap_files: [examples/loopback_fixture.rs, tests/consumer/workbench_and_relays.rs, tests/consumer/authoring.feature, HOST.md]
  recommended_split: none
  slices:
    - id: Q19
      must_edit:
        - src/rust/applications/forge-portal-web/HOST.md
        - src/rust/applications/forge-portal-web/examples/loopback_fixture.rs
        - src/rust/applications/forge-portal-web/src/assets/bundle.rs
        - src/rust/applications/forge-portal-web/src/boot/config.rs
        - src/rust/applications/forge-portal-web/src/boot/error.rs
        - src/rust/applications/forge-portal-web/src/boot/tests/registration.rs
        - src/rust/applications/forge-portal-web/src/model/edit.rs
        - src/rust/applications/forge-portal-web/src/protocol/contracts.rs
        - src/rust/applications/forge-portal-web/src/service/edit_write.rs
        - src/rust/applications/forge-portal-web/src/service/factory.rs
        - src/rust/applications/forge-portal-web/src/service/host.rs
        - src/rust/applications/forge-portal-web/src/session/state.rs
        - src/rust/applications/forge-portal-web/src/validate.rs
        - src/rust/applications/forge-portal-web/tests/agents_reducers_offline.rs
        - src/rust/applications/forge-portal-web/tests/bdd_boot.rs
        - src/rust/applications/forge-portal-web/tests/consumer.rs
        - src/rust/applications/forge-portal-web/tests/consumer/authoring.feature
        - src/rust/applications/forge-portal-web/tests/consumer/origin_and_sessions.rs
        - src/rust/applications/forge-portal-web/tests/consumer/static_and_routes.rs
        - src/rust/applications/forge-portal-web/tests/consumer/work/ci_receipt_reader.rs
        - src/rust/applications/forge-portal-web/tests/consumer/workbench_and_relays.rs
        - src/rust/applications/forge-portal-web/tests/model.rs
        - src/rust/applications/forge-portal-web/tests/offline_batch7c_ui_coverage.rs
        - src/rust/applications/forge-portal-web/tests/offline_batch7d_agents_dispatch.rs
      review_only:
        - src/rust/ide/forge-ide/src/managed_edit.rs
        - src/rust/ide/forge-remote-https/src/managed_write.rs
        - src/rust/authoring/forge-agent/src/boot/config.rs
        - src/rust/authoring/forge-agent/src/dispatch/service.rs
        - src/rust/authoring/forge-agent/src/dispatch/codec.rs
        - src/rust/applications/forge-portal-web/Cargo.toml
        - src/rust/applications/forge-portal-web/build.rs
        - src/rust/applications/forge-portal-web/resources/embedded_assets.yaml
        - src/rust/applications/forge-portal-web/src/http/adapter.rs
        - src/rust/applications/forge-portal-web/src/relays/studio.rs
      tier1_checks: [check-deps, check-process-exec, check-reachability, clippy, consumer]
```

## Candidate behavior

* **Managed write.** The base had the bridge and agent grant but lacked a Portal catalog grant. Reused the agent's per-node peer list convention in `src/boot/config.rs:42,197,275,387`. Missing grants default to empty. Duplicate and unreadable aliases fail validation. `src/protocol/contracts.rs:165` and `src/session/state.rs:45` advertise the allowed aliases as `ide.managed_write@1` only when nonempty. `src/validate.rs:40` checks the received subset. `src/model/edit.rs:63` gates the editor. `src/service/edit_write.rs:278,358,363,367` checks before source I/O and again on every typed write command. The agent independently authorizes the peer and project. Older strict catalog decoders need the matching Portal bundle before opting in.
* **Studio.** The release profile already includes `studio-mount` in `src/resources/deploy/k8s/charts/forge-runtime-build/values.yaml:14` and `forge-jetstream/files/release-roles.json:2`. No chart change required. The existing declaration at `src/boot/config.rs:69,298` now controls the static mount via `src/service/factory.rs:37` and `src/assets/bundle.rs:21,42,55,102`. The fixed launchers and route table remain unchanged. Unconfigured hosts return 404 for the page and assets. The relay still checks session, CSRF and project grants. Removed blank lines following Studio attributes in `src/boot/error.rs:70` and `src/service/host.rs:191` for Clippy.
* **Scope.** No chart, Access policy, SQL, GPU, new dependency or live configuration change. No deployment. Configuring the two opt-ins requires an operator-provided host file and matching agent grants. The browser fixture uses a private test token for the intercepted Studio journey. The four local forge-scene scenarios exercise a real loopback host with a typed in-memory IDE port.

## Gate evidence

Source tree before adding this report was `2af94fd23648fec16b6cf87780b32ccd2e9808f9`. Cargo 1.97.1, offline locked dependencies, test and dev debug info disabled, target `/workspace/q19-target`. Used the provisioned `/workspace/cred-parity-candidate-target/debug/forge-repo`. These are local runs. No protected receipts, live browser QA or service activation were requested or claimed.

### Tier 1

`git diff --cached --check` passed. `git diff --cached --name-only 8f2487643f` showed 24 paths under `src/rust/applications/forge-portal-web/` plus this required report. The original scout invocation with the repository root gave a vacuous dependency scan and invalid process paths. Using the Rust root as specified by the Makefile resolved those invocation errors.

From the Portal crate directory, the final commands were

```sh
args='--offline --locked -p forge-portal-web --features host,studio-mount,playtest-mount,test-doubles'
cargo clippy $args --all-targets --no-deps -- -D warnings
cargo test $args --test consumer --test offline_batch7c_ui_coverage --test model -- portal_authoring_opt_ins write_grants_require startup_file_loads studio_catalog portal_home_serves workbench_inspection_and_editor direct_workbench_editor dirty_source_editor
```

Clippy exited 0 for all Portal targets after removing two Studio attribute gaps and a redundant borrow in the consumer harness at `tests/consumer/work/ci_receipt_reader.rs:60`. The dependency `forge-ide/src/task/remote/inspect.rs:9` emits an existing unused import warning outside the fence. All eight focused tests passed, including four scenarios in `tests/consumer/authoring.feature`. The tests use the public registered host, verify the versioned managed call and save/undo outcomes, and check both Studio URL forms and embedded JS and CSS.

An additional `cargo test $args --no-fail-fast` exposed an editor fixture without an explicit grant and an unrelated Design text mismatch. After granting the fixture its readable alias, `cargo test $args --test consumer --test offline_batch7c_ui_coverage --no-fail-fast` passed 84 tests and failed only `design_reference_serves_only_the_fixed_documents_and_images`. The same assertion failed with the pre-edit binary `/workspace/q19-target/debug/deps/consumer-226e1295dc45cc72 --exact design_reference_serves_only_the_fixed_documents_and_images` at base line 367 (candidate line 359). The assertion expects “Unit and component reports for the exact candidate tree” while `docs/design/implementation-status.md` describes “Exactly two passing artifacts for the exact candidate tree”. Neither the assertion nor that out-of-fence document was changed.

The WASM build and Node ABI harness passed.

```sh
CARGO_TARGET_DIR=/workspace/q19-wasm cargo build --manifest-path src/rust/applications/Cargo.toml --locked --offline -p forge-portal-web --target wasm32-unknown-unknown
node src/rust/applications/forge-portal-web/tests/wasm_abi.mjs /workspace/q19-wasm/wasm32-unknown-unknown/debug/forge_portal_web.wasm
```

Final guard output from the candidate root follows. All three commands exited 0.

```text
forge-repo check-deps "$PWD/src/rust"
PASS: 32 workspace packages satisfy the direct dependency policy and acyclic package graph
PASS: 29 in-memory negative architecture fixtures rejected
PASS: 40 independently resolved consumer profiles
PASS: UI, Portal and Studio have zero WASM expansion; playtest adds the engine and digest verifier
PASS: node-only terminal omits native disk and process capabilities
forge-repo check-process-exec "$PWD/src/rust"
Process-exec guard: 0 error(s) (2497 files scanned, 7 allowlisted sites across 6 files)
forge-repo check-reachability "$PWD"
Reachability guard: 0 error(s) (1682 files scanned, 66 production binaries, 1585 reachable files, 27 destinations, 31 consumers, 122 registrars, 25 deferred)
```

### Tier 2

From the candidate root, `cargo test --manifest-path src/rust/applications/Cargo.toml --workspace --offline --locked --no-fail-fast` uses the workspace default features. The optional host scenarios run separately in Tier 1. I restarted verification on the final source after correcting the offline editor fixture. The earlier run overlapped the fixture correction and is excluded from the final counts.

Exit 0 across 22 test and doc-test targets. Aggregate output was 305 passed, 0 failed, 0 ignored, 0 measured and 0 filtered out.

Verdict: PASS for Q19 scoped Tier 1 and applications Tier 2. The additional host-enabled suite has one confirmed baseline Design assertion failure. No merge or live deployment claimed.
