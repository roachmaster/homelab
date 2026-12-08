# Repository entry point. Requires GNU Make and stable Rust + rustfmt/clippy.
.DEFAULT_GOAL := help
SHELL := /bin/sh
ROOT := $(abspath $(dir $(lastword $(MAKEFILE_LIST))))
export FORGE_RUST_ROOT := $(ROOT)/src/rust
export PACKAGE ?=
# Protected v3/v4 recipes retain the terminal selector. Translate it before
# handing package and feature selection to the merged Cargo package.
comma := ,
local_component := $(filter forge-terminal forge-local,$(PACKAGE))
ifeq ($(local_component),forge-terminal)
override export PACKAGE := forge-local
override export FEATURES := $(patsubst jenkins,terminal-jenkins,$(subst $(comma), ,$(FEATURES)))
endif
ifeq ($(PACKAGE),forge-ide-web)
override export PACKAGE := forge-portal-web
endif
export FEATURES ?=
export ALL_FEATURES ?= 0
export NO_DEFAULT_FEATURES ?= 0
export ARGS ?= --help
export ASM_TARGET ?= lib
export NATIVE ?= 0
export QA_OUTPUT_ROOT ?=
export CHANGED_ONLY ?= 0
export SCOPE ?= all
export BASE_REF ?= HEAD
export DEAD_CODE_OUT ?=
export AST_OUT ?=
export AST_BASELINE ?=
export INCLUDE_DEV ?= 0
export DRY_RUN ?= 0
export ALLOW_GLOBAL ?= 0
export REFRESH_AST ?= 1
export AFFECTED_PLAN_OUT ?=

.PHONY: help build check fmt fmt-check portal-style-check dead-code ast-yaml rust-ast check-imports check-file-lines check-process-exec build-affected check-affected test-affected pre-ci-gate lint test test-release test-compile test-release-compile ci-ui-compile doc check-deps ci ci-preflight ci-verified ci-main backend-suites node-runtime-mount-test run session template ide remote agent asm ui ui-build game-cook ui-check release-assets ui-qa ui-qa-check

help:
	@printf '%s\n' \
	  'Forge Rust — run from the repository root' \
	  '  make build / check     Compile / type-check selected packages and targets' \
	  '  make fmt / fmt-check   Format / verify Rust (supports PACKAGE=<pkg> or CHANGED_ONLY=1)' \
	  '  make portal-style-check Verify Rust fmt + UI YAML parsing (via forge-repo)' \
	  '  make dead-code         Layered dead-code check (SCOPE=all|portal, CHANGED_ONLY=0|1)' \
	  '  make ast-yaml          Generate deterministic workspace YAML AST + dependency graph' \
	  '  make rust-ast          Parse all Rust sources (syn) and report parse notes' \
	  '  make check-imports     Imports / pub use + forge-core layer DAG check' \
	  '  make check-file-lines  Reject any Rust source file >= 1,000 lines' \
	  '  make check-process-exec Reject unapproved raw subprocess spawns' \
	  '  make build-affected    Rebuild changed + strictly 1-hop direct dependents (no transitive)' \
	  '  make check-affected    Type-check changed + strictly 1-hop direct dependents' \
	  '  make test-affected     Test changed + strictly 1-hop direct dependents (includes dev edges)' \
	  '  make pre-ci-gate       Run diff-size split check, focused test plan, and deploy checklist' \
	  '  make lint              Clippy with warnings denied' \
	  '  make test              Debug tests (including doctests)' \
	  '  make test-release      Release tests (including doctests)' \
	  '  make doc               Rustdoc, no dependencies, warnings denied' \
	  '  make check-deps        Package DAG and optional-feature regression guard' \
	  '  make ci                Fixed full + minimal-feature quality gates; no deploy' \
	  '  make ci-main           Branch gates (make ci) + headless browser QA + live-DB backend suites; main only' \
	  '  make node-runtime-mount-test  Execute the rendered runtime using Helm and Linux user namespaces' \
	  '  make backend-suites    Mission Control backend suites, zero silent skips (main only)' \
	  '  make run ARGS="node.info"  Run the Forge terminal (default: --help)' \
	  '  make session           Interactive terminal; Ctrl-D or exit finishes' \
	  '  make template ARGS="methods"  Run the opt-in template CLI' \
	  '  make ide ARGS="inspect ."  Read a project tree + Rust syntax as YAML' \
	  '  make agent ARGS="--help"  Run the configured remote IDE/node agent' \
	  '  make ui-build          Build real WASM + generated HTML/CSS/JS assets' \
	  '  make game-cook         Cook game assets via forge-scout-cook' \
	  '  make ui ARGS="--help"  Run the local IDE web host' \
	  '  make ui-check          Rebuild comparison + real WASM/worker checks' \
	  '  make release-assets    Verified UI assets + cooked game-assets bundle' \
	  '  make ui-qa             Build and run sandboxed headless Chrome QA + reports' \
	  '  make ui-qa-check       Test QA reporting/orchestration (not browser evidence)' \
	  '  make remote            One-shot mutual-TLS node.info loopback demo' \
	  '  make asm               Release assembly for forge-clients library' \
	  '' \
	  'Selections: PACKAGE=forge-local FEATURES=disk NO_DEFAULT_FEATURES=1' \
	  '            ALL_FEATURES=1 (exclusive with FEATURES/NO_DEFAULT_FEATURES)' \
	  'Assembly:   PACKAGE=forge-local ASM_TARGET=bin:forge [NATIVE=1]' \
	  'run/session select the forge-local terminal; template selects forge-template + cli.' \
	  'See src/rust/README.md for defaults, prerequisites and output paths.'

# Values travel through the environment as quoted arguments, not shell source.
# Command/extra arguments in this macro are fixed by the recipes below.
define cargo-selected
	@set -eu; \
	case "$$ALL_FEATURES:$$NO_DEFAULT_FEATURES" in 0:0|0:1|1:0) ;; *) echo 'ALL_FEATURES and NO_DEFAULT_FEATURES must be 0/1 and cannot both be 1' >&2; exit 2;; esac; \
	if [ "$$ALL_FEATURES" = 1 ] && [ -n "$$FEATURES" ]; then echo 'ALL_FEATURES and FEATURES are exclusive' >&2; exit 2; fi; \
	set -- --workspace; \
	if [ -n "$$PACKAGE" ]; then set -- --package "$$PACKAGE"; fi; \
	if [ "$$ALL_FEATURES" = 1 ]; then set -- "$$@" --all-features; fi; \
	if [ "$$NO_DEFAULT_FEATURES" = 1 ]; then set -- "$$@" --no-default-features; fi; \
	if [ -n "$$FEATURES" ]; then set -- "$$@" --features "$$FEATURES"; fi; \
	$(1) cargo $(2) --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked "$$@" $(3)
endef

# The two historical Make selectors own different integration tests and binaries.
# Cargo's library target is now shared. Select its unit and doc tests by module.
selected_targets := --all-targets
component_bins :=
ifeq ($(local_component),forge-terminal)
component_bins := --bin forge
ifneq ($(filter 1,$(ALL_FEATURES))$(filter durable-jobs,$(subst $(comma), ,$(FEATURES))),)
component_bins += --bin forge-jobs
endif
component_tests := --test binary --test durable_jobs --test jenkins --test jobs --test metadata_help --test terminal
component_filter := terminal::
component_doc_filter := src/terminal/
else ifeq ($(local_component),forge-local)
component_tests := --test application --test jenkins_application --test jobs_application
component_filter := --skip terminal::
component_doc_filter := --skip src/terminal/
endif
ifneq ($(local_component),)
selected_targets := --lib $(component_bins) $(component_tests)
define run-selected-tests
	$(call cargo-selected,,test,$(1) --lib -- $(component_filter))
	$(call cargo-selected,,test,$(1) $(component_bins) $(component_tests))
	$(call cargo-selected,,test,$(1) --doc -- $(component_doc_filter))
endef
else
define run-selected-tests
	$(call cargo-selected,,test,$(1))
endef
endif

build:
	$(call cargo-selected,,build,$(selected_targets))
check:
	$(call cargo-selected,,check,$(selected_targets))
lint:
	$(call cargo-selected,,clippy,$(selected_targets) -- -D warnings)
test:
	$(call run-selected-tests,)
test-release:
	$(call run-selected-tests,--release)
test-compile:
	$(call cargo-selected,,test,--no-run $(if $(local_component),$(selected_targets)))
test-release-compile:
	$(call cargo-selected,,test,--release --no-run $(if $(local_component),$(selected_targets)))
ci-ui-compile:
	@cargo build --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-portal-web -p forge-game-scout --features forge-game-scout/playtest-wasm --lib --release --no-default-features --target wasm32-unknown-unknown
	@cargo build --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-portal-web --features build-assets --bin forge-ui-assets
	@cargo build --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-agent --bin forge-agent
	@cargo build --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-portal-web --features host,playtest-mount,studio-mount --example loopback_fixture
doc:
	$(call cargo-selected,RUSTDOCFLAGS="-D warnings",doc,--no-deps $(if $(local_component),--lib $(component_bins)))
fmt:
	@cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools --bin forge-repo -- fmt
fmt-check:
	@cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools --bin forge-repo -- fmt-check
portal-style-check:
	@cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools --bin forge-repo -- portal-style-check
dead-code:
	@cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools --bin forge-repo -- dead-code
ast-yaml:
	@cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools --bin forge-repo -- ast-yaml
rust-ast:
	@cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools --bin forge-repo -- rust-ast "$$FORGE_RUST_ROOT"
check-imports:
	@cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools --bin forge-repo -- check-imports --strict "$$FORGE_RUST_ROOT"
	@cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools --bin forge-repo -- check-core-layers "$$FORGE_RUST_ROOT"
build-affected:
	@cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools --bin forge-repo -- affected build
check-affected:
	@cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools --bin forge-repo -- affected check
test-affected:
	@cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools --bin forge-repo -- affected test
pre-ci-gate:
	@cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools --bin forge-repo -- pre-ci-gate --base origin/main --candidate HEAD
check-deps:
	@cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools --bin forge-repo -- check-deps "$$FORGE_RUST_ROOT"
check-file-lines:
	@cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools --bin forge-repo -- rust-ast "$$FORGE_RUST_ROOT" --max-lines 999
check-process-exec:
	@cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools --bin forge-repo -- check-process-exec "$$FORGE_RUST_ROOT"

# Fixed gates: selection overrides cannot accidentally narrow CI.
ci:
	@cargo test --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools
	$(MAKE) fmt-check PACKAGE= CHANGED_ONLY=0
	$(MAKE) check-imports
	$(MAKE) check-deps
	$(MAKE) check-file-lines
	$(MAKE) check-process-exec
	$(MAKE) build check lint test test-release doc PACKAGE= FEATURES= ALL_FEATURES=1 NO_DEFAULT_FEATURES=0
	$(MAKE) lint PACKAGE= FEATURES= ALL_FEATURES=0 NO_DEFAULT_FEATURES=0
	$(MAKE) test lint PACKAGE=forge-remote-https FEATURES= ALL_FEATURES=0 NO_DEFAULT_FEATURES=1
	$(MAKE) test lint PACKAGE=forge-ide FEATURES=remote ALL_FEATURES=0 NO_DEFAULT_FEATURES=1
	$(MAKE) test lint PACKAGE=forge-ide FEATURES= ALL_FEATURES=0 NO_DEFAULT_FEATURES=1
	$(MAKE) test lint PACKAGE=forge-template FEATURES= ALL_FEATURES=0 NO_DEFAULT_FEATURES=1
	$(MAKE) test lint PACKAGE=forge-terminal FEATURES= ALL_FEATURES=0 NO_DEFAULT_FEATURES=1
	$(MAKE) test lint PACKAGE=forge-local FEATURES= ALL_FEATURES=0 NO_DEFAULT_FEATURES=1
	$(MAKE) test lint PACKAGE=forge-terminal FEATURES=jobs ALL_FEATURES=0 NO_DEFAULT_FEATURES=1
	$(MAKE) test lint PACKAGE=forge-terminal FEATURES=disk ALL_FEATURES=0 NO_DEFAULT_FEATURES=1
	$(MAKE) test lint PACKAGE=forge-clients FEATURES=node ALL_FEATURES=0 NO_DEFAULT_FEATURES=1
	$(MAKE) test lint PACKAGE=forge-portal-web FEATURES= ALL_FEATURES=0 NO_DEFAULT_FEATURES=1
	$(MAKE) ui-check
	$(MAKE) ui-qa-check

# Exercise node staging with real read-only mounts, without cluster credentials.
node-runtime-mount-test:
	FORGE_SCENE_BDD_EVIDENCE=1 cargo test --manifest-path "$(FORGE_RUST_ROOT)/Cargo.toml" --offline --locked -p forge-scene --test bdd_node_runtime_mounts -- --ignored --nocapture

# Run the backend crates against this checkout. The main gate requires the
# disposable PostgreSQL fixture to start and verify the candidate SQL.
backend-suites:
	@set -eu; case "$$SCOPE" in \
	  branch) export FORGE_DISABLE_DISPOSABLE_POSTGRES=1; set -- ;; \
	  main|all) export FORGE_REQUIRE_DISPOSABLE_POSTGRES=1; set -- --all-features ;; \
	  *) echo 'backend-suites requires SCOPE=branch or SCOPE=main' >&2; exit 2 ;; \
	esac; \
	log=$$(mktemp "$${TMPDIR:-/tmp}/forge-backend-suites.XXXXXX"); \
	trap 'rm -f "$$log"' EXIT; \
	set +e; \
	host_features=host,portal-release-actor,services; \
	if [ "$$SCOPE" != branch ]; then host_features=$$host_features,jetstream,test-doubles; fi; \
	driver_test() { \
		cargo test --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-agent --features driver "$$@"; \
	}; \
	{ cargo test --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked "$$@" \
		-p forge-work --features forge-work/publication -p forge-postgres \
		-p forge-ci-common -p forge-usage \
		-p forge-studio -p forge-mcp --features forge-mcp/db -p forge-ci && \
	  cargo test --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-host --no-default-features --features "$$host_features" && \
	  driver_test "$$@" --lib -- driver:: && \
	  driver_test "$$@" --doc -- driver:: && \
	  { if [ "$$SCOPE" != branch ]; then set -- "$$@" --test bdd_boot; fi; } && \
	  driver_test "$$@" --bin forge-agent-driver --test cli_and_bench_offline --test offline_benchmark_and_cli; \
	} >"$$log" 2>&1; \
	rc=$$?; \
	set -e; \
	cat "$$log"; \
	if [ "$$rc" -ne 0 ]; then exit "$$rc"; fi; \
	if [ "$$SCOPE" = main ] || [ "$$SCOPE" = all ]; then \
		cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools --bin forge-repo -- check-test-summary --file "$$log" --min-passed 1 --max-ignored 0; \
	fi; \
	if [ "$$SCOPE" = main ] || [ "$$SCOPE" = all ]; then \
		cargo test --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-scene --test bdd_schema_rollout_safety -- --ignored >"$$log" 2>&1 || { cat "$$log"; exit 1; }; \
		cat "$$log"; \
		cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools --bin forge-repo -- check-test-summary --file "$$log" --min-passed 1 --max-ignored 0; \
		cargo test --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-scene --test protected_main_merge_lock -- --ignored >"$$log" 2>&1 || { cat "$$log"; exit 1; }; \
		cat "$$log"; \
		cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools --bin forge-repo -- check-test-summary --file "$$log" --min-passed 3 --max-ignored 0; \
		cargo test --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-scene --features protected-jetstream-postgres --test bdd_jetstream_consumer_bounds -- --ignored >"$$log" 2>&1 || { cat "$$log"; exit 1; }; \
		cat "$$log"; \
		cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools --bin forge-repo -- check-test-summary --file "$$log" --min-passed 1 --max-ignored 0; \
		cargo test --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-k8s --test protected_jetstream -- --ignored >"$$log" 2>&1 || { cat "$$log"; exit 1; }; \
		cat "$$log"; \
		cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools --bin forge-repo -- check-test-summary --file "$$log" --min-passed 1 --max-ignored 0; \
		cargo test --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-scene --test protected_planner_rebuild -- --ignored >"$$log" 2>&1 || { cat "$$log"; exit 1; }; \
		cat "$$log"; \
		cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools --bin forge-repo -- check-test-summary --file "$$log" --min-passed 1 --max-ignored 0; \
		cargo test --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-k8s --test release_subscriber_manifest -- --ignored >"$$log" 2>&1 || { cat "$$log"; exit 1; }; \
		cat "$$log"; \
		cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools --bin forge-repo -- check-test-summary --file "$$log" --min-passed 1 --max-ignored 0; \
	fi; \
	set +e; \
	cargo test --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-scene --test bdd_forge_postgres_boot --test bdd_jetstream_consumer_bounds >"$$log" 2>&1; \
	rc=$$?; \
	set -e; \
	cat "$$log"; \
	if [ "$$rc" -ne 0 ]; then exit "$$rc"; fi; \
	cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools --bin forge-repo -- check-test-summary --file "$$log" --min-passed 2 --max-ignored 0

ci-preflight:
	@FORGE_DISABLE_DISPOSABLE_POSTGRES=1 cargo test --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked --lib \
		-p forge-work --features forge-work/publication -p forge-ci-common -p forge-ci
	@FORGE_DISABLE_DISPOSABLE_POSTGRES=1 cargo test --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked --lib \
		-p forge-host --no-default-features --features portal-release-actor
	@cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-k8s --bin forge-k8s -- \
		postgres-schema-check --sql-root "$(ROOT)/src/resources/deploy/mission-control/sql"

ci-verified:
	$(MAKE) ci
	$(MAKE) ci-preflight

ci-main:
	$(MAKE) ci-verified
	$(MAKE) ui-qa
	$(MAKE) backend-suites SCOPE=main

session: ARGS =

run session template ide remote agent asm:
	@cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools --bin forge-repo -- cargo $@

ui:
	@cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools --bin forge-repo -- ui serve
ui-build:
	@cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools --bin forge-repo -- ui build
game-cook:
	@cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools --bin forge-repo -- game-cook
ui-check:
	@cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools --bin forge-repo -- ui check
release-assets:
	@cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools --bin forge-repo -- release-assets
ui-qa:
	@cargo run --quiet --manifest-path "$$FORGE_RUST_ROOT/Cargo.toml" --offline --locked -p forge-repo-tools --bin forge-repo -- ui-qa
ui-qa-check:
	@node --test "$$FORGE_RUST_ROOT/applications/forge-portal-web/tests/browser/"*.test.mjs
