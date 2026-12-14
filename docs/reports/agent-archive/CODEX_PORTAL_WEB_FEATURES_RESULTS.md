# Portal Web Stage-2 Serde investigation

Base `3cd569f81d4fa0f10830daeeee285d51cbaafba4` was the `origin/main`
tip at launch. Reproduction used Cargo 1.97.1 (`c980f4866`) and rustc
1.97.1 (`8bab26f4f`) on x86_64 Linux with the checked-in lockfiles.

## Mechanism

Both applications test commands resolve Portal with `default` alone and use
its regular Serde dependency with `derive`. The optional Serde dependencies
are build-script dependencies activated by `host`. The failure occurs when
the authoring and applications workspaces reuse a Cargo build directory.
The `forge-agent` dev-dependency in
`src/rust/authoring/forge-agent/Cargo.toml` requests Portal with `host`,
`playtest-mount`, and `studio-mount`. Whole-authoring resolution also
brings in the `forge-scene` MCP dev-dependency and Serde `rc` via `rmcp`.
The authoring Portal build overwrites applications' unhashed
`debug/deps/libforge_portal_web.rlib`. Back in applications, Cargo
recompiles the tests against that path while keeping the resolved default
unit. The library's derives implement traits from the authoring
`serde_core` unit, while the tests and `serde_json` expect the applications
`serde_core` unit. Both units are version 1.0.229 and have distinct crate
identities. The contaminated cache also breaks the package-only invocation.

## Cargo evidence

From `src/rust/applications`:

```text
$ cargo tree --locked --workspace -e features -i forge-portal-web
forge-portal-web v0.1.0 (/workspace/homelab/src/rust/applications/forge-portal-web)
└── forge-portal-web feature "default" (command-line)

$ cargo tree --locked -p forge-portal-web -e features -i forge-portal-web
forge-portal-web v0.1.0 (/workspace/homelab/src/rust/applications/forge-portal-web)
└── forge-portal-web feature "default" (command-line)
```

Both normal-dependency trees (`cargo tree --locked -e normal,build,dev
-f '{p} [{f}]'`, with and without `-p forge-portal-web`) contain these lines:

```text
forge-portal-web v0.1.0 (/workspace/homelab/src/rust/applications/forge-portal-web) [default]
…
├── serde v1.0.229 [default,derive,serde_derive,std] (*)
└── serde_json v1.0.154 [default,std] (*)
```

`cargo metadata --locked --no-deps --format-version 1` reports the following
Portal dependency entries. The unit graphs from `RUSTC_BOOTSTRAP=1 cargo test
--locked --unit-graph -Z unstable-options` in both test modes show
`work_review` and its Portal library using the same normal Serde and
serde_json units, both backed by `serde_core [result,std]`.

```text
name         kind    optional  features
serde        normal  false     derive
serde_json   normal  false
serde        build   true      derive
serde_json   build   true
```

The corresponding inverse feature trees from `src/rust/authoring`
(`cargo tree --locked --workspace -e features -i <crate>`) show:

```text
├── forge-portal-web feature "host"
│   [dev-dependencies]
│   └── forge-agent v0.1.0 (/workspace/homelab/src/rust/authoring/forge-agent) (*)
│   ├── forge-portal-web feature "playtest-mount"
│   └── forge-portal-web feature "studio-mount"

├── serde_core feature "rc"
│   └── serde feature "rc"
│       └── rmcp v0.8.5 (*)
```

Relevant fields from the verbose compiler output share the
`<target>/debug/deps` directory. Hashes are compiler output suffixes.

| Compilation | Portal features | Serde | serde_json | serde_core behind both |
| --- | --- | --- | --- | --- |
| Applications Portal | `default` | `c8ac66004b5ad112` | `024e8f336bb70af2` | `1864b6dff4d5795f` (`result,std`) |
| Authoring Portal | `default,host,playtest-mount,studio-mount` | `c1ecdd78e771a03d` | `f611379c1c473c80` | `2d0b60ad8100172f` (`alloc,default,rc,result,std`) |
| Applications `work_review` after authoring | `default` | `c8ac66004b5ad112` | `024e8f336bb70af2` | `1864b6dff4d5795f` |

Both Portal library commands use `--crate-type rlib --crate-type cdylib`
and omit `-C extra-filename`. The last command links
`--extern forge_portal_web=<target>/debug/deps/libforge_portal_web.rlib`.
The E0277 diagnostic identifies two `serde_core` instances and points the
expected and found traits to the same `serde_core-1.0.229` source.

## Fail-first and recovery

Use a common external `CARGO_TARGET_DIR`. Run
`cargo test --locked --no-fail-fast` from applications, then
`cargo test --locked --workspace --test process --no-run` from authoring.
The authoring command compiles the `forge-agent` test consumer with the
whole-authoring dependency graph. Returning to applications with
`cargo test --locked --no-fail-fast` exited 101 with E0277 and also reported
errors in `model` and `agents_reducers_offline`. Selecting the six reported
targets together with six `--test` arguments reproduced all 38 reported
errors. Repeating those six with `-p forge-portal-web` and the same
contaminated cache reproduced the same counts.

| Target | Shared-cache E0277 errors | Tests passed with isolation |
| --- | ---: | ---: |
| `work_review` | 17 | 13 |
| `work_task_scopes` | 6 | 5 |
| `work_metadata_negotiation` | 5 | 1 |
| `offline_batch7c_ui_coverage` | 6 | 2 |
| `offline_batch7d_agents_dispatch` | 1 | 1 |
| `mail_archive` | 3 | 7 |

The full applications suite recovered with a separate applications target
directory. A second recovery kept a common final `CARGO_TARGET_DIR` and set
`CARGO_BUILD_BUILD_DIR=<external-dir>/{workspace-path-hash}` for both
workspaces. After warming applications and building the authoring consumer
into the split layout, the full applications test command passed. The
compiler output showed distinct intermediate directories for the two Portal
libraries. [Cargo build-directory configuration](https://doc.rust-lang.org/cargo/reference/config.html#buildbuild-dir)

| Verification | Result |
| --- | --- |
| `cargo test --locked --no-fail-fast` on a clean applications target | 305 passed |
| `cargo test --locked --no-fail-fast` after authoring with separate intermediate directories | 305 passed |
| `cargo test --locked -p forge-portal-web --no-fail-fast` before the authoring overwrite | 261 passed |
| `cargo check --locked -p forge-portal-web` and the same command with `--features build-assets` | Both passed with the original and split layouts |
| Makefile's release WASM build and `forge-portal-web/tests/wasm_abi.mjs` | Both layouts passed. The split layout emitted `forge_portal_web.wasm` under the shared final target directory. |
| Repository's instrumented applications command with its isolated coverage target | 305 passed |

The verified correction is build-directory isolation. A durable change
requires scope for Cargo configuration or the Stage-2 launcher. This report
is the only committed file. Job-owned build directories were deleted before
the report was written, and the checkout had no target directory. The
shared registry and pre-existing untracked files were preserved.

Verdict: Reproduced the exact six-target failure and verified recovery through build-directory isolation. A permanent configuration change is pending authorization outside the source fence.
